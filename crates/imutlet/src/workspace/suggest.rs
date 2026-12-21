//! What to suggest while typing: notes after `[[`, a note's headings after
//! `[[Note#`, and the vault's tags after `#`, ranked by the fuzzy matcher.

use std::collections::BTreeMap;
use std::ops::Range;

use gpui::Context;
use imutlet_markdown::headings;

use super::links::with_extension;
use super::{Workspace, parent};
use crate::editor::{Suggestion, Suggestions};
use crate::ui::fuzzy::fuzzy_match;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Trigger {
    /// `[[query`: a note to link to.
    Note,
    /// `[[note#query`: a heading of `note` (of the note itself when empty).
    Heading { note: String },
    /// `#query`: a tag.
    Tag,
}

/// How many suggestions are offered.
const LIMIT: usize = 50;

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// What the text just before the cursor asks to complete, and the range of the
/// query typed so far.
pub(super) fn trigger(text: &str, cursor: usize) -> Option<(Range<usize>, Trigger)> {
    let line_start = text[..cursor].rfind('\n').map_or(0, |found| found + 1);
    let before = &text[line_start..cursor];
    if let Some(open) = before.rfind("[[") {
        let query = &before[open + 2..];
        if !query.contains("]]") && !query.contains('|') && !query.contains('[') {
            let start = line_start + open + 2;
            return Some(match query.find('#') {
                Some(hash) => (start + hash + 1..cursor, Trigger::Heading { note: query[..hash].to_string() }),
                None => (start..cursor, Trigger::Note),
            });
        }
    }
    let hash = before.rfind('#')?;
    let query = &before[hash + 1..];
    let at_word_start = before[..hash].chars().next_back().is_none_or(char::is_whitespace);
    (at_word_start && !query.is_empty() && query.chars().all(is_tag_char))
        .then(|| (line_start + hash + 1..cursor, Trigger::Tag))
}

/// Ranks labels by the query, best first, keeping the given order among equals.
fn rank(query: &str, candidates: Vec<(String, String, String)>) -> Vec<Suggestion> {
    let mut scored: Vec<(i64, usize, Suggestion)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(order, (label, detail, insert))| {
            let (score, matched) = fuzzy_match(query, &label)?;
            Some((score, order, Suggestion { label, detail, insert, matched }))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(LIMIT).map(|(_, _, suggestion)| suggestion).collect()
}

impl Workspace {
    /// Works out what to suggest at the cursor of a tab's editor, and shows it.
    pub(super) fn update_suggestions(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let editor = tab.editor.clone();
        let here = tab.path().unwrap_or_default().to_string();
        let (text, selection) = {
            let editor = editor.read(cx);
            (editor.text().to_string(), editor.selected_range())
        };
        let found = selection.is_empty().then(|| trigger(&text, selection.start)).flatten();
        let suggestions = found.and_then(|(range, trigger)| {
            let query = &text[range.clone()];
            let closes = !text[range.end..].starts_with("]]");
            let close = if closes { "]]" } else { "" };
            let items = match trigger {
                Trigger::Note => {
                    let mut candidates = Vec::new();
                    let mut seen = Vec::new();
                    for path in self.recent.iter().chain(self.index.values().flatten()) {
                        if seen.contains(path) {
                            continue;
                        }
                        seen.push(path.clone());
                        let name = path.rsplit('/').next().unwrap_or(path);
                        let label = name.strip_suffix(".md").unwrap_or(name).to_string();
                        let unique = self.index.get(name).is_none_or(|paths| paths.len() == 1);
                        let written = if unique { label.clone() } else { path.strip_suffix(".md").unwrap_or(path).to_string() };
                        candidates.push((label, parent(path).to_string(), format!("{written}{close}")));
                    }
                    // A note's aliases, written as the link's text.
                    for (path, note) in &self.cache.notes {
                        let name = path.rsplit('/').next().unwrap_or(path);
                        let unique = self.index.get(name).is_none_or(|paths| paths.len() == 1);
                        let written = if unique { name } else { path.as_str() };
                        let written = written.strip_suffix(".md").unwrap_or(written);
                        for alias in note.aliases.iter() {
                            candidates.push((alias.clone(), format!("alias of {written}"), format!("{written}|{alias}{close}")));
                        }
                    }
                    if query.is_empty() {
                        candidates.truncate(LIMIT);
                    }
                    rank(query, candidates)
                }
                Trigger::Heading { note } => {
                    let path = if note.is_empty() {
                        here.clone()
                    } else {
                        self.resolve(parent(&here), &with_extension(&note), true)
                    };
                    let source = if path == here {
                        Some(text.clone())
                    } else {
                        self.cache.notes.get(&path).map(|cached| cached.text.to_string())
                    };
                    let candidates = source
                        .map(|source| {
                            headings(&source)
                                .into_iter()
                                .map(|heading| {
                                    let insert = format!("{}{close}", heading.text);
                                    (heading.text, "#".repeat(heading.level as usize), insert)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    rank(query, candidates)
                }
                Trigger::Tag => {
                    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
                    for cached in self.cache.notes.values() {
                        for tag in cached.tags.iter() {
                            *counts.entry(tag.clone()).or_default() += 1;
                        }
                    }
                    let candidates = counts
                        .into_iter()
                        .filter(|(tag, _)| tag != query)
                        .map(|(tag, count)| (tag.clone(), count.to_string(), format!("{tag} ")))
                        .collect();
                    rank(query, candidates)
                }
            };
            (!items.is_empty()).then_some(Suggestions { range, items, selected: 0 })
        });
        editor.update(cx, |editor, cx| editor.set_suggestions(suggestions, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_end(text: &str) -> Option<(String, Trigger)> {
        trigger(text, text.len()).map(|(range, trigger)| (text[range].to_string(), trigger))
    }

    #[test]
    fn opens_on_wikilinks_and_headings() {
        assert_eq!(at_end("See [[pla"), Some(("pla".into(), Trigger::Note)));
        assert_eq!(at_end("See ![["), Some(("".into(), Trigger::Note)));
        assert_eq!(at_end("[[sample#li"), Some(("li".into(), Trigger::Heading { note: "sample".into() })));
        assert_eq!(at_end("[[#"), Some(("".into(), Trigger::Heading { note: "".into() })));
        assert_eq!(at_end("[[done]] and more"), None);
        assert_eq!(at_end("[[note|alias"), None);
        assert_eq!(at_end("[[a\nb"), None);
    }

    #[test]
    fn opens_on_tags_at_word_starts() {
        assert_eq!(at_end("text #ide"), Some(("ide".into(), Trigger::Tag)));
        assert_eq!(at_end("#idea/ne"), Some(("idea/ne".into(), Trigger::Tag)));
        assert_eq!(at_end("# Heading"), None);
        assert_eq!(at_end("a#b"), None);
        assert_eq!(at_end("text #"), None);
    }
}
