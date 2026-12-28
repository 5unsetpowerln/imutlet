//! Settings kept in the vault, and the features they drive: daily notes and
//! templates. The settings live in `.imutlet/vault.json`
//! and are read and written through the vault's file system, so a remote vault
//! keeps its own.

use chrono::{Duration, Local, NaiveDate};
use gpui::{Context, Window};
use imutlet_remote::{Error, Fs};
use serde::{Deserialize, Serialize};

use super::picker::{PickerItem, PickerTarget};
use super::{Workspace, files::inside, join, parent};

pub(super) const SETTINGS_PATH: &str = ".imutlet/vault.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct VaultSettings {
    /// Where daily notes go, from the vault's root.
    pub daily_folder: String,
    /// How a daily note is named, in Moment.js tokens.
    pub daily_format: String,
    /// The template a new daily note starts from, a note's path without ".md".
    pub daily_template: String,
    /// The folder whose notes are templates.
    pub template_folder: String,
    /// Notes and folders starred in the bookmarks panel.
    pub bookmarks: Vec<String>,
}

impl Default for VaultSettings {
    fn default() -> Self {
        VaultSettings {
            daily_folder: String::new(),
            daily_format: "YYYY-MM-DD".into(),
            daily_template: String::new(),
            template_folder: "Templates".into(),
            bookmarks: Vec::new(),
        }
    }
}

/// A Moment.js date format in chrono's tokens.
pub(super) fn moment_to_chrono(format: &str) -> String {
    const TOKENS: [(&str, &str); 19] = [
        ("YYYY", "%Y"),
        ("YY", "%y"),
        ("MMMM", "%B"),
        ("MMM", "%b"),
        ("MM", "%m"),
        ("M", "%-m"),
        ("dddd", "%A"),
        ("ddd", "%a"),
        ("DD", "%d"),
        ("D", "%-d"),
        ("HH", "%H"),
        ("H", "%-H"),
        ("hh", "%I"),
        ("h", "%-I"),
        ("mm", "%M"),
        ("ss", "%S"),
        ("A", "%p"),
        ("a", "%P"),
        ("%", "%%"),
    ];
    let mut out = String::new();
    let mut rest = format;
    'outer: while !rest.is_empty() {
        // [text] is written as it is.
        if let Some(stripped) = rest.strip_prefix('[')
            && let Some(end) = stripped.find(']')
        {
            out.push_str(&stripped[..end].replace('%', "%%"));
            rest = &stripped[end + 1..];
            continue;
        }
        for (token, chrono) in TOKENS {
            if let Some(after) = rest.strip_prefix(token) {
                out.push_str(chrono);
                rest = after;
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The name of the daily note of a day, in the vault's Moment.js format. The day
/// comes with the time it is, for the time letters a format may hold: a date alone
/// has no time to write, and formatting it with them fails.
pub(super) fn daily_name(format: &str, day: chrono::DateTime<Local>) -> String {
    day.format(&moment_to_chrono(format)).to_string()
}

/// A template's text with {{title}}, {{date}}, {{time}}, {{date:FORMAT}} and
/// {{time:FORMAT}} filled in.
pub(super) fn fill_template(template: &str, title: &str, now: chrono::DateTime<Local>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            out.push_str(&rest[open..]);
            return out;
        };
        let tag = after[..close].trim();
        let (name, format) = tag.split_once(':').map_or((tag, None), |(name, format)| (name.trim(), Some(format.trim())));
        let filled = match (name.to_lowercase().as_str(), format) {
            ("title", _) => Some(title.to_string()),
            ("date", None) => Some(now.format("%Y-%m-%d").to_string()),
            ("time", None) => Some(now.format("%H:%M").to_string()),
            ("date" | "time", Some(format)) => Some(now.format(&moment_to_chrono(format)).to_string()),
            _ => None,
        };
        match filled {
            Some(filled) => out.push_str(&filled),
            None => out.push_str(&rest[open..open + 2 + close + 2]),
        }
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    out
}

/// Makes every folder of a path that is not there yet.
fn make_folders(fs: &dyn Fs, folder: &str) -> Result<(), Error> {
    let mut path = String::new();
    for part in folder.split('/').filter(|part| !part.is_empty()) {
        path = join(&path, part);
        if fs.stat(&path)?.is_none() {
            fs.create_dir(&path)?;
        }
    }
    Ok(())
}

impl Workspace {
    pub(super) fn load_vault_settings(&mut self, cx: &mut Context<Self>) {
        self.run(cx, |fs| fs.read(SETTINGS_PATH), |this, result, cx| {
            if let Ok(file) = result {
                match serde_json::from_slice::<VaultSettings>(&file.bytes) {
                    Ok(settings) => this.vault_settings = settings,
                    Err(error) => this.status = Some(format!("{SETTINGS_PATH} is not read: {error}")),
                }
                cx.notify();
            }
        })
        .detach();
    }

    /// The text of a note named by a setting: a path, with or without ".md".
    fn note_text(&self, name: &str) -> Option<String> {
        let path = if name.ends_with(".md") { name.to_string() } else { format!("{name}.md") };
        self.cache.notes.get(&path).map(|note| note.text.to_string())
    }

    /// Opens the daily note `days` from today, made from the daily template when new.
    pub(super) fn open_daily(&mut self, days: i64, cx: &mut Context<Self>) {
        let settings = &self.vault_settings;
        let name = daily_name(&settings.daily_format, Local::now() + Duration::days(days));
        let path = join(settings.daily_folder.trim_matches('/'), &format!("{name}.md"));
        let file_name = path.rsplit('/').next().unwrap_or(&path).to_string();
        if self.index.get(&file_name).is_some_and(|paths| paths.contains(&path)) {
            if let Some(id) = self.active_tab().map(|tab| tab.id) {
                self.load(id, path, true, cx);
            }
            return;
        }
        let title = name.rsplit('/').next().unwrap_or(&name).to_string();
        let text = match settings.daily_template.trim() {
            "" => String::new(),
            template => match self.note_text(template) {
                Some(template) => fill_template(&template, &title, Local::now()),
                None => {
                    self.status = Some(format!("The daily note template {template} was not found."));
                    String::new()
                }
            },
        };
        let folder = parent(&path).to_string();
        self.run(cx, move |fs| make_folders(fs, &folder), move |this, result, cx| match result {
            Ok(()) => this.create_note_with(path, text, cx),
            Err(error) => {
                this.status = Some(format!("The daily note was not made: {error}"));
                cx.notify();
            }
        })
        .detach();
    }

    /// Opens the daily note before or after the one shown (or today), skipping days
    /// that have none.
    pub(super) fn step_daily(&mut self, forward: bool, cx: &mut Context<Self>) {
        let settings = &self.vault_settings;
        let format = moment_to_chrono(&settings.daily_format);
        let folder = settings.daily_folder.trim_matches('/').to_string();
        let date_of = |path: &str| {
            let stem = path.strip_suffix(".md")?;
            let name = if folder.is_empty() { stem } else { stem.strip_prefix(&format!("{folder}/"))? };
            NaiveDate::parse_from_str(name, &format).ok()
        };
        let current = self.active_note().and_then(|note| date_of(&note.path)).unwrap_or_else(|| Local::now().date_naive());
        let mut dailies: Vec<(NaiveDate, String)> =
            self.index.values().flatten().filter_map(|path| Some((date_of(path)?, path.clone()))).collect();
        dailies.sort();
        let found = if forward {
            dailies.into_iter().find(|(date, _)| *date > current)
        } else {
            dailies.into_iter().rev().find(|(date, _)| *date < current)
        };
        match found {
            Some((_, path)) => {
                if let Some(id) = self.active_tab().map(|tab| tab.id) {
                    self.load(id, path, true, cx);
                }
            }
            None => {
                self.status = Some(format!("No daily note {} this one.", if forward { "after" } else { "before" }));
                cx.notify();
            }
        }
    }

    /// Lists the notes of the template folder to insert one at the cursor.
    pub(super) fn open_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.vault_settings.template_folder.trim_matches('/').to_string();
        let mut templates: Vec<String> =
            self.cache.notes.keys().filter(|path| !folder.is_empty() && inside(path, &folder)).cloned().collect();
        templates.sort();
        if templates.is_empty() {
            self.status = Some(format!("No templates: put notes in the folder {folder}, or set template_folder in {SETTINGS_PATH}."));
            cx.notify();
            return;
        }
        let items = templates
            .iter()
            .map(|path| PickerItem {
                label: path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md").to_string(),
                detail: parent(path).to_string(),
                hint: String::new(),
            })
            .collect();
        self.open_picker("Insert a template...", items, PickerTarget::Templates(templates), window, cx);
    }

    /// Inserts a template at the cursor of the active note, filled in.
    pub(super) fn insert_template(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(template) = self.cache.notes.get(path).map(|note| note.text.to_string()) else {
            return;
        };
        let Some(tab) = self.active_tab().filter(|tab| tab.note.is_some()) else {
            return;
        };
        let title = tab.path().unwrap_or_default().rsplit('/').next().unwrap_or_default().trim_end_matches(".md").to_string();
        let text = fill_template(&template, &title, Local::now());
        let editor = tab.editor.clone();
        editor.update(cx, |editor, cx| editor.insert(&text, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn converts_moment_formats() {
        assert_eq!(moment_to_chrono("YYYY-MM-DD"), "%Y-%m-%d");
        assert_eq!(moment_to_chrono("dddd, MMMM D YYYY [at] HH:mm"), "%A, %B %-d %Y at %H:%M");
        assert_eq!(moment_to_chrono("YYYY/MM/[Week] ss%"), "%Y/%m/Week %S%%");
    }

    #[test]
    fn names_daily_notes_with_time_letters_too() {
        let day = Local.with_ymd_and_hms(2026, 12, 28, 9, 5, 0).unwrap();
        assert_eq!(daily_name("YYYY-MM-DD", day), "2026-12-28");
        assert_eq!(daily_name("YYYYMMDDHHmm", day), "202612280905");
        // Letters outside brackets are tokens, as "D" and "a" in "Daily".
        assert_eq!(daily_name("Daily YYYY-MM-DD", day), "28amily 2026-12-28");
    }

    #[test]
    fn fills_titles_dates_and_times() {
        let now = Local.with_ymd_and_hms(2026, 12, 21, 9, 5, 0).unwrap();
        let template = "# {{title}}\nCreated {{date}} {{time}} ({{date:dddd D MMMM}}) {{unknown}} {{ Title }}";
        assert_eq!(
            fill_template(template, "Plans", now),
            "# Plans\nCreated 2026-12-21 09:05 (Monday 21 December) {{unknown}} Plans"
        );
        assert_eq!(fill_template("open {{date", "x", now), "open {{date");
    }

    #[test]
    fn reads_partial_settings_with_defaults() {
        let settings: VaultSettings = serde_json::from_str(r#"{"daily_folder": "Journal"}"#).unwrap();
        assert_eq!(settings.daily_folder, "Journal");
        assert_eq!(settings.daily_format, "YYYY-MM-DD");
        assert_eq!(settings.template_folder, "Templates");
    }
}
