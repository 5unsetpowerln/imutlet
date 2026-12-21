//! Every note of the vault in memory, as a metadata cache: search, tags and
//! backlinks read it instead of the disk, which may be on another machine. It is
//! filled when the vault opens and kept current by saves, change notices, moves and
//! deletes.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::Context;
use imutlet_markdown::{LinkSpan, aliases, links, tags};
use imutlet_remote::{Error, FileData, Fs};

use super::Workspace;
use super::files::inside;
use super::search::Searchable;

pub(super) struct CachedNote {
    pub text: Arc<str>,
    pub modified: i64,
    pub tags: Arc<Vec<String>>,
    pub links: Arc<Vec<LinkSpan>>,
    /// The other names the note goes by, from its front matter.
    pub aliases: Arc<Vec<String>>,
}

#[derive(Default)]
pub(super) struct NoteCache {
    pub notes: HashMap<String, CachedNote>,
    /// Changes whenever a note does, so what is worked out from the notes can be kept
    /// until they change.
    pub version: u64,
    /// The notes by each alias, folded to lower case.
    by_alias: HashMap<String, Vec<String>>,
}

impl NoteCache {
    pub fn put(&mut self, path: String, text: &str, modified: i64) {
        let names = aliases(text);
        let old = self.notes.get(&path).map(|note| note.aliases.clone());
        if old.as_deref() != Some(&names) {
            for alias in old.iter().flat_map(|old| old.iter()) {
                if let Some(paths) = self.by_alias.get_mut(&alias.to_lowercase()) {
                    paths.retain(|known| *known != path);
                }
            }
            for alias in &names {
                self.by_alias.entry(alias.to_lowercase()).or_default().push(path.clone());
            }
            self.by_alias.retain(|_, paths| !paths.is_empty());
        }
        let note = CachedNote {
            text: Arc::from(text),
            modified,
            tags: Arc::new(tags(text)),
            links: Arc::new(links(text)),
            aliases: Arc::new(names),
        };
        self.notes.insert(path, note);
        self.version += 1;
    }

    /// The note with `alias` among its aliases, case ignored; the shortest path when
    /// several have it.
    pub fn by_alias(&self, alias: &str) -> Option<&str> {
        self.by_alias.get(&alias.to_lowercase())?.iter().min_by_key(|path| path.len()).map(String::as_str)
    }

    fn reindex_aliases(&mut self) {
        self.by_alias.clear();
        for (path, note) in &self.notes {
            for alias in note.aliases.iter() {
                self.by_alias.entry(alias.to_lowercase()).or_default().push(path.clone());
            }
        }
    }

    pub fn remove_inside(&mut self, path: &str) {
        self.notes.retain(|note, _| !inside(note, path));
        self.reindex_aliases();
        self.version += 1;
    }

    pub fn moved(&mut self, from: &str, to: &str) {
        let moved: Vec<String> = self.notes.keys().filter(|path| inside(path, from)).cloned().collect();
        for path in moved {
            if let Some(note) = self.notes.remove(&path) {
                self.notes.insert(format!("{to}{}", &path[from.len()..]), note);
            }
        }
        self.reindex_aliases();
        self.version += 1;
    }

    pub fn searchable(&self) -> Vec<Searchable> {
        self.notes.iter().map(|(path, note)| (path.clone(), note.text.clone(), note.tags.clone())).collect()
    }
}

fn read_notes(fs: &dyn Fs, paths: Vec<String>) -> Vec<(String, Option<FileData>)> {
    paths
        .into_iter()
        .filter_map(|path| match fs.read(&path) {
            Ok(file) => Some((path, Some(file))),
            Err(Error::NotFound(_)) => Some((path, None)),
            Err(_) => None,
        })
        .collect()
}

impl Workspace {
    /// Reads into memory every note of the index that is not there yet.
    pub(super) fn fill_cache(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self
            .index
            .values()
            .flatten()
            .filter(|path| path.ends_with(".md") && !self.cache.notes.contains_key(*path))
            .cloned()
            .collect();
        self.read_into_cache(paths, cx);
    }

    /// Reads again the notes among `paths`, which changed or went.
    pub(super) fn refresh_cache(&mut self, paths: &[String], cx: &mut Context<Self>) {
        let paths: Vec<String> = paths.iter().filter(|path| path.ends_with(".md")).cloned().collect();
        if !paths.is_empty() {
            self.read_into_cache(paths, cx);
        }
    }

    fn read_into_cache(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.run(cx, move |fs| read_notes(fs, paths), |this, files, cx| {
            for (path, file) in files {
                match file {
                    Some(file) => {
                        if this.cache.notes.get(&path).is_none_or(|note| note.modified != file.modified) {
                            this.cache.put(path, &String::from_utf8_lossy(&file.bytes), file.modified);
                        }
                    }
                    None => this.cache.remove_inside(&path),
                }
            }
            this.cache_changed(cx);
        })
        .detach();
    }

    /// What depends on the notes' text follows a change of it.
    pub(super) fn cache_changed(&mut self, cx: &mut Context<Self>) {
        self.run_search(cx);
        let editors: Vec<_> = self.tabs().filter(|tab| tab.note.is_some()).map(|tab| tab.editor.clone()).collect();
        for editor in editors {
            editor.update(cx, |editor, cx| editor.refresh_note_embeds(cx));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_notes_by_their_aliases_as_they_change() {
        let mut cache = NoteCache::default();
        cache.put("plan.md".into(), "---\naliases: [P1, First plan]\n---\nText", 0);
        cache.put("deep/plan.md".into(), "---\naliases: p1\n---\n", 0);
        assert_eq!(cache.by_alias("first PLAN"), Some("plan.md"));
        assert_eq!(cache.by_alias("P1"), Some("plan.md"));
        cache.put("plan.md".into(), "No front matter now", 1);
        assert_eq!(cache.by_alias("first plan"), None);
        assert_eq!(cache.by_alias("P1"), Some("deep/plan.md"));
        cache.moved("deep", "other");
        assert_eq!(cache.by_alias("P1"), Some("other/plan.md"));
        cache.remove_inside("other");
        assert_eq!(cache.by_alias("P1"), None);
    }
}
