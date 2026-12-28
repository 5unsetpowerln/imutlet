//! The note area: panes side by side, each holding tabs, each tab an editor of one
//! note with its own history to go back and forward through. Tabs of the same note
//! are kept in step: an edit in one shows in the others, and one of them saves it.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Image, MouseButton, MouseDownEvent, NavigationDirection, Subscription,
    Task, Window, div, prelude::*, px,
};
use imutlet_remote::Error;

use super::links::with_extension;
use super::files::{DragPreview, DraggedEntry};
use super::split::DraggedTab;
use super::{AUTOSAVE_DELAY, PRIMARY, Workspace, conflict_message, image_state, join, normalize, parent, timestamp};
use crate::editor::{Editor, EditorEvent, ImageState};
use crate::theme::{self, color};

pub(super) struct OpenNote {
    pub path: String,
    /// The modification time of the version on disk this one is based on.
    pub modified: i64,
    /// The editor's version that is on disk.
    pub saved_version: u64,
    pub saving: bool,
    /// The file changed elsewhere while it had unsaved edits here.
    pub conflict: bool,
}

pub(super) struct Tab {
    pub id: usize,
    pub editor: Entity<Editor>,
    /// What the editor's unresolved links were last worked out from: the note, its
    /// text's version (which starts again for each note), and the vault's file names
    /// and notes.
    pub unresolved_key: Option<(String, u64, usize, u64)>,
    pub note: Option<OpenNote>,
    /// A file the tab shows instead of a note: an image, an SVG or a PDF.
    pub file: Option<FileView>,
    /// The note being read into this tab.
    pub opening: Option<String>,
    pub back: Vec<String>,
    pub forward: Vec<String>,
    pub save_task: Option<Task<()>>,
    /// Where to put the cursor once the note being read is shown.
    pub reveal: Option<Reveal>,
    /// The find bar over the note, when open.
    pub find: Option<super::find::FindBar>,
    _subscription: Subscription,
}

/// A file shown in a tab: a picture, or the pages of a PDF.
pub(super) struct FileView {
    pub path: String,
    pub pages: Vec<ImageState>,
    /// The size of each page of a PDF, known before the pages are drawn.
    pub sizes: Vec<(f32, f32)>,
    /// Tells this showing of the file from a later one, which draws its pages anew.
    pub showing: u64,
}

impl Tab {
    pub fn path(&self) -> Option<&str> {
        self.note.as_ref().map(|note| note.path.as_str()).or(self.file.as_ref().map(|file| file.path.as_str()))
    }

    pub fn unsaved(&self, cx: &App) -> bool {
        self.note.as_ref().is_some_and(|note| note.saving || self.editor.read(cx).version() != note.saved_version)
    }

    fn title(&self) -> String {
        match self.path().or(self.opening.as_deref()) {
            Some(path) => {
                let name = path.rsplit('/').next().unwrap_or(path);
                name.strip_suffix(".md").unwrap_or(name).to_string()
            }
            None => "New tab".into(),
        }
    }
}

pub(super) struct Pane {
    pub tabs: Vec<Tab>,
    pub active: usize,
}

/// Where a tab puts the cursor once the note it reads is shown.
pub(super) enum Reveal {
    /// A range to select, as a search hit.
    Range(std::ops::Range<usize>),
    /// A heading to go to, as a link to `Note#Heading` asks.
    Heading(String),
}

/// The part of a note under a heading of a name, up to the next heading of the same
/// level or higher, as `![[Note#Heading]]` embeds it.
pub(super) fn section<'a>(text: &'a str, wanted: &str) -> Option<&'a str> {
    let wanted = wanted.trim().to_lowercase();
    let found = imutlet_markdown::headings(text);
    let index = found.iter().position(|heading| heading.text.to_lowercase() == wanted)?;
    let level = found[index].level;
    let end = found[index + 1..].iter().find(|heading| heading.level <= level).map_or(text.len(), |heading| heading.offset);
    Some(text[found[index].offset..end].trim_end())
}

/// Where a note's heading of a name starts, case ignored, as links name headings.
pub(super) fn heading_offset(text: &str, wanted: &str) -> Option<usize> {
    let wanted = wanted.trim().to_lowercase();
    imutlet_markdown::headings(text).into_iter().find(|heading| heading.text.to_lowercase() == wanted).map(|heading| heading.offset)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenIn {
    Current,
    NewTab,
    /// A tab of its own: the focused pane's tab already showing it, the active tab
    /// while it is empty, or else a new one.
    OwnTab,
}

/// Words: runs of letters, with each CJK character a word.
fn word_count(text: &str) -> usize {
    let cjk = |c: char| matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xac00..=0xd7af);
    let mut words = 0;
    let mut in_word = false;
    for c in text.chars() {
        if cjk(c) {
            words += 1;
            in_word = false;
        } else if c.is_alphanumeric() || c == '\'' || c == '-' || c == '_' {
            if !in_word {
                words += 1;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    words
}

impl Workspace {
    /// Tells the editor of each shown tab which of its links lead to no file, worked
    /// out again when its text, the notes or the files change.
    pub(super) fn update_unresolved(&mut self, cx: &mut Context<Self>) {
        let files = (self.index.len(), self.cache.version);
        let shown: Vec<usize> = self.panes.iter().filter_map(|pane| pane.tabs.get(pane.active)).map(|tab| tab.id).collect();
        for id in shown {
            let Some(tab) = self.tab(id).filter(|tab| tab.note.is_some()) else {
                continue;
            };
            let editor = tab.editor.clone();
            let key = (tab.path().unwrap_or_default().to_string(), editor.read(cx).version(), files.0, files.1);
            if tab.unresolved_key.as_ref() == Some(&key) {
                continue;
            }
            let dir = tab.path().map_or("", parent).to_string();
            let mut unresolved = std::collections::HashSet::new();
            for span in imutlet_markdown::links(editor.read(cx).text()) {
                let target = &span.target;
                if span.embed || target.is_empty() || target.contains("://") || target.starts_with("mailto:") {
                    continue;
                }
                let path = self.resolve(&dir, &with_extension(target), span.wiki);
                if !self.is_file(&path) {
                    unresolved.insert(target.clone());
                }
            }
            editor.update(cx, |editor, cx| editor.set_unresolved(unresolved, cx));
            if let Some(tab) = self.tab_mut(id) {
                tab.unresolved_key = Some(key);
            }
        }
    }
}

/// The text after the note's front matter, or all of it when it has none.
fn without_front_matter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return text;
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return &rest[offset..];
        }
    }
    text
}

impl Workspace {
    pub(super) fn make_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let id = self.next_tab;
        self.next_tab += 1;
        let editor = cx.new(|cx| Editor::new("", cx));
        let subscription = cx.subscribe_in(&editor, window, move |this, _, event: &EditorEvent, window, cx| {
            this.on_editor_event(id, event, window, cx)
        });
        Tab {
            id,
            editor,
            note: None,
            opening: None,
            unresolved_key: None,
            file: None,
            back: Vec::new(),
            forward: Vec::new(),
            save_task: None,
            reveal: None,
            find: None,
            _subscription: subscription,
        }
    }

    pub(super) fn active_tab(&self) -> Option<&Tab> {
        let pane = self.panes.get(self.pane)?;
        pane.tabs.get(pane.active)
    }

    pub(super) fn active_note(&self) -> Option<&OpenNote> {
        self.active_tab()?.note.as_ref()
    }

    pub(super) fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.panes.iter().flat_map(|pane| &pane.tabs)
    }

    pub(super) fn tabs_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.panes.iter_mut().flat_map(|pane| &mut pane.tabs)
    }

    pub(super) fn tab(&self, id: usize) -> Option<&Tab> {
        self.tabs().find(|tab| tab.id == id)
    }

    pub(super) fn tab_mut(&mut self, id: usize) -> Option<&mut Tab> {
        self.tabs_mut().find(|tab| tab.id == id)
    }

    /// Adds an empty tab after the focused pane's active one and makes it active.
    pub(super) fn add_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let tab = self.make_tab(window, cx);
        let id = tab.id;
        let pane = &mut self.panes[self.pane];
        let index = (pane.active + 1).min(pane.tabs.len());
        pane.tabs.insert(index, tab);
        pane.active = index;
        self.refocus = true;
        cx.notify();
        id
    }

    /// Opens a note in the focused pane, in its active tab or a new one.
    pub(super) fn open(&mut self, path: String, open_in: OpenIn, window: &mut Window, cx: &mut Context<Self>) {
        let open_in = match open_in {
            OpenIn::OwnTab => {
                let pane = &self.panes[self.pane];
                let showing = |tab: &Tab| tab.path().or(tab.opening.as_deref()) == Some(path.as_str());
                if let Some(index) = pane.tabs.iter().position(showing) {
                    self.panes[self.pane].active = index;
                    self.refocus = true;
                    cx.notify();
                    return;
                }
                let empty = self.active_tab().is_some_and(|tab| tab.path().is_none() && tab.opening.is_none());
                if empty { OpenIn::Current } else { OpenIn::NewTab }
            }
            open_in => open_in,
        };
        let id = match (open_in, self.active_tab()) {
            (OpenIn::Current, Some(tab)) => tab.id,
            _ => self.add_tab(window, cx),
        };
        self.load(id, path, true, cx);
    }

    /// Opens a note and selects `range` of it, as a search hit.
    pub(super) fn open_at(
        &mut self,
        path: String,
        range: Option<std::ops::Range<usize>>,
        open_in: OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = match (open_in, self.active_tab()) {
            (OpenIn::Current, Some(tab)) => tab.id,
            _ => self.add_tab(window, cx),
        };
        if let Some(tab) = self.tab_mut(id) {
            tab.reveal = range.map(Reveal::Range);
        }
        self.load(id, path, true, cx);
    }

    /// Switches the active note between editing and reading view.
    pub(super) fn toggle_reading(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_tab().filter(|tab| tab.note.is_some()).map(|tab| tab.editor.clone()) {
            editor.update(cx, |editor, cx| editor.set_reading(!editor.reading(), cx));
            cx.notify();
        }
    }

    /// Reads a note into a tab. With `remember`, the note it showed can be gone back to.
    pub(super) fn load(&mut self, id: usize, path: String, remember: bool, cx: &mut Context<Self>) {
        self.save(id, false, cx);
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if let Some(current) = tab.path().map(str::to_string)
            && current != path
            && remember
        {
            tab.back.push(current);
            tab.forward.clear();
        }
        tab.opening = Some(path.clone());
        cx.notify();
        if super::viewable(&path) {
            return self.load_file(id, path, cx);
        }
        let read = path.clone();
        self.run(cx, move |fs| fs.read(&read), move |this, result, cx| {
            if this.tab(id).and_then(|tab| tab.opening.as_deref()) != Some(path.as_str()) {
                return;
            }
            match result {
                Ok(file) => {
                    // A tab of the same note may hold edits not saved yet: show those.
                    let twin = this
                        .tabs()
                        .find(|tab| tab.id != id && tab.path() == Some(path.as_str()))
                        .and_then(|tab| Some((tab.editor.read(cx).text().to_string(), tab.note.as_ref()?.modified)));
                    let (text, modified) =
                        twin.unwrap_or_else(|| (String::from_utf8_lossy(&file.bytes).into_owned(), file.modified));
                    let tab = this.tab_mut(id).expect("checked above");
                    tab.opening = None;
                    tab.file = None;
                    let reveal = tab.reveal.take();
                    let version = tab.editor.update(cx, |editor, cx| {
                        editor.reset(&text, false, cx);
                        let range = match reveal {
                            Some(Reveal::Range(range)) => Some(range),
                            Some(Reveal::Heading(heading)) => heading_offset(&text, &heading).map(|offset| offset..offset),
                            None => None,
                        };
                        if let Some(range) = range {
                            editor.select_range(range, cx);
                        }
                        editor.version()
                    });
                    tab.note = Some(OpenNote { path: path.clone(), modified, saved_version: version, saving: false, conflict: false });
                    this.recent.retain(|recent| *recent != path);
                    this.recent.insert(0, path);
                    this.recent.truncate(50);
                    this.refocus = true;
                    this.status = None;
                }
                Err(error) => {
                    if let Some(tab) = this.tab_mut(id) {
                        tab.opening = None;
                    }
                    this.status = Some(format!("Could not open {path}: {error}"));
                }
            }
            cx.notify();
        })
        .detach();
    }

    /// Reads an image or an SVG into tab `id`, in place of its note.
    fn load_file(&mut self, id: usize, path: String, cx: &mut Context<Self>) {
        let read = path.clone();
        let pdf = super::is_pdf(&path);
        self.run(cx, move |fs| fs.read(&read).map(|file| file.bytes), move |this, result, cx| {
            let Some(tab) = this.tab_mut(id).filter(|tab| tab.opening.as_deref() == Some(path.as_str())) else {
                return;
            };
            tab.opening = None;
            match result {
                Ok(bytes) => {
                    static SHOWINGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                    let showing = SHOWINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    tab.note = None;
                    tab.save_task = None;
                    tab.find = None;
                    tab.editor.update(cx, |editor, cx| editor.reset("", false, cx));
                    let pages = if pdf { Vec::new() } else { vec![image_state(&path, bytes.clone())] };
                    tab.file = Some(FileView { path: path.clone(), pages, sizes: Vec::new(), showing });
                    if pdf {
                        this.draw_pdf(id, showing, bytes, cx);
                    }
                    this.recent.retain(|recent| *recent != path);
                    this.recent.insert(0, path);
                    this.status = None;
                }
                Err(error) => this.status = Some(format!("Could not open {path}: {error}")),
            }
            cx.notify();
        })
        .detach();
    }

    /// Draws the pages of a PDF shown in a tab in the background, one after another,
    /// and shows each as it is drawn, until the tab shows something else.
    fn draw_pdf(&mut self, id: usize, showing: u64, bytes: Vec<u8>, cx: &mut Context<Self>) {
        enum Drawn {
            Sizes(Vec<(f32, f32)>),
            Page(usize, ImageState),
            Failed(String),
        }
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        cx.background_executor()
            .spawn(async move {
                let pdf = match crate::render::Pdf::open(bytes) {
                    Ok(pdf) => pdf,
                    Err(error) => return drop(sender.unbounded_send(Drawn::Failed(error))),
                };
                let sizes = pdf.sizes();
                let count = sizes.len();
                if sender.unbounded_send(Drawn::Sizes(sizes)).is_err() {
                    return;
                }
                for index in 0..count {
                    let state = match pdf.page(index) {
                        Ok(picture) => ImageState::Ready { image: picture.image, width: picture.width, height: picture.height },
                        Err(error) => ImageState::Failed(error),
                    };
                    if sender.unbounded_send(Drawn::Page(index, state)).is_err() {
                        return;
                    }
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(drawn) = receiver.next().await {
                let shown = this.update(cx, |this, cx| {
                    let Some(file) = this.tab_mut(id).and_then(|tab| tab.file.as_mut()).filter(|file| file.showing == showing) else {
                        return false;
                    };
                    match drawn {
                        Drawn::Sizes(sizes) => {
                            file.pages = vec![ImageState::Loading; sizes.len()];
                            file.sizes = sizes;
                        }
                        Drawn::Page(index, state) => file.pages[index] = state,
                        Drawn::Failed(error) => file.pages = vec![ImageState::Failed(error)],
                    }
                    cx.notify();
                    true
                });
                if !matches!(shown, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn schedule_save(&mut self, id: usize, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update(cx, |this, cx| this.save(id, false, cx)).ok();
        });
        if let Some(tab) = self.tab_mut(id) {
            tab.save_task = Some(task);
        }
    }

    /// Writes a tab's note if it has unsaved edits. Unless `force`, the write is
    /// refused when the file changed on disk since it was read.
    pub(super) fn save(&mut self, id: usize, force: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let editor = tab.editor.read(cx);
        let version = editor.version();
        let Some(note) = tab.note.as_ref() else {
            return;
        };
        if note.saving || (!force && (note.conflict || version == note.saved_version)) {
            return;
        }
        let path = note.path.clone();
        let text = editor.text().to_string();
        let bytes = text.as_bytes().to_vec();
        let expected = (!force).then_some(note.modified);
        if let Some(note) = self.tab_mut(id).and_then(|tab| tab.note.as_mut()) {
            note.saving = true;
        }
        let write = path.clone();
        self.run(cx, move |fs| fs.write(&write, &bytes, expected), move |this, result, cx| {
            let current = this.tab(id).map(|tab| tab.editor.read(cx).version());
            let Some(note) = this.tab_mut(id).and_then(|tab| tab.note.as_mut()).filter(|note| note.path == path) else {
                return;
            };
            note.saving = false;
            match result {
                Ok(modified) => {
                    note.modified = modified;
                    note.saved_version = version;
                    note.conflict = false;
                    this.status = None;
                    for twin in this.tabs_mut().filter(|tab| tab.id != id) {
                        if let Some(note) = twin.note.as_mut().filter(|note| note.path == path) {
                            note.modified = modified;
                        }
                    }
                    this.cache.put(path.clone(), &text, modified);
                    this.cache_changed(cx);
                    if current != Some(version) {
                        this.schedule_save(id, cx);
                    }
                }
                Err(Error::Conflict { .. }) => {
                    note.conflict = true;
                    this.status = Some(conflict_message());
                }
                Err(error) => this.status = Some(format!("Could not save {path}: {error}")),
            }
            cx.notify();
        })
        .detach();
        cx.notify();
    }

    /// Shows a tab's text in the other tabs of its note, which then count it as saved:
    /// the tab it was typed in saves it.
    fn mirror(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(source) = self.tab(id) else {
            return;
        };
        let Some(path) = source.path().map(str::to_string) else {
            return;
        };
        let text = source.editor.read(cx).text().to_string();
        for twin in self.tabs_mut().filter(|tab| tab.id != id && tab.path() == Some(path.as_str())) {
            if twin.editor.read(cx).text() == text {
                continue;
            }
            let version = twin.editor.update(cx, |editor, cx| {
                editor.reset(&text, true, cx);
                editor.version()
            });
            if let Some(note) = twin.note.as_mut() {
                note.saved_version = version;
            }
        }
    }

    fn on_editor_event(&mut self, id: usize, event: &EditorEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Changed => {
                self.schedule_save(id, cx);
                self.mirror(id, cx);
                if self.tab(id).is_some_and(|tab| tab.find.is_some()) {
                    self.update_find(id, false, cx);
                }
                self.update_suggestions(id, cx);
                cx.notify();
            }
            EditorEvent::OpenLink { target, wiki } => self.open_link(id, target, *wiki, cx),
            EditorEvent::NeedImage { source, wiki } => self.load_image(id, source.clone(), *wiki, cx),
            EditorEvent::PasteImage(image) => self.paste_image(id, image, window, cx),
            EditorEvent::HoverLink(hover) => self.hover_link(id, hover.clone(), cx),
        }
    }

    fn note_dir(&self, id: usize) -> String {
        self.tab(id).and_then(Tab::path).map_or("", parent).to_string()
    }

    /// Writes a link to a file dropped from the sidebar where it was dropped in the
    /// note of tab `id`: [[name]] for a note, ![[name]] for an image, [[name]] with
    /// its extension for any other file, and the path when the name is not unique.
    fn drop_link(&mut self, id: usize, entry: &DraggedEntry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.tab(id).filter(|tab| tab.note.is_some()).map(|tab| tab.editor.clone()) else {
            return;
        };
        if !self.is_file(&entry.path) {
            self.status = Some("Only files can be linked by dropping them; folders cannot.".into());
            cx.notify();
            return;
        }
        let unique = self.index.get(&entry.name).is_none_or(|paths| paths.len() == 1);
        let written = if unique { entry.name.as_str() } else { entry.path.as_str() };
        let extension = entry.name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase());
        let link = match extension.as_deref() {
            Some("md") => format!("[[{}]]", written.strip_suffix(".md").unwrap_or(written)),
            Some(_) if super::viewable(written) => format!("![[{written}]]"),
            _ => format!("[[{written}]]"),
        };
        let position = window.mouse_position();
        editor.update(cx, |editor, cx| editor.insert_at_point(position, &link, window, cx));
    }

    /// Stores a pasted image next to the tab's note and embeds it where the cursor is.
    fn paste_image(&mut self, id: usize, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.tab(id).filter(|tab| tab.note.is_some()).map(|tab| tab.editor.clone()) else {
            self.status = Some("Open a note to paste an image into.".into());
            cx.notify();
            return;
        };
        let dir = self.note_dir(id);
        let (stamp, extension) = (timestamp(), image.format().extension());
        let mut name = format!("Pasted image {stamp}.{extension}");
        let mut number = 1;
        while self.index.contains_key(&name) {
            name = format!("Pasted image {stamp} {number}.{extension}");
            number += 1;
        }
        let path = join(&dir, &name);
        let bytes = image.bytes().to_vec();
        let state = image_state(&name, bytes.clone());
        self.index_file(path.clone());
        editor.update(cx, |editor, cx| {
            editor.set_image(&name, state, cx);
            editor.insert(&format!("![[{name}]]"), window, cx);
        });
        let write = path.clone();
        self.run(cx, move |fs| fs.write(&write, &bytes, None), move |this, result, cx| {
            if let Err(error) = result {
                this.status = Some(format!("Could not save the pasted image {path}: {error}"));
                cx.notify();
            }
        })
        .detach();
    }

    fn load_image(&mut self, id: usize, source: String, wiki: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let editor = tab.editor.clone();
        let note = tab.path().map(str::to_string);
        let shown = note.clone();
        // The tab may show another note by the time the image is read, where the
        // source may mean another file.
        let still = move |this: &Workspace| this.tab(id).and_then(Tab::path).map(str::to_string) == shown;
        self.load_image_into(editor, note, source, wiki, still, cx);
    }

    /// Hands `editor`, showing the note at `note`, the image or note it embeds as
    /// `source`, unless `still` says it shows something else by then.
    pub(super) fn load_image_into(
        &mut self,
        editor: Entity<Editor>,
        note: Option<String>,
        source: String,
        wiki: bool,
        still: impl Fn(&Workspace) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        let dir = note.as_deref().map_or("", parent).to_string();
        if source.contains("://") || source.starts_with("data:") {
            let state = ImageState::Failed("images from the web are not loaded".into());
            editor.update(cx, |editor, cx| editor.set_image(&source, state, cx));
            return;
        }
        // A note, or a part of one: "Note", "Note#Heading", "#Heading" of this note.
        let (file, heading) = source.split_once('#').map_or((source.as_str(), None), |(file, heading)| (file, Some(heading)));
        let is_note = !file.rsplit('/').next().unwrap_or(file).contains('.') || file.ends_with(".md");
        if is_note {
            let text = if file.is_empty() {
                Some(editor.read(cx).text().to_string())
            } else {
                let path = self.resolve(&dir, &with_extension(file), wiki);
                self.cache.notes.get(&path).map(|cached| cached.text.to_string())
            };
            let state = match text {
                Some(text) => match heading {
                    Some(heading) => match section(&text, heading) {
                        Some(part) => ImageState::Note(part.into()),
                        None => ImageState::Failed(format!("no heading {heading} in {file}")),
                    },
                    None => ImageState::Note(text.into()),
                },
                None if self.cache.notes.is_empty() => return,
                None => ImageState::Failed(format!("{file} is not a note of this vault")),
            };
            editor.update(cx, |editor, cx| editor.set_image(&source, state, cx));
            return;
        }
        // "file.pdf#page=2" embeds the second page.
        let (file, page) = match source.split_once('#') {
            Some((file, fragment)) if super::is_pdf(file) => (file, fragment.strip_prefix("page=").and_then(|page| page.parse().ok()).unwrap_or(1)),
            _ => (source.as_str(), 1),
        };
        let path = self.resolve(&dir, file, wiki);
        let read = move |fs: &dyn imutlet_remote::Fs| {
            fs.read(&path).map(|file| if super::is_pdf(&path) { super::pdf_state(&path, file.bytes, page) } else { image_state(&path, file.bytes) })
        };
        self.run(cx, read, move |this, result, cx| {
            if !still(this) {
                return;
            }
            let state = result.unwrap_or_else(|error| ImageState::Failed(error.to_string()));
            editor.update(cx, |editor, cx| editor.set_image(&source, state, cx));
        })
        .detach();
    }

    fn open_link(&mut self, id: usize, target: &str, wiki: bool, cx: &mut Context<Self>) {
        if target.contains("://") || target.starts_with("mailto:") {
            cx.open_url(target);
            return;
        }
        // "Note#Heading", or "Note#Heading#Subheading": the last heading is the one meant.
        let (target, heading) = match target.split_once('#') {
            Some((file, headings)) => (file, headings.rsplit('#').next().filter(|heading| !heading.is_empty())),
            None => (target, None),
        };
        if target.is_empty() {
            let Some(heading) = heading else {
                return;
            };
            if let Some(editor) = self.tab(id).map(|tab| tab.editor.clone()) {
                let offset = heading_offset(editor.read(cx).text(), heading);
                editor.update(cx, |editor, cx| offset.map(|offset| editor.select_range(offset..offset, cx)));
            }
            return;
        }
        let name = if target.rsplit('/').next().is_some_and(|name| name.contains('.')) {
            target.to_string()
        } else {
            format!("{target}.md")
        };
        let path = self.resolve(&self.note_dir(id), &name, wiki);
        self.show_tab(id);
        let file_name = path.rsplit('/').next().unwrap_or(&path);
        let exists = self.index.get(file_name).is_some_and(|paths| paths.contains(&path));
        if !exists && path.ends_with(".md") {
            // A link to a note that does not exist creates it: a
            // wikilink by name in the vault's root, any other at the path it names.
            let new_path = if wiki { normalize(&name) } else { path };
            self.create_note(new_path, cx);
            return;
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.reveal = heading.map(|heading| Reveal::Heading(heading.to_string()));
        }
        self.load(id, path, true, cx);
    }

    /// Reloads the tabs of notes changed elsewhere that have no edits of their own.
    pub(super) fn reload_changed(&mut self, paths: &[String], cx: &mut Context<Self>) {
        let ids: Vec<(usize, String)> = self
            .tabs()
            .filter_map(|tab| tab.note.as_ref().filter(|note| !note.saving && paths.contains(&note.path)).map(|note| (tab.id, note.path.clone())))
            .collect();
        for (id, path) in ids {
            let read = path.clone();
            self.run(cx, move |fs| fs.read(&read), move |this, result, cx| {
                let Some(tab) = this.tab_mut(id) else {
                    return;
                };
                let editor_version = tab.editor.read(cx).version();
                let editor = tab.editor.clone();
                let Some(note) = tab.note.as_mut().filter(|note| note.path == path && !note.saving) else {
                    return;
                };
                // A note removed elsewhere stays open with its text, to be saved again.
                let Ok(file) = result else {
                    return;
                };
                if file.modified == note.modified {
                    return;
                }
                if editor_version != note.saved_version {
                    note.conflict = true;
                    this.status = Some(conflict_message());
                } else {
                    let text = String::from_utf8_lossy(&file.bytes).into_owned();
                    note.modified = file.modified;
                    note.saved_version = editor.update(cx, |editor, cx| {
                        editor.reset(&text, true, cx);
                        editor.version()
                    });
                }
                cx.notify();
            })
            .detach();
        }
    }

    /// Closes a tab, writing its unsaved edits first. A pane left with no tabs goes,
    /// unless it is the last, which gets an empty tab.
    pub(super) fn close_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab(id)
            && let Some(note) = tab.note.as_ref()
            && tab.editor.read(cx).version() != note.saved_version
            && !note.saving
        {
            let (path, bytes) = (note.path.clone(), tab.editor.read(cx).text().as_bytes().to_vec());
            let expected = (!note.conflict).then_some(note.modified);
            let write = path.clone();
            self.run(cx, move |fs| fs.write(&write, &bytes, expected), move |this, result, cx| {
                if let Err(error) = result {
                    this.status = Some(format!("Could not save {path} when its tab closed: {error}"));
                    cx.notify();
                }
            })
            .detach();
        }
        self.drop_tab(id, window, cx);
    }

    /// Takes a tab away without saving it.
    pub(super) fn drop_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane_index) = self.panes.iter().position(|pane| pane.tabs.iter().any(|tab| tab.id == id)) else {
            return;
        };
        let pane = &mut self.panes[pane_index];
        let index = pane.tabs.iter().position(|tab| tab.id == id).expect("found above");
        pane.tabs.remove(index);
        if index < pane.active || pane.active >= pane.tabs.len() {
            pane.active = pane.active.saturating_sub(1);
        }
        if pane.tabs.is_empty() {
            if self.panes.len() > 1 {
                self.remove_pane(pane_index);
            } else {
                let tab = self.make_tab(window, cx);
                self.panes[pane_index].tabs.push(tab);
                self.panes[pane_index].active = 0;
            }
        }
        self.refocus = true;
        cx.notify();
    }

    /// Closes the tab of a note that left the vault, or empties it when it is the only
    /// tab left.
    pub(super) fn forget_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let only = self.panes.len() == 1 && self.panes[0].tabs.len() == 1;
        if only {
            if let Some(tab) = self.tab_mut(id) {
                tab.note = None;
                tab.save_task = None;
                tab.editor.update(cx, |editor, cx| editor.reset("", false, cx));
            }
        } else if let Some(pane_index) = self.panes.iter().position(|pane| pane.tabs.iter().any(|tab| tab.id == id)) {
            let pane = &mut self.panes[pane_index];
            let index = pane.tabs.iter().position(|tab| tab.id == id).expect("found above");
            pane.tabs.remove(index);
            if index < pane.active || pane.active >= pane.tabs.len() {
                pane.active = pane.active.saturating_sub(1);
            }
            if pane.tabs.is_empty() {
                self.remove_pane(pane_index);
            }
        }
        self.refocus = true;
        cx.notify();
    }

    pub(super) fn go_back(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab().map(|tab| tab.id) else {
            return;
        };
        let tab = self.tab_mut(id).expect("active");
        let target = if forward { tab.forward.pop() } else { tab.back.pop() };
        let Some(target) = target else {
            return;
        };
        if let Some(current) = tab.path().map(str::to_string) {
            if forward { tab.back.push(current) } else { tab.forward.push(current) }
        }
        self.load(id, target, false, cx);
    }

    pub(super) fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let pane = &mut self.panes[self.pane];
        let count = pane.tabs.len() as isize;
        pane.active = (pane.active as isize + step).rem_euclid(count) as usize;
        self.refocus = true;
        cx.notify();
    }

    fn render_tab_bar(&self, pane_index: usize, pane: &Pane, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = pane_index == self.pane;
        let tabs: Vec<_> = pane
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let active = index == pane.active;
                let id = tab.id;
                div()
                    .id(("tab", id))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .max_w(px(200.))
                    .h_full()
                    .border_r_1()
                    .border_color(color(theme::BORDER))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .bg(color(if active { theme::BACKGROUND } else { theme::PANEL }))
                    .text_color(color(if active && focused { theme::TEXT } else { theme::MUTED }))
                    // The tab typing goes to has a thin line of the accent colour on top.
                    .relative()
                    .when(active && focused, |tab| {
                        tab.child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(theme::faded(theme::ACCENT, 0xcc)))
                    })
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(tab.title()))
                    .child(
                        div()
                            .id(("close-tab", id))
                            .w(px(16.))
                            .flex()
                            .justify_center()
                            .rounded(px(3.))
                            .hover(|style| style.bg(color(theme::BORDER)))
                            .child("\u{00d7}")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(id, window, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pane = pane_index;
                        this.panes[pane_index].active = index;
                        this.refocus = true;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| this.close_tab(id, window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| this.show_tab_menu(id, event.position, cx)),
                    )
                    .on_drag(DraggedTab { id, title: tab.title() }, |tab, _, _, cx| cx.new(|_| DragPreview::new(tab.title.clone())))
                    .drag_over::<DraggedTab>(|style, _, _, _| style.bg(color(theme::BORDER)))
                    .on_drop(cx.listener(move |this, tab: &DraggedTab, _, cx| {
                        cx.stop_propagation();
                        this.move_tab(tab.id, pane_index, Some(index), cx);
                    }))
            })
            .collect();
        div()
            .id(("tab-bar", pane_index))
            .flex()
            .flex_row()
            .flex_none()
            .h(px(32.))
            .overflow_x_scroll()
            .bg(color(theme::PANEL))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .on_drop(cx.listener(move |this, tab: &DraggedTab, _, cx| this.move_tab(tab.id, pane_index, None, cx)))
            .children(tabs)
            .child(
                div()
                    .id(("new-tab", pane_index))
                    .px(px(10.))
                    .h_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_color(color(theme::MUTED))
                    .hover(|style| style.text_color(color(theme::TEXT)))
                    .child("+")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.pane = pane_index;
                        this.add_tab(window, cx);
                    })),
            )
    }

    /// A tab's note, or, while it has none, what to do: an editor with no note behind
    /// it would take typing that is saved nowhere.
    fn render_tab_body(&self, tab: Option<&Tab>, cx: &mut Context<Self>) -> AnyElement {
        if let Some(file) = tab.and_then(|tab| tab.file.as_ref()) {
            return render_file(file);
        }
        if let Some(tab) = tab.filter(|tab| tab.note.is_some()) {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .children(tab.find.as_ref().map(|bar| self.render_find_bar(tab.id, bar, cx)))
                .child({
                    let id = tab.id;
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .on_drop(cx.listener(move |this, entry: &DraggedEntry, window, cx| this.drop_link(id, entry, window, cx)))
                        .child(tab.editor.clone())
                })
                .into_any_element();
        }
        let prompt = if self.fs.is_none() || tab.is_some_and(|tab| tab.opening.is_some()) {
            "Opening...".to_string()
        } else {
            format!("Open a note from the sidebar, or press {PRIMARY}+N to create one.")
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.))
            .text_color(color(theme::MUTED))
            .child(prompt)
            .into_any_element()
    }

    /// Where the active tab's note or file is in the vault: its folders, each of which
    /// shows itself in the file tree when clicked, and its name.
    fn render_path_bar(&self, pane_index: usize, tab: &Tab, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let path = tab.path()?.to_string();
        let parts: Vec<&str> = path.split('/').collect();
        let (name, folders) = parts.split_last()?;
        let name = if tab.note.is_some() { name.strip_suffix(".md").unwrap_or(name) } else { name };
        let separator = || div().px(px(6.)).text_color(theme::faded(theme::MUTED, 0x99)).child("\u{203a}");
        let mut bar = div()
            .id(("path-bar", pane_index))
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .h(px(26.))
            .px(px(14.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.))
            .text_color(color(theme::MUTED))
            .bg(color(theme::BACKGROUND));
        for (depth, folder) in folders.iter().enumerate() {
            let dir = folders[..=depth].join("/");
            bar = bar
                .child(
                    div()
                        .id(("path-folder", pane_index * 1000 + depth))
                        .cursor_pointer()
                        .hover(|style| style.text_color(color(theme::TEXT)))
                        .child(folder.to_string())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.reveal_dir(&dir, cx))),
                )
                .child(separator());
        }
        Some(bar.child(div().overflow_hidden().text_ellipsis().text_color(color(theme::TEXT)).child(name.to_string())))
    }

    /// A pane: its tab bar over its active tab.
    pub(super) fn render_pane(&self, index: usize, pane: &Pane, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.pane != index {
                        this.pane = index;
                        cx.notify();
                    }
                }),
            )
            .child(self.render_tab_bar(index, pane, cx))
            .children(pane.tabs.get(pane.active).and_then(|tab| self.render_path_bar(index, tab, cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(self.render_tab_body(pane.tabs.get(pane.active), cx))
                    // Where a dragged tab can go.
                    .when(cx.has_active_drag(), |body| body.children(self.drop_zones(index, cx))),
            )
    }

    pub(super) fn render_panes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_node(&self.pane_tree, Vec::new(), cx)
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.go_back(false, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.go_back(true, cx)),
            )
    }

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Which view the note is in; a click switches, as Ctrl+E does.
        let mode = self.active_tab().filter(|tab| tab.note.is_some()).map(|tab| {
            let reading = tab.editor.read(cx).reading();
            div()
                .id("view-mode")
                .flex_none()
                .mr(px(12.))
                .cursor_pointer()
                .text_color(color(if reading { theme::LINK } else { theme::MUTED }))
                .hover(|style| style.text_color(color(theme::TEXT)))
                .child(if reading { "Reading" } else { "Editing" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_reading(cx)))
        });
        let counts = self.active_tab().filter(|tab| tab.note.is_some()).map(|tab| {
            // The front matter is not part of what the note says.
            let text = without_front_matter(tab.editor.read(cx).text());
            let words = word_count(text);
            let characters = text.chars().filter(|c| !c.is_whitespace()).count();
            format!("{words} words  {characters} characters")
        });
        div()
            .flex()
            .flex_row()
            .flex_none()
            .justify_between()
            .gap(px(16.))
            .px(px(12.))
            .py(px(3.))
            .text_size(px(12.))
            .bg(color(theme::PANEL))
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(color(theme::ERROR))
                    .child(self.status.clone().unwrap_or_default()),
            )
            .children(mode)
            .child(div().flex_none().text_color(color(theme::MUTED)).child(counts.unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::{heading_offset, section, without_front_matter, word_count};

    #[test]
    fn embeds_the_section_under_a_heading() {
        let text = "# A\nintro\n## B\nbody\n### C\ndeeper\n## D\nlast\n";
        assert_eq!(section(text, "b"), Some("## B\nbody\n### C\ndeeper"));
        assert_eq!(section(text, "D"), Some("## D\nlast"));
        assert_eq!(section(text, "none"), None);
    }

    #[test]
    fn finds_headings_by_name_ignoring_case() {
        let text = "# Top\n\nbody\n\n## The List\n";
        assert_eq!(heading_offset(text, "the list"), Some(text.find("## The").unwrap()));
        assert_eq!(heading_offset(text, " Top "), Some(0));
        assert_eq!(heading_offset(text, "missing"), None);
    }

    #[test]
    fn counts_words_and_each_cjk_character() {
        assert_eq!(word_count("Hello, world! It's fine."), 4);
        assert_eq!(word_count("\u{65e5}\u{672c}\u{8a9e} and text"), 5);
        assert_eq!(word_count(""), 0);
        assert_eq!(word_count(without_front_matter("---\ntitle: x\ntags: [a, b]\n---\n# Plan\n\nBody text.")), 3);
        assert_eq!(without_front_matter("---\nnot closed"), "---\nnot closed");
    }
}

/// A file shown in a tab: the picture at its own size, made smaller to fit.
fn render_file(file: &FileView) -> AnyElement {
    let page = |state: &ImageState, _: Option<(f32, f32)>| match state {
        ImageState::Ready { image, width, height } => {
            gpui::img(image.clone()).w(px(*width)).h(px(*height)).max_w_full().max_h_full().object_fit(gpui::ObjectFit::Contain).into_any_element()
        }
        ImageState::Failed(reason) => div().text_color(color(theme::ERROR)).child(reason.clone()).into_any_element(),
        _ => div().text_color(color(theme::MUTED)).child("Opening...").into_any_element(),
    };
    if !super::is_pdf(&file.path) {
        let body = file.pages.first().map_or_else(|| page(&ImageState::Loading, None), |state| page(state, None));
        return div().id("file-view").size_full().p(px(24.)).flex().items_center().justify_center().child(body).into_any_element();
    }
    // The pages of a PDF, one under another, as wide as the tab lets them be.
    let pages: Vec<AnyElement> = if file.pages.is_empty() {
        vec![page(&ImageState::Loading, None)]
    } else {
        file.pages
            .iter()
            .enumerate()
            .map(|(index, state)| {
                // A page is a box of the page's shape, as wide as the tab up to one and a half
                // times its own width, that the picture fills once it is drawn; an img alone
                // would take its height from the picture's pixels.
                let size = match state {
                    ImageState::Ready { width, height, .. } => Some((*width, *height)),
                    _ => file.sizes.get(index).copied(),
                };
                let Some((width, height)) = size.filter(|(width, height)| *width >= 1. && *height >= 1.) else {
                    return page(state, None);
                };
                let mut sheet = div().relative().w_full().max_w(px(width * 1.5)).bg(color(theme::SURFACE));
                sheet.style().aspect_ratio = Some(width / height);
                match state {
                    ImageState::Ready { image, .. } => sheet.child(gpui::img(image.clone()).absolute().inset_0().size_full()).into_any_element(),
                    ImageState::Failed(_) => sheet.child(page(state, None)).into_any_element(),
                    _ => sheet.into_any_element(),
                }
            })
            .collect()
    };
    div()
        .id("file-view")
        .size_full()
        .overflow_y_scroll()
        .child(div().flex().flex_col().items_center().gap(px(16.)).p(px(24.)).children(pages))
        .into_any_element()
}
