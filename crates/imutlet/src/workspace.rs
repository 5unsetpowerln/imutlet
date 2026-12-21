//! The window's content: a vault opened through `Fs` (a local folder, or a folder on
//! another machine over ssh), a sidebar of its files, and the note being edited.
//!
//! Every `Fs` call may wait on the network, so each runs on the background executor
//! and hands its result back to the workspace on the main thread.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, Image, ImageFormat, KeyBinding, MouseButton,
    SharedString, Subscription, Task, Window, actions, div, prelude::*, px,
};
use imutlet_remote::{Entry, Error, Fs, LocalFs, SshOptions, SshTarget, connect_ssh};

use crate::editor::{Editor, EditorEvent, ImageState, primary};
use crate::theme::{self, color};
use crate::ui::text_input::{Cancel, Confirm};

mod files;
mod links;

use files::{DragPreview, DraggedEntry, FileAction, Overlay};

actions!(workspace, [Save, NewNote, RenameNote]);

/// Where deleted files go: a trash folder inside the vault.
const TRASH: &str = ".trash";

/// How long typing must pause before the note is saved.
const AUTOSAVE_DELAY: Duration = Duration::from_millis(800);
/// The name of the primary modifier in messages.
const PRIMARY: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

fn conflict_message() -> String {
    format!("The file changed elsewhere while edited here. {PRIMARY}+S keeps this version; reopening the note takes the other one.")
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(primary!("s"), Save, None),
        KeyBinding::new(primary!("n"), NewNote, None),
        KeyBinding::new("f2", RenameNote, None),
        KeyBinding::new("enter", Confirm, Some("Dialog")),
        KeyBinding::new("escape", Cancel, Some("Dialog")),
    ]);
}

pub enum Location {
    Local(PathBuf),
    Ssh(SshTarget, SshOptions),
}

impl Location {
    pub fn label(&self) -> String {
        match self {
            Location::Local(path) => path.display().to_string(),
            Location::Ssh(target, _) => target.label(),
        }
    }

    fn connect(self) -> Result<Arc<dyn Fs>, Error> {
        Ok(match self {
            Location::Local(path) => Arc::new(LocalFs::new(path)?),
            Location::Ssh(target, options) => Arc::new(connect_ssh(&target, &options)?),
        })
    }
}

/// The parent folder of a vault path ("" for the root).
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// Resolves `.` and `..` in a vault path; `..` never leaves the vault.
fn normalize(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Decodes the %XX escapes a markdown link may use, as %20 for a space.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = bytes.get(index + 1..index + 3).and_then(|hex| std::str::from_utf8(hex).ok());
        match (bytes[index], hex.and_then(|hex| u8::from_str_radix(hex, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                index += 3;
            }
            (byte, _) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn image_format(path: &str) -> Option<ImageFormat> {
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        _ => return None,
    })
}

/// An image read from the vault, sized without decoding it.
fn image_state(path: &str, bytes: Vec<u8>) -> ImageState {
    let Some(format) = image_format(path) else {
        return ImageState::Failed(format!("{path} is not an image this app shows"));
    };
    let (width, height) = match imagesize::blob_size(&bytes) {
        Ok(size) => (size.width as f32, size.height as f32),
        // imagesize does not read SVG; draw it at a modest size.
        Err(_) if format == ImageFormat::Svg => (320., 240.),
        Err(error) => return ImageState::Failed(format!("{path}: {error}")),
    };
    if width < 1. || height < 1. {
        return ImageState::Failed(format!("{path} has no pixels"));
    }
    ImageState::Ready { image: Arc::new(Image::from_bytes(format, bytes)), width, height }
}

/// The local time now as YYYYMMDDHHMMSS, which names pasted images.
fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d%H%M%S").to_string()
}

/// The vault path a link or embed in a note of folder `here` points at. A wiki target
/// names a file anywhere in the vault (the one with the shortest path wins, as when
/// a link names a file alone); any other target is relative to the note's folder.
fn resolve_in(index: &HashMap<String, Vec<String>>, here: &str, target: &str, wiki: bool) -> String {
    if wiki {
        let name = target.rsplit('/').next().unwrap_or_default();
        let suffix = format!("/{target}");
        let found = index
            .get(name)
            .and_then(|paths| paths.iter().filter(|path| *path == target || path.ends_with(&suffix)).min_by_key(|path| path.len()));
        if let Some(path) = found {
            return path.clone();
        }
    }
    let target = percent_decode(target);
    match target.strip_prefix('/') {
        Some(from_root) => normalize(from_root),
        None => normalize(&join(here, &target)),
    }
}

/// Every file of the vault, by walking its folders (hidden ones left out).
fn walk(fs: &dyn Fs) -> Vec<String> {
    const LIMIT: usize = 200_000;
    let mut files = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs.list(&folder) else {
            continue;
        };
        for entry in entries.into_iter().filter(|entry| !entry.name.starts_with('.')) {
            let path = join(&folder, &entry.name);
            if entry.is_dir {
                folders.push(path);
            } else if files.len() < LIMIT {
                files.push(path);
            }
        }
    }
    files
}

struct OpenNote {
    path: String,
    /// The modification time of the version on disk this one is based on.
    modified: i64,
    /// The editor's version that is on disk.
    saved_version: u64,
    saving: bool,
    /// The file changed elsewhere while it had unsaved edits here.
    conflict: bool,
}

struct Row {
    path: String,
    name: String,
    depth: usize,
    is_dir: bool,
}

pub struct Workspace {
    /// Holds the keyboard while no note is open, so that the workspace's keys work.
    focus_handle: FocusHandle,
    /// The keyboard goes back to the note (or to the workspace, with no note) at the
    /// next render: a note was opened, or a dialog closed.
    refocus: bool,
    /// A menu or dialog over the window.
    overlay: Option<Overlay>,
    label: String,
    fs: Option<Arc<dyn Fs>>,
    status: Option<String>,
    /// Folder listings by path, for the folders shown.
    listings: HashMap<String, Vec<Entry>>,
    expanded: HashSet<String>,
    /// Every file of the vault by its name, for links and embeds that name a file
    /// wherever it is (`[[Note]]`, `![[image.png]]`).
    index: HashMap<String, Vec<String>>,
    note: Option<OpenNote>,
    editor: Entity<Editor>,
    save_task: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(location: Location, initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| Editor::new("", cx));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let subscription = cx.subscribe_in(&editor, window, |this, _, event: &EditorEvent, window, cx| {
            this.on_editor_event(event, window, cx)
        });

        let label = location.label();
        let (changes_tx, mut changes) = mpsc::unbounded::<Vec<String>>();
        let connect = cx.background_executor().spawn(async move {
            let fs = location.connect()?;
            let handler = Box::new(move |paths| {
                let _ = changes_tx.unbounded_send(paths);
            });
            let watching = fs.watch(handler).err();
            Ok::<_, Error>((fs, watching))
        });
        let connected = cx.spawn(async move |this, cx| {
            let result = connect.await;
            let connected = this.update(cx, |this, cx| this.connected(result, initial, cx)).unwrap_or(false);
            if !connected {
                return;
            }
            while let Some(paths) = changes.next().await {
                if this.update(cx, |this, cx| this.on_changed(paths, cx)).is_err() {
                    break;
                }
            }
        });

        Self {
            focus_handle,
            refocus: false,
            overlay: None,
            label,
            fs: None,
            status: Some("Opening...".into()),
            listings: HashMap::new(),
            expanded: HashSet::new(),
            index: HashMap::new(),
            note: None,
            editor,
            save_task: None,
            _tasks: vec![connected],
            _subscriptions: vec![subscription],
        }
    }

    fn connected(
        &mut self,
        result: Result<(Arc<dyn Fs>, Option<Error>), Error>,
        initial: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (fs, watching) = match result {
            Ok(connected) => connected,
            Err(error) => {
                self.status = Some(format!("Could not open {}: {error}", self.label));
                cx.notify();
                return false;
            }
        };
        self.label = fs.location();
        self.fs = Some(fs);
        self.status = watching.map(|error| format!("Changes made elsewhere will not show: {error}"));
        self.expanded.insert(String::new());
        self.load_dir(String::new(), cx);
        self.run(cx, walk, |this, files, cx| {
            for path in files {
                this.index_file(path);
            }
            cx.notify();
        })
        .detach();
        if let Some(path) = initial {
            self.open(path, cx);
        }
        cx.notify();
        true
    }

    /// Runs `job` with the file system on the background executor, then `then` with
    /// its result on the workspace.
    fn run<R: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&dyn Fs) -> R + Send + 'static,
        then: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let Some(fs) = self.fs.clone() else {
            return Task::ready(());
        };
        let job = cx.background_executor().spawn(async move { job(fs.as_ref()) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| then(this, result, cx)).ok();
        })
    }

    fn load_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        let path = dir.clone();
        self.run(cx, move |fs| fs.list(&path), move |this, result, cx| {
            match result {
                Ok(entries) => {
                    this.listings.insert(dir, entries);
                }
                Err(Error::NotFound(_)) => {
                    this.listings.remove(&dir);
                    this.expanded.remove(&dir);
                }
                Err(error) => this.status = Some(error.to_string()),
            }
            cx.notify();
        })
        .detach();
    }

    pub fn open(&mut self, path: String, cx: &mut Context<Self>) {
        self.save(false, cx);
        let read = path.clone();
        self.run(cx, move |fs| fs.read(&read), move |this, result, cx| {
            match result {
                Ok(file) => {
                    let text = String::from_utf8_lossy(&file.bytes).into_owned();
                    let version = this.editor.update(cx, |editor, cx| {
                        editor.reset(&text, false, cx);
                        editor.version()
                    });
                    this.refocus = true;
                    this.note = Some(OpenNote {
                        path,
                        modified: file.modified,
                        saved_version: version,
                        saving: false,
                        conflict: false,
                    });
                    this.status = None;
                }
                Err(error) => this.status = Some(format!("Could not open {path}: {error}")),
            }
            cx.notify();
        })
        .detach();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update(cx, |this, cx| this.save(false, cx)).ok();
        }));
    }

    /// Writes the note if it has unsaved edits. Unless `force`, the write is refused
    /// when the file changed on disk since it was read.
    fn save(&mut self, force: bool, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let version = editor.version();
        let Some(note) = self.note.as_mut() else {
            return;
        };
        if note.saving || (!force && (note.conflict || version == note.saved_version)) {
            return;
        }
        note.saving = true;
        let path = note.path.clone();
        let bytes = editor.text().as_bytes().to_vec();
        let expected = (!force).then_some(note.modified);
        let write = path.clone();
        self.run(cx, move |fs| fs.write(&write, &bytes, expected), move |this, result, cx| {
            let Some(note) = this.note.as_mut().filter(|note| note.path == path) else {
                return;
            };
            note.saving = false;
            match result {
                Ok(modified) => {
                    note.modified = modified;
                    note.saved_version = version;
                    note.conflict = false;
                    this.status = None;
                    if this.editor.read(cx).version() != version {
                        this.schedule_save(cx);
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

    fn index_file(&mut self, path: String) {
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        let paths = self.index.entry(name).or_default();
        if !paths.contains(&path) {
            paths.push(path);
        }
    }

    /// The vault path a link or embed in the open note points at.
    fn resolve(&self, target: &str, wiki: bool) -> String {
        resolve_in(&self.index, self.note.as_ref().map_or("", |note| parent(&note.path)), target, wiki)
    }

    fn on_editor_event(&mut self, event: &EditorEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Changed => {
                self.schedule_save(cx);
                cx.notify();
            }
            EditorEvent::OpenLink { target, wiki } => self.open_link(target, *wiki, cx),
            EditorEvent::NeedImage { source, wiki } => self.load_image(source.clone(), *wiki, cx),
            EditorEvent::PasteImage(image) => self.paste_image(image, window, cx),
        }
    }

    /// Stores a pasted image next to the open note and embeds it where the cursor is.
    fn paste_image(&mut self, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.note.as_ref() else {
            self.status = Some("Open a note to paste an image into.".into());
            cx.notify();
            return;
        };
        let dir = parent(&note.path).to_string();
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
        self.editor.update(cx, |editor, cx| {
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

    fn load_image(&mut self, source: String, wiki: bool, cx: &mut Context<Self>) {
        if source.contains("://") || source.starts_with("data:") {
            let state = ImageState::Failed("images from the web are not loaded".into());
            self.editor.update(cx, |editor, cx| editor.set_image(&source, state, cx));
            return;
        }
        let note = self.note.as_ref().map(|note| note.path.clone());
        let path = self.resolve(&source, wiki);
        self.run(cx, move |fs| fs.read(&path).map(|file| image_state(&path, file.bytes)), move |this, result, cx| {
            // The note changed meanwhile: the source may mean another file there.
            if this.note.as_ref().map(|note| &note.path) != note.as_ref() {
                return;
            }
            let state = result.unwrap_or_else(|error| ImageState::Failed(error.to_string()));
            this.editor.update(cx, |editor, cx| editor.set_image(&source, state, cx));
        })
        .detach();
    }

    fn open_link(&mut self, target: &str, wiki: bool, cx: &mut Context<Self>) {
        if target.contains("://") || target.starts_with("mailto:") {
            cx.open_url(target);
            return;
        }
        let target = target.split('#').next().unwrap_or_default();
        if target.is_empty() {
            return;
        }
        let name = if target.rsplit('/').next().is_some_and(|name| name.contains('.')) {
            target.to_string()
        } else {
            format!("{target}.md")
        };
        let path = self.resolve(&name, wiki);
        self.open(path, cx);
    }

    fn on_changed(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let dirs: HashSet<String> = paths
            .iter()
            .flat_map(|path| [parent(path).to_string(), path.clone()])
            .filter(|dir| self.listings.contains_key(dir))
            .collect();
        for dir in dirs {
            self.load_dir(dir, cx);
        }
        let Some(note) = self.note.as_ref().filter(|note| !note.saving && paths.contains(&note.path)) else {
            return;
        };
        let path = note.path.clone();
        let read = path.clone();
        self.run(cx, move |fs| fs.read(&read), move |this, result, cx| {
            let editor_version = this.editor.read(cx).version();
            let Some(note) = this.note.as_mut().filter(|note| note.path == path && !note.saving) else {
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
                note.saved_version = this.editor.update(cx, |editor, cx| {
                    editor.reset(&text, true, cx);
                    editor.version()
                });
            }
            cx.notify();
        })
        .detach();
    }

    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.note.as_ref().map_or("", |note| parent(&note.path)).to_string();
        self.start(FileAction::NewNote { dir }, window, cx);
    }

    /// Gives the keyboard back to the note, or to the workspace when none is open.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refocus = false;
        if self.note.is_some() {
            window.focus(&self.editor.focus_handle(cx), cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    /// Closes the open note, as when it was deleted.
    fn close_note(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        self.save_task = None;
        self.editor.update(cx, |editor, cx| editor.reset("", false, cx));
        self.refocus = true;
        cx.notify();
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.push_rows("", 0, &mut rows);
        rows
    }

    fn push_rows(&self, dir: &str, depth: usize, rows: &mut Vec<Row>) {
        let Some(entries) = self.listings.get(dir) else {
            return;
        };
        for entry in entries.iter().filter(|entry| !entry.name.starts_with('.')) {
            let path = join(dir, &entry.name);
            let expanded = entry.is_dir && self.expanded.contains(&path);
            rows.push(Row { path: path.clone(), name: entry.name.clone(), depth, is_dir: entry.is_dir });
            if expanded {
                self.push_rows(&path, depth + 1, rows);
            }
        }
    }

    fn activate(&mut self, path: &str, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        if is_dir {
            if !self.expanded.remove(path) {
                self.expanded.insert(path.to_string());
                if !self.listings.contains_key(path) {
                    self.load_dir(path.to_string(), cx);
                }
            }
            cx.notify();
        } else if path.ends_with(".md") {
            self.open(path.to_string(), cx);
            window.focus(&self.editor.focus_handle(cx), cx);
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.note.as_ref().map(|note| note.path.as_str());
        let rows = self.rows().into_iter().map(|row| {
            let selected = open == Some(row.path.as_str());
            let expanded = self.expanded.contains(&row.path);
            let icon = match (row.is_dir, expanded) {
                (true, true) => "\u{25be} ",
                (true, false) => "\u{25b8} ",
                (false, _) => "",
            };
            let muted = !row.is_dir && !row.name.ends_with(".md");
            let name = if row.is_dir { row.name.clone() } else { row.name.trim_end_matches(".md").to_string() };
            let path = row.path.clone();
            let drop_dir = row.path.clone();
            let is_dir = row.is_dir;
            div()
                .id(SharedString::from(row.path.clone()))
                .pl(px(12. + row.depth as f32 * 14.))
                .pr(px(8.))
                .py(px(3.))
                .text_size(px(13.))
                .cursor_pointer()
                .text_color(color(if muted { theme::MUTED } else { theme::TEXT }))
                .hover(|style| style.bg(color(theme::SURFACE)))
                .when(selected, |style| style.bg(color(theme::BORDER)))
                .child(format!("{icon}{name}"))
                .on_mouse_down(MouseButton::Right, self.menu_listener(Some((row.path.clone(), is_dir)), cx))
                .on_drag(DraggedEntry { path: row.path.clone(), name: name.clone() }, |entry, _, _, cx| {
                    cx.new(|_| DragPreview::new(entry.name.clone()))
                })
                .drag_over::<DraggedEntry>(|style, _, _, _| style.bg(color(theme::BORDER)))
                .on_drop(cx.listener(move |this, entry: &DraggedEntry, _, cx| {
                    // Onto a file: into the folder it is in.
                    let dir = if is_dir { drop_dir.clone() } else { parent(&drop_dir).to_string() };
                    cx.stop_propagation();
                    this.drop_into(entry, &dir, cx)
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.activate(&path, is_dir, window, cx)))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .w(px(240.))
            .h_full()
            .flex()
            .flex_col()
            .bg(color(theme::PANEL))
            .border_r_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .px(px(12.))
                    .py(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.))
                            .text_color(color(theme::TEXT))
                            .child(vault_name(&self.label)),
                    )
                    .child(header_button("new-note", "+ Note").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.start(FileAction::NewNote { dir: String::new() }, window, cx)
                    })))
                    .child(header_button("new-folder", "+ Folder").on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| this.start(FileAction::NewFolder { dir: String::new() }, window, cx),
                    ))),
            )
            .child(
                div()
                    .id("files")
                    .flex_1()
                    .overflow_y_scroll()
                    .pb(px(40.))
                    .on_mouse_down(MouseButton::Right, self.menu_listener(None, cx))
                    .on_drop(cx.listener(|this, entry: &DraggedEntry, _, cx| this.drop_into(entry, "", cx)))
                    .children(rows),
            )
    }
}

/// The vault's name for the sidebar: the last part of its location, after the host
/// for a remote one.
fn vault_name(label: &str) -> String {
    let path = label.trim_end_matches('/');
    let name = path.rsplit(['/', ':']).find(|part| !part.is_empty()).unwrap_or(path);
    match label.split_once(':') {
        Some((host, _)) if !host.contains('/') && host != name => format!("{host}: {name}"),
        _ => name.to_string(),
    }
}

fn header_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(6.))
        .py(px(2.))
        .rounded(px(4.))
        .text_size(px(12.))
        .text_color(color(theme::MUTED))
        .cursor_pointer()
        .hover(|style| style.bg(color(theme::BORDER)).text_color(color(theme::TEXT)))
        .child(label)
}

impl Workspace {
    /// The note being edited, or, while there is none, what to do; an editor with no
    /// note behind it would take typing that is saved nowhere.
    fn render_body(&self) -> AnyElement {
        if self.note.is_some() {
            return self.editor.clone().into_any_element();
        }
        let prompt = if self.fs.is_none() {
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
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.refocus && self.overlay.is_none() {
            self.refocus = false;
            let focus = if self.note.is_some() { self.editor.focus_handle(cx) } else { self.focus_handle.clone() };
            cx.defer_in(window, move |_, window, cx| window.focus(&focus, cx));
        }
        let unsaved = self
            .note
            .as_ref()
            .is_some_and(|note| note.saving || self.editor.read(cx).version() != note.saved_version);
        let title = self.note.as_ref().map_or(String::new(), |note| note.path.clone());
        div()
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(color(theme::BACKGROUND))
            .text_color(color(theme::TEXT))
            .font_family(theme::text_font().family)
            .on_action(cx.listener(|this, _: &Save, _, cx| {
                let force = this.note.as_ref().is_some_and(|note| note.conflict);
                this.save(force, cx);
            }))
            .on_action(cx.listener(|this, _: &NewNote, window, cx| this.new_note(window, cx)))
            .on_action(cx.listener(|this, _: &RenameNote, window, cx| {
                if let Some(note) = &this.note {
                    let path = note.path.clone();
                    this.start(FileAction::Rename { path, is_dir: false }, window, cx);
                }
            }))
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .px(px(16.))
                            .py(px(6.))
                            .text_size(px(12.))
                            .border_b_1()
                            .border_color(color(theme::BORDER))
                            .child(
                                div()
                                    .text_color(color(theme::MUTED))
                                    .child(format!("{title}{}", if unsaved { "  \u{25cf}" } else { "" })),
                            )
                            .children(self.status.clone().map(|status| div().text_color(color(theme::ERROR)).child(status))),
                    )
                    .child(div().flex_1().overflow_hidden().child(self.render_body())),
            )
            .children(self.render_overlay(cx))
    }
}
