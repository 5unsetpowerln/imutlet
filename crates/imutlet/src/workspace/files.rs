//! Creating, renaming and deleting the vault's files from the sidebar: a context
//! menu, a prompt for names and a confirmation before deleting.

use gpui::{
    ClickEvent, Context, Entity, FocusHandle, Focusable, MouseButton, MouseDownEvent, Pixels, Point, SharedString,
    Subscription, Window, anchored, deferred, div, prelude::*, px,
};
use imutlet_remote::{Error, Fs};

use super::{TRASH, Workspace, join, parent};
use crate::theme::{self, color};
use crate::ui::text_input::{Cancel, Confirm};
use crate::ui::{TextInput, TextInputEvent};

#[derive(Clone, Debug)]
pub(super) enum FileAction {
    NewNote { dir: String },
    NewFolder { dir: String },
    Rename { path: String, is_dir: bool },
    Delete { path: String, is_dir: bool },
    ToggleBookmark { path: String },
    /// Moves the text selected in tab `id` into a new note next to its own, leaving a
    /// link in its place.
    Extract { id: usize, range: std::ops::Range<usize>, text: String },
}

pub(super) struct Menu {
    position: Point<Pixels>,
    items: Vec<(SharedString, MenuChoice)>,
}

/// What a menu item does.
#[derive(Clone)]
pub(super) enum MenuChoice {
    File(FileAction),
    /// Shows tab `id`'s note in a new pane right of its own, or below it.
    Split { id: usize, vertical: bool },
    CloseTab(usize),
    /// Closes the other tabs of tab `id`'s pane.
    CloseOthers(usize),
}

pub(super) struct Prompt {
    title: SharedString,
    input: Entity<TextInput>,
    action: FileAction,
    error: Option<String>,
    busy: bool,
    _subscription: Subscription,
}

pub(super) struct ConfirmDelete {
    message: String,
    action: FileAction,
    focus_handle: FocusHandle,
}

/// A sidebar row being dragged to another folder.
#[derive(Clone)]
pub(super) struct DraggedEntry {
    pub path: String,
    pub name: String,
}

/// What follows the pointer while a row is dragged.
pub(super) struct DragPreview {
    name: String,
}

impl DragPreview {
    pub(super) fn new(name: String) -> Self {
        Self { name }
    }
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(3.))
            .rounded(px(4.))
            .bg(color(theme::SURFACE))
            .border_1()
            .border_color(color(theme::LINK))
            .text_size(px(13.))
            .text_color(color(theme::TEXT))
            .child(self.name.clone())
    }
}

pub(super) enum Overlay {
    Menu(Menu),
    Picker(super::picker::Picker),
    Settings(super::settings_view::SettingsDialog),
    Prompt(Prompt),
    Confirm(ConfirmDelete),
    /// A question from ssh.
    Ask(super::ask::AskDialog),
}

/// A tab whose note is moving: out of autosave meanwhile, with its unsaved text,
/// which is written to the old path before the move.
pub(super) struct HeldNote {
    id: usize,
    path: String,
    unsaved: Option<Vec<u8>>,
    version: u64,
    modified: i64,
}

/// Checks a name typed for a file or folder, and gives the file name to use: a note
/// gets ".md" unless it has it.
pub(super) fn file_name(typed: &str, note: bool) -> Result<String, String> {
    let name = typed.trim();
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name.contains(['/', '\\']) {
        return Err("A name cannot hold / or \\.".into());
    }
    if name.starts_with('.') {
        return Err("A name cannot start with a dot.".into());
    }
    if note && !name.ends_with(".md") { Ok(format!("{name}.md")) } else { Ok(name.to_string()) }
}

/// The path a file or folder moved to the trash goes to: its name in the vault's
/// trash folder, numbered when that is taken.
fn trash_path(fs: &dyn Fs, path: &str) -> Result<String, Error> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    for number in 0..10_000 {
        let candidate = if number == 0 { name.to_string() } else { format!("{stem} {number}{extension}") };
        let target = join(TRASH, &candidate);
        if fs.stat(&target)?.is_none() {
            return Ok(target);
        }
    }
    Err(Error::Io(format!("no free name for {name} in the trash")))
}

impl Workspace {
    pub(super) fn show_menu(&mut self, position: Point<Pixels>, path: Option<(String, bool)>, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        match path {
            Some((path, true)) => {
                items.push(("New note".into(), MenuChoice::File(FileAction::NewNote { dir: path.clone() })));
                items.push(("New folder".into(), MenuChoice::File(FileAction::NewFolder { dir: path.clone() })));
                items.push((self.bookmark_label(&path), MenuChoice::File(FileAction::ToggleBookmark { path: path.clone() })));
                items.push(("Rename...".into(), MenuChoice::File(FileAction::Rename { path: path.clone(), is_dir: true })));
                items.push(("Delete".into(), MenuChoice::File(FileAction::Delete { path, is_dir: true })));
            }
            Some((path, false)) => {
                items.push((self.bookmark_label(&path), MenuChoice::File(FileAction::ToggleBookmark { path: path.clone() })));
                items.push(("Rename...".into(), MenuChoice::File(FileAction::Rename { path: path.clone(), is_dir: false })));
                items.push(("Delete".into(), MenuChoice::File(FileAction::Delete { path, is_dir: false })));
            }
            None => {
                items.push(("New note".into(), MenuChoice::File(FileAction::NewNote { dir: String::new() })));
                items.push(("New folder".into(), MenuChoice::File(FileAction::NewFolder { dir: String::new() })));
            }
        }
        self.overlay = Some(Overlay::Menu(Menu { position, items }));
        cx.notify();
    }

    pub(super) fn show_tab_menu(&mut self, id: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let items = vec![
            ("Split right".into(), MenuChoice::Split { id, vertical: false }),
            ("Split down".into(), MenuChoice::Split { id, vertical: true }),
            ("Close".into(), MenuChoice::CloseTab(id)),
            ("Close others".into(), MenuChoice::CloseOthers(id)),
        ];
        self.overlay = Some(Overlay::Menu(Menu { position, items }));
        cx.notify();
    }

    fn choose(&mut self, choice: MenuChoice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            MenuChoice::File(action) => self.start(action, window, cx),
            MenuChoice::Split { id, vertical } => {
                self.show_tab(id);
                self.split_pane(vertical, window, cx);
            }
            MenuChoice::CloseTab(id) => self.close_tab(id, window, cx),
            MenuChoice::CloseOthers(id) => {
                let others: Vec<usize> = self
                    .panes
                    .iter()
                    .find(|pane| pane.tabs.iter().any(|tab| tab.id == id))
                    .map(|pane| pane.tabs.iter().map(|tab| tab.id).filter(|&other| other != id).collect())
                    .unwrap_or_default();
                for other in others {
                    self.close_tab(other, window, cx);
                }
                self.show_tab(id);
            }
        }
    }

    fn bookmark_label(&self, path: &str) -> SharedString {
        if self.vault_settings.bookmarks.iter().any(|bookmark| bookmark == path) { "Remove bookmark" } else { "Bookmark" }.into()
    }

    /// Starts an action: asks for a name, or to confirm a delete.
    pub(super) fn start(&mut self, action: FileAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.fs.is_none() {
            return;
        }
        if let FileAction::ToggleBookmark { path } = &action {
            self.toggle_bookmark(path.clone(), cx);
            return;
        }
        if let FileAction::Delete { path, is_dir } = &action {
            let kind = if *is_dir { "the folder" } else { "" };
            let message = format!("Delete {kind} \"{path}\"? It moves to {TRASH} in the vault.").replace("  ", " ");
            let focus_handle = cx.focus_handle();
            window.focus(&focus_handle, cx);
            self.overlay = Some(Overlay::Confirm(ConfirmDelete { message, action, focus_handle }));
            cx.notify();
            return;
        }
        let (title, text, selected) = match &action {
            FileAction::NewNote { dir } => (format!("New note in {}", shown_dir(dir)), "Untitled".to_string(), None),
            FileAction::NewFolder { dir } => (format!("New folder in {}", shown_dir(dir)), "New folder".to_string(), None),
            FileAction::Rename { path, is_dir } => {
                let name = path.rsplit('/').next().unwrap_or(path);
                let shown = if !is_dir && name.ends_with(".md") { name.trim_end_matches(".md") } else { name };
                // A file's extension stays out of the selection, as in file managers.
                let stem = if *is_dir || name.ends_with(".md") { shown.len() } else { shown.rfind('.').unwrap_or(shown.len()) };
                (format!("Rename {path}"), shown.to_string(), Some(0..stem))
            }
            FileAction::Extract { .. } => ("Extract the selection to a new note".to_string(), "Untitled".to_string(), None),
            // Handled above, without a prompt.
            FileAction::Delete { .. } | FileAction::ToggleBookmark { .. } => unreachable!(),
        };
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Name", cx);
            let selected = selected.unwrap_or(0..text.len());
            input.set_text(&text, selected, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Confirm { .. } => this.confirm_prompt(window, cx),
            TextInputEvent::Cancel => this.close_overlay(window, cx),
            TextInputEvent::Changed => {
                if let Some(Overlay::Prompt(prompt)) = &mut this.overlay {
                    prompt.error = None;
                    cx.notify();
                }
            }
            TextInputEvent::Up | TextInputEvent::Down => {}
        });
        window.focus(&input.focus_handle(cx), cx);
        self.overlay =
            Some(Overlay::Prompt(Prompt { title: title.into(), input, action, error: None, busy: false, _subscription: subscription }));
        cx.notify();
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn prompt_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(Overlay::Prompt(prompt)) = &mut self.overlay {
            prompt.error = Some(error);
            prompt.busy = false;
        } else {
            self.status = Some(error);
        }
        cx.notify();
    }

    fn confirm_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Overlay::Prompt(prompt)) = &mut self.overlay else {
            return;
        };
        if prompt.busy {
            return;
        }
        let typed = prompt.input.read(cx).text().to_string();
        let action = prompt.action.clone();
        let note = match &action {
            FileAction::NewNote { .. } | FileAction::Extract { .. } => true,
            FileAction::Rename { path, is_dir } => !is_dir && path.ends_with(".md"),
            _ => false,
        };
        let name = match file_name(&typed, note) {
            Ok(name) => name,
            Err(error) => return self.prompt_failed(error, cx),
        };
        prompt.busy = true;
        match action {
            FileAction::NewNote { dir } => self.create_note(join(&dir, &name), cx),
            FileAction::NewFolder { dir } => self.create_folder(join(&dir, &name), cx),
            FileAction::Rename { path, .. } => {
                let target = join(parent(&path), &name);
                if target == path {
                    self.close_overlay(window, cx);
                } else {
                    self.move_path(path, target, cx);
                }
            }
            FileAction::Extract { id, range, text } => {
                let dir = self.tab(id).and_then(|tab| tab.path()).map_or("", parent).to_string();
                self.extract(id, range, text, join(&dir, &name), cx);
            }
            FileAction::Delete { .. } | FileAction::ToggleBookmark { .. } => {}
        }
    }

    /// Writes `text` to a new note at `path`, then puts a link to it in place of
    /// `range` in tab `id`, if that range still holds the text.
    fn extract(&mut self, id: usize, range: std::ops::Range<usize>, text: String, path: String, cx: &mut Context<Self>) {
        let (target, bytes) = (path.clone(), text.clone().into_bytes());
        let job = move |fs: &dyn Fs| {
            if fs.stat(&target)?.is_some() {
                return Err(Error::Io(format!("{target} already exists")));
            }
            fs.write(&target, &bytes, None).map(drop)
        };
        self.run(cx, job, move |this, result, cx| {
            if let Err(error) = result {
                return this.prompt_failed(error.to_string(), cx);
            }
            this.overlay = None;
            this.index_file(path.clone());
            this.cache.put(path.clone(), &text, 0);
            this.reveal(&path, cx);
            let name = path.rsplit('/').next().unwrap_or(&path);
            let unique = this.index.get(name).is_none_or(|paths| paths.len() == 1);
            let written = if unique { name } else { path.as_str() };
            let link = format!("[[{}]]", written.strip_suffix(".md").unwrap_or(written));
            let Some(editor) = this.tab(id).map(|tab| tab.editor.clone()) else {
                return;
            };
            let unchanged = editor.read(cx).text().get(range.clone()) == Some(text.as_str());
            if unchanged {
                let after = range.start + link.len();
                editor.update(cx, |editor, cx| {
                    editor.apply_edits(vec![(range, link)], cx);
                    editor.select_range(after..after, cx);
                });
            } else {
                this.status = Some(format!("{path} was made, but the selection changed, so no link was put in its place."));
            }
            this.refocus = true;
            cx.notify();
        })
        .detach();
    }

    pub(super) fn create_note(&mut self, path: String, cx: &mut Context<Self>) {
        self.create_note_with(path, String::new(), cx);
    }

    /// Makes a note with a text and opens it in the active tab.
    pub(super) fn create_note_with(&mut self, path: String, text: String, cx: &mut Context<Self>) {
        let (target, bytes) = (path.clone(), text.clone().into_bytes());
        let job = move |fs: &dyn Fs| {
            if fs.stat(&target)?.is_some() {
                return Err(Error::Io(format!("{target} already exists")));
            }
            fs.write(&target, &bytes, None).map(drop)
        };
        self.run(cx, job, move |this, result, cx| match result {
            Ok(()) => {
                this.overlay = None;
                this.index_file(path.clone());
                this.cache.put(path.clone(), &text, 0);
                this.reveal(&path, cx);
                if let Some(id) = this.active_tab().map(|tab| tab.id) {
                    this.load(id, path, true, cx);
                }
            }
            Err(error) => this.prompt_failed(error.to_string(), cx),
        })
        .detach();
    }

    fn create_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let target = path.clone();
        let job = move |fs: &dyn Fs| {
            if fs.stat(&target)?.is_some() {
                return Err(Error::Io(format!("{target} already exists")));
            }
            fs.create_dir(&target)
        };
        self.run(cx, job, move |this, result, cx| match result {
            Ok(()) => {
                this.overlay = None;
                this.reveal(&path, cx);
                this.expanded.insert(path.clone());
                this.load_dir(path, cx);
                this.refocus = true;
            }
            Err(error) => this.prompt_failed(error.to_string(), cx),
        })
        .detach();
    }

    /// Takes the tabs of notes at `path` or inside it out of autosave while they move.
    /// Refused while one of them is being saved, which would write to the old path.
    fn hold_notes(&mut self, path: &str, cx: &mut Context<Self>) -> Result<Vec<HeldNote>, String> {
        // Only notes are saved: a tab showing an image or a PDF has nothing to hold.
        let ids: Vec<usize> =
            self.tabs().filter(|tab| tab.note.as_ref().is_some_and(|note| inside(&note.path, path))).map(|tab| tab.id).collect();
        if ids.iter().any(|id| self.tab(*id).and_then(|tab| tab.note.as_ref()).is_some_and(|note| note.saving)) {
            return Err("A note is being saved. Try again in a moment.".into());
        }
        let mut held = Vec::new();
        for id in ids {
            let tab = self.tab_mut(id).expect("listed above");
            let version = tab.editor.read(cx).version();
            let text = tab.editor.read(cx).text().as_bytes().to_vec();
            tab.save_task = None;
            let note = tab.note.as_mut().expect("listed above");
            note.saving = true;
            let unsaved = (version != note.saved_version && !note.conflict).then_some(text);
            held.push(HeldNote { id, path: note.path.clone(), unsaved, version, modified: note.modified });
        }
        Ok(held)
    }

    fn release_notes(&mut self, held: &[HeldNote]) {
        for held in held {
            if let Some(note) = self.tab_mut(held.id).and_then(|tab| tab.note.as_mut()) {
                note.saving = false;
            }
        }
    }

    /// Renames or moves a file or folder, with the tabs of its notes following it.
    pub(super) fn move_path(&mut self, from: String, to: String, cx: &mut Context<Self>) {
        let held = match self.hold_notes(&from, cx) {
            Ok(held) => held,
            Err(error) => return self.prompt_failed(error, cx),
        };
        let (source, target) = (from.clone(), to.clone());
        let unsaved: Vec<(String, Vec<u8>, i64)> = held
            .iter()
            .filter_map(|held| Some((held.path.clone(), held.unsaved.clone()?, held.modified)))
            .collect();
        let job = move |fs: &dyn Fs| -> Result<Vec<(String, i64)>, Error> {
            if fs.stat(&target)?.is_some() {
                return Err(Error::Io(format!("{target} already exists")));
            }
            let mut written: Vec<(String, i64)> = Vec::new();
            for (path, bytes, modified) in unsaved {
                if !written.iter().any(|(done, _)| *done == path) {
                    let modified = fs.write(&path, &bytes, Some(modified))?;
                    written.push((path, modified));
                }
            }
            fs.rename(&source, &target)?;
            Ok(written)
        };
        self.run(cx, job, move |this, result, cx| {
            this.release_notes(&held);
            match result {
                Ok(written) => {
                    for (path, modified) in &written {
                        for tab in this.tabs_mut().filter(|tab| tab.path() == Some(path.as_str())) {
                            let held = held.iter().find(|held| held.id == tab.id && held.unsaved.is_some());
                            let note = tab.note.as_mut().expect("has a path");
                            note.modified = *modified;
                            if let Some(held) = held {
                                note.saved_version = held.version;
                            }
                        }
                    }
                    this.overlay = None;
                    let before = this.index.clone();
                    this.moved(&from, &to, cx);
                    this.relink(from.clone(), to.clone(), before, cx);
                    this.refocus = true;
                    for held in &held {
                        if this.tab(held.id).is_some_and(|tab| tab.unsaved(cx)) {
                            this.schedule_save(held.id, cx);
                        }
                    }
                }
                Err(error) => this.prompt_failed(format!("Could not move {from}: {error}"), cx),
            }
            cx.notify();
        })
        .detach();
    }

    /// Moves a dragged file or folder into a folder ("" for the vault's root).
    pub(super) fn drop_into(&mut self, entry: &DraggedEntry, dir: &str, cx: &mut Context<Self>) {
        if inside(dir, &entry.path) && !dir.is_empty() {
            self.status = Some(format!("{} cannot go inside itself.", entry.path));
            cx.notify();
            return;
        }
        if parent(&entry.path) == dir {
            return;
        }
        let name = entry.path.rsplit('/').next().unwrap_or(&entry.path);
        self.move_path(entry.path.clone(), join(dir, name), cx);
    }

    fn delete(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let held = match self.hold_notes(&path, cx) {
            Ok(held) => held,
            Err(error) => {
                self.overlay = None;
                self.status = Some(error);
                cx.notify();
                return;
            }
        };
        let source = path.clone();
        let job = move |fs: &dyn Fs| -> Result<String, Error> {
            fs.create_dir(TRASH)?;
            let target = trash_path(fs, &source)?;
            fs.rename(&source, &target)?;
            Ok(target)
        };
        self.overlay = None;
        self.run(cx, job, move |this, result, cx| {
            this.release_notes(&held);
            match result {
                Ok(_) => {
                    let files: Vec<usize> =
                        this.tabs().filter(|tab| tab.file.as_ref().is_some_and(|file| inside(&file.path, &path))).map(|tab| tab.id).collect();
                    for id in held.iter().map(|held| held.id).chain(files) {
                        this.forget_tab(id, cx);
                    }
                    this.forget(&path, cx);
                    this.refocus = true;
                }
                Err(error) => this.status = Some(format!("Could not delete {path}: {error}")),
            }
            cx.notify();
        })
        .detach();
        self.restore_focus(window, cx);
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Overlay::Confirm(confirm)) = &self.overlay
            && let FileAction::Delete { path, .. } = confirm.action.clone()
        {
            self.delete(path, window, cx);
        }
    }

    /// Updates what the workspace knows after `from` became `to`: the file index, the
    /// folders shown and open, and the open note's path.
    pub(super) fn moved(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let moved: Vec<String> = self.index.values().flatten().filter(|path| inside(path, from)).cloned().collect();
        self.unindex(from);
        for path in moved {
            self.index_file(format!("{to}{}", &path[from.len()..]));
        }
        let expanded: Vec<String> = self.expanded.iter().filter(|path| inside(path, from)).cloned().collect();
        for path in expanded {
            self.expanded.remove(&path);
            self.expanded.insert(format!("{to}{}", &path[from.len()..]));
        }
        self.listings.retain(|dir, _| !inside(dir, from));
        self.cache.moved(from, to);
        self.bookmarks_moved(from, to, cx);
        self.positions_moved(from, to);
        let follow = |path: &mut String| {
            if inside(path, from) {
                *path = format!("{to}{}", &path[from.len()..]);
            }
        };
        for tab in self.tabs_mut() {
            if let Some(note) = tab.note.as_mut() {
                follow(&mut note.path);
            }
            if let Some(file) = tab.file.as_mut() {
                follow(&mut file.path);
            }
            tab.back.iter_mut().chain(tab.forward.iter_mut()).chain(tab.opening.as_mut()).for_each(follow);
        }
        self.reveal(to, cx);
        let reload: Vec<String> = self.expanded.iter().filter(|path| inside(path, to)).cloned().collect();
        for dir in [parent(from).to_string(), parent(to).to_string()].into_iter().chain(reload) {
            self.load_dir(dir, cx);
        }
    }

    /// Forgets a file or folder that left the vault.
    fn forget(&mut self, path: &str, cx: &mut Context<Self>) {
        self.unindex(path);
        self.bookmarks_forget(path, cx);
        self.cache.remove_inside(path);
        self.cache_changed(cx);
        self.expanded.retain(|dir| !inside(dir, path));
        self.listings.retain(|dir, _| !inside(dir, path));
        self.load_dir(parent(path).to_string(), cx);
    }

    fn unindex(&mut self, path: &str) {
        for paths in self.index.values_mut() {
            paths.retain(|indexed| !inside(indexed, path));
        }
        self.index.retain(|_, paths| !paths.is_empty());
    }

    /// Opens the folders above a path in the sidebar.
    fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        self.reveal_dir(parent(path), cx);
    }

    /// Opens a folder and the folders above it in the sidebar.
    pub(super) fn reveal_dir(&mut self, dir: &str, cx: &mut Context<Self>) {
        let mut dir = dir;
        let mut dirs = Vec::new();
        while !dir.is_empty() {
            dirs.push(dir.to_string());
            dir = parent(dir);
        }
        dirs.push(String::new());
        for dir in dirs.into_iter().rev() {
            if self.expanded.insert(dir.clone()) || !self.listings.contains_key(&dir) {
                self.load_dir(dir, cx);
            }
        }
    }

    pub(super) fn render_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        Some(match self.overlay.as_ref()? {
            Overlay::Menu(menu) => self.render_menu(menu, cx).into_any_element(),
            Overlay::Picker(picker) => self.render_picker(picker, cx).into_any_element(),
            Overlay::Settings(dialog) => self.render_settings(dialog, cx),
            Overlay::Prompt(prompt) => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(13.)).text_color(color(theme::MUTED)).child(prompt.title.clone()))
                    .child(prompt.input.clone())
                    .children(prompt.error.clone().map(|error| div().text_size(px(12.)).text_color(color(theme::ERROR)).child(error)))
                    .child(
                        div().text_size(px(12.)).text_color(color(theme::MUTED)).child("Enter to confirm, Esc to cancel"),
                    );
                modal(body, cx).into_any_element()
            }
            Overlay::Ask(dialog) => self.render_ask(dialog, cx).into_any_element(),
            Overlay::Confirm(confirm) => {
                let buttons = div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("cancel", "Cancel", theme::BORDER).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.close_overlay(window, cx)),
                    ))
                    .child(button("delete", "Delete", theme::ERROR).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.confirm_delete(window, cx)),
                    ));
                let body = div()
                    .key_context("Dialog")
                    .track_focus(&confirm.focus_handle)
                    .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm_delete(window, cx)))
                    .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_overlay(window, cx)))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(div().text_size(px(14.)).child(confirm.message.clone()))
                    .child(buttons);
                modal(body, cx).into_any_element()
            }
        })
    }

    fn render_menu(&self, menu: &Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let items = menu.items.iter().enumerate().map(|(index, (label, choice))| {
            let choice = choice.clone();
            let danger = matches!(choice, MenuChoice::File(FileAction::Delete { .. }));
            div()
                .id(("menu-item", index))
                .px(px(12.))
                .py(px(4.))
                .text_size(px(13.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(color(if danger { theme::ERROR } else { theme::TEXT }))
                .hover(|style| style.bg(color(theme::BORDER)))
                .child(label.clone())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.overlay = None;
                    this.choose(choice.clone(), window, cx);
                }))
        });
        deferred(
            anchored().position(menu.position).snap_to_window().child(
                div()
                    .id("menu")
                    .occlude()
                    .min_w(px(170.))
                    .p(px(4.))
                    .bg(color(theme::SURFACE))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .rounded(px(6.))
                    .shadow_md()
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.overlay = None;
                        cx.notify();
                    }))
                    .children(items),
            ),
        )
        .with_priority(1)
    }

    /// The handler a sidebar row or its empty space takes a right click with.
    pub(super) fn menu_listener(
        &self,
        path: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.show_menu(event.position, path.clone(), cx);
        })
    }
}

/// Whether `path` is `dir` or inside it.
pub(super) fn inside(path: &str, dir: &str) -> bool {
    dir.is_empty() || path == dir || path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))
}

fn shown_dir(dir: &str) -> &str {
    if dir.is_empty() { "the vault" } else { dir }
}

pub(super) fn button(id: &'static str, label: &'static str, background: theme::Slot) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(14.))
        .py(px(5.))
        .rounded(px(4.))
        .text_size(px(13.))
        .cursor_pointer()
        .bg(color(background))
        .text_color(color(if background == theme::ERROR { theme::PANEL } else { theme::TEXT }))
        .child(label)
}

/// A dialog over a dimmed window; a click outside it does nothing.
pub(super) fn modal(body: impl IntoElement, _cx: &mut Context<Workspace>) -> impl IntoElement {
    deferred(
        div()
            .id("modal")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(120.))
            .pb(px(24.))
            .bg(color(theme::OVERLAY))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // A dialog taller than the window scrolls.
                div()
                    .id("modal-box")
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .w(px(440.))
                    .p(px(16.))
                    .bg(color(theme::BACKGROUND))
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .rounded(px(8.))
                    .shadow_lg()
                    .child(body),
            ),
    )
    .with_priority(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_get_checked_and_notes_get_md() {
        assert_eq!(file_name(" Plan ", true), Ok("Plan.md".into()));
        assert_eq!(file_name("Plan.md", true), Ok("Plan.md".into()));
        assert_eq!(file_name("image.png", false), Ok("image.png".into()));
        assert!(file_name("", true).is_err());
        assert!(file_name("a/b", true).is_err());
        assert!(file_name(".hidden", false).is_err());
    }

    #[test]
    fn inside_matches_whole_names() {
        assert!(inside("a/b.md", "a"));
        assert!(inside("a", "a"));
        assert!(!inside("ab/c.md", "a"));
        assert!(inside("x.md", ""));
    }
}
