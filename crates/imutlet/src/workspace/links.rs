//! Keeping links pointing at a file after it moves, by updating
//! them: every note that links to the file, and the moved notes'
//! own relative links, are written again.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::Context;
use imutlet_markdown::links;
use imutlet_remote::{Error, Fs};

use super::files::inside;
use super::{Workspace, parent, resolve_in};

/// The vault's files by name.
pub(super) type Index = HashMap<String, Vec<String>>;

/// A file or folder that moved, with the file index from before and after it.
pub(super) struct Relink {
    pub from: String,
    pub to: String,
    pub before: Index,
    pub after: Index,
}

impl Relink {
    /// Where a path is after the move.
    fn forward(&self, path: &str) -> String {
        if inside(path, &self.from) { format!("{}{}", self.to, &path[self.from.len()..]) } else { path.to_string() }
    }

    /// Where a path was before the move.
    fn back(&self, path: &str) -> String {
        if inside(path, &self.to) { format!("{}{}", self.from, &path[self.to.len()..]) } else { path.to_string() }
    }

    /// Whether a note may hold a link the move breaks: it moved itself, or it names
    /// the moved file or folder somewhere.
    fn concerns(&self, note: &str, text: &str) -> bool {
        if inside(note, &self.to) {
            return true;
        }
        let name = self.from.rsplit('/').next().unwrap_or(&self.from);
        let stem = name.strip_suffix(".md").unwrap_or(name);
        text.contains(stem) || text.contains(&stem.replace(' ', "%20"))
    }
}

/// A target as a file name: a note named without its extension gets ".md".
pub(super) fn with_extension(target: &str) -> String {
    let name = target.rsplit('/').next().unwrap_or(target);
    if name.contains('.') { target.to_string() } else { format!("{target}.md") }
}

/// A path relative to a folder of the vault.
fn relative(from_dir: &str, to: &str) -> String {
    let from: Vec<&str> = from_dir.split('/').filter(|part| !part.is_empty()).collect();
    let to: Vec<&str> = to.split('/').collect();
    let common = from.iter().zip(&to[..to.len() - 1]).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    parts.join("/")
}

/// How a wikilink names a file: by its name alone when no other file has it (the
/// shortest path when possible), else by its path. A note's ".md" is
/// left out unless the link had it.
fn wiki_form(target: &str, written: &str, after: &Index) -> String {
    let name = target.rsplit('/').next().unwrap_or(target);
    let unique = after.get(name).is_none_or(|paths| paths.len() <= 1);
    let form = if unique { name } else { target };
    if target.ends_with(".md") && !written.ends_with(".md") { form.trim_end_matches(".md").to_string() } else { form.to_string() }
}

/// How a markdown link names a file from a note: relative to the note's folder, or
/// from the vault's root if it was so.
fn markdown_form(target: &str, written: &str, note: &str, angle: bool) -> String {
    let mut form = if written.starts_with('/') { format!("/{target}") } else { relative(parent(note), target) };
    let written_name = written.rsplit('/').next().unwrap_or(written);
    if target.ends_with(".md") && !written_name.contains('.') {
        form.truncate(form.len() - ".md".len());
    }
    if angle { form } else { form.replace(' ', "%20") }
}

/// The edits that keep the links of a note pointing at their files, for the note at
/// `old_note` before the move and `new_note` after it.
pub(super) fn link_edits(text: &str, old_note: &str, new_note: &str, relink: &Relink) -> Vec<(Range<usize>, String)> {
    let mut edits = Vec::new();
    for span in links(text) {
        let old_target = resolve_in(&relink.before, parent(old_note), &with_extension(&span.target), span.wiki);
        let new_target = relink.forward(&old_target);
        let form = if span.wiki {
            if new_target == old_target {
                continue;
            }
            wiki_form(&new_target, &span.target, &relink.after)
        } else {
            if new_target == old_target && parent(old_note) == parent(new_note) {
                continue;
            }
            markdown_form(&new_target, &span.target, new_note, span.angle)
        };
        if form != span.target {
            edits.push((span.range, form));
        }
    }
    edits
}

fn apply(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut text = text.to_string();
    for (range, replacement) in edits {
        text.replace_range(range, &replacement);
    }
    text
}

impl Workspace {
    /// Writes again the links a move broke: in the open note through its editor, so
    /// the change is saved and undone like typing, and in the other notes on disk.
    pub(super) fn relink(&mut self, from: String, to: String, before: Index, cx: &mut Context<Self>) {
        let relink = Arc::new(Relink { from, to, before, after: self.index.clone() });
        // One tab per open note: its twins show the edit and leave the save to it.
        let mut open: Vec<String> = Vec::new();
        let mut editors = Vec::new();
        for tab in self.tabs() {
            if let Some(path) = tab.path().filter(|path| !open.iter().any(|done| done == path)) {
                open.push(path.to_string());
                editors.push((path.to_string(), tab.editor.clone()));
            }
        }
        for (path, editor) in editors {
            let edits = link_edits(editor.read(cx).text(), &relink.back(&path), &path, &relink);
            if !edits.is_empty() {
                editor.update(cx, |editor, cx| editor.apply_edits(edits, cx));
            }
        }
        let notes: Vec<String> =
            relink.after.values().flatten().filter(|path| path.ends_with(".md") && !open.contains(path)).cloned().collect();
        let job = move |fs: &dyn Fs| -> Vec<(String, Error)> {
            let mut failures = Vec::new();
            for note in notes {
                let result = (|| -> Result<(), Error> {
                    let file = fs.read(&note)?;
                    let text = String::from_utf8_lossy(&file.bytes);
                    if !relink.concerns(&note, &text) {
                        return Ok(());
                    }
                    let edits = link_edits(&text, &relink.back(&note), &note, &relink);
                    if !edits.is_empty() {
                        fs.write(&note, apply(&text, edits).as_bytes(), Some(file.modified))?;
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    failures.push((note, error));
                }
            }
            failures
        };
        self.run(cx, job, |this, failures, cx| {
            if let Some((note, error)) = failures.first() {
                let more = if failures.len() > 1 { format!(" (and {} more notes)", failures.len() - 1) } else { String::new() };
                this.status = Some(format!("Could not update the links in {note}: {error}{more}"));
                cx.notify();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(paths: &[&str]) -> Index {
        let mut index = Index::new();
        for path in paths {
            let name = path.rsplit('/').next().unwrap().to_string();
            index.entry(name).or_default().push(path.to_string());
        }
        index
    }

    fn relink(from: &str, to: &str, before: &[&str], after: &[&str]) -> Relink {
        Relink { from: from.into(), to: to.into(), before: index(before), after: index(after) }
    }

    fn rewrite(text: &str, old_note: &str, new_note: &str, relink: &Relink) -> String {
        apply(text, link_edits(text, old_note, new_note, relink))
    }

    #[test]
    fn renaming_a_note_updates_wikilinks_and_markdown_links() {
        let r = relink(
            "projects/plans.md",
            "projects/Goals 2027.md",
            &["projects/plans.md", "index.md"],
            &["projects/Goals 2027.md", "index.md"],
        );
        let text = "[[plans]] [[plans#Q1|the plan]] ![[plans]] [p](projects/plans.md) [[other]] [w](https://plans.org)";
        assert_eq!(
            rewrite(text, "index.md", "index.md", &r),
            "[[Goals 2027]] [[Goals 2027#Q1|the plan]] ![[Goals 2027]] [p](projects/Goals%202027.md) [[other]] [w](https://plans.org)"
        );
    }

    #[test]
    fn a_name_two_files_share_gets_its_path() {
        let r = relink("a/x.md", "a/Same.md", &["a/x.md", "b/Same.md"], &["a/Same.md", "b/Same.md"]);
        assert_eq!(rewrite("[[x]]", "n.md", "n.md", &r), "[[a/Same]]");
    }

    #[test]
    fn moving_a_folder_updates_paths_inside_it() {
        let r = relink("pics", "media/pics", &["pics/a.png", "notes/n.md"], &["media/pics/a.png", "notes/n.md"]);
        assert_eq!(rewrite("![a](../pics/a.png) ![[pics/a.png]]", "notes/n.md", "notes/n.md", &r), "![a](../media/pics/a.png) ![[a.png]]");
    }

    #[test]
    fn a_moved_note_keeps_its_relative_links() {
        let r = relink("n.md", "deep/er/n.md", &["n.md", "pics/a.png"], &["deep/er/n.md", "pics/a.png"]);
        assert_eq!(rewrite("![a](pics/a.png) [[a.png]] [b](<pics/a.png>)", "n.md", "deep/er/n.md", &r), "![a](../../pics/a.png) [[a.png]] [b](<../../pics/a.png>)");
    }

    #[test]
    fn relative_paths_climb_out_of_folders() {
        assert_eq!(relative("", "a/b.md"), "a/b.md");
        assert_eq!(relative("a", "a/b.md"), "b.md");
        assert_eq!(relative("a/c", "a/b.md"), "../b.md");
        assert_eq!(relative("x/y", "z.md"), "../../z.md");
    }
}
