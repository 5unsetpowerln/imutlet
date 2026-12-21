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
    App, ClickEvent, Context, Entity, Focusable, KeyBinding, SharedString, Subscription, Task, Window, actions, div,
    prelude::*, px,
};
use imutlet_remote::{Entry, Error, Fs, LocalFs, SshOptions, SshTarget, connect_ssh};

use crate::editor::{Editor, EditorEvent, primary};
use crate::theme::{self, color};

actions!(workspace, [Save, NewNote]);

/// How long typing must pause before the note is saved.
const AUTOSAVE_DELAY: Duration = Duration::from_millis(800);
const CONFLICT: &str = "The file changed elsewhere while edited here. Ctrl+S keeps this version; reopening the note takes the other one.";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(primary!("s"), Save, None), KeyBinding::new(primary!("n"), NewNote, None)]);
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
    label: String,
    fs: Option<Arc<dyn Fs>>,
    status: Option<String>,
    /// Folder listings by path, for the folders shown.
    listings: HashMap<String, Vec<Entry>>,
    expanded: HashSet<String>,
    note: Option<OpenNote>,
    editor: Entity<Editor>,
    save_task: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(location: Location, initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| Editor::new("", cx));
        window.focus(&editor.focus_handle(cx), cx);
        let subscription = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| this.on_editor_event(event, cx));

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
            label,
            fs: None,
            status: Some("Opening...".into()),
            listings: HashMap::new(),
            expanded: HashSet::new(),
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
                    this.status = Some(CONFLICT.into());
                }
                Err(error) => this.status = Some(format!("Could not save {path}: {error}")),
            }
            cx.notify();
        })
        .detach();
        cx.notify();
    }

    fn on_editor_event(&mut self, event: &EditorEvent, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Changed => {
                self.schedule_save(cx);
                cx.notify();
            }
            EditorEvent::OpenLink { target, wiki } => self.open_link(target, *wiki, cx),
            EditorEvent::PasteImage(_) => {}
        }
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
        let here = self.note.as_ref().map_or("", |note| parent(&note.path)).to_string();
        // A wiki link names a note anywhere in the vault: look in the folders loaded.
        let found = wiki
            .then(|| {
                self.listings.iter().find_map(|(dir, entries)| {
                    entries
                        .iter()
                        .find(|entry| !entry.is_dir && entry.name == name)
                        .map(|entry| join(dir, &entry.name))
                })
            })
            .flatten();
        let path = found.unwrap_or_else(|| join(&here, name.trim_start_matches("./")));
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
                this.status = Some(CONFLICT.into());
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

    fn new_note(&mut self, cx: &mut Context<Self>) {
        let dir = self.note.as_ref().map_or("", |note| parent(&note.path)).to_string();
        self.run(
            cx,
            move |fs| {
                for number in 0..1000 {
                    let name = if number == 0 { "Untitled.md".to_string() } else { format!("Untitled {number}.md") };
                    let path = join(&dir, &name);
                    if fs.stat(&path)?.is_none() {
                        fs.write(&path, b"", None)?;
                        return Ok(path);
                    }
                }
                Err(Error::Io("no free name for a new note".into()))
            },
            |this, result, cx| match result {
                Ok(path) => this.open(path, cx),
                Err(error) => {
                    this.status = Some(format!("Could not create a note: {error}"));
                    cx.notify();
                }
            },
        )
        .detach();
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
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.activate(&path, is_dir, window, cx)))
        });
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
                    .px(px(12.))
                    .py(px(8.))
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .child(self.label.clone()),
            )
            .child(div().id("files").flex_1().overflow_y_scroll().children(rows))
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unsaved = self
            .note
            .as_ref()
            .is_some_and(|note| note.saving || self.editor.read(cx).version() != note.saved_version);
        let title = self.note.as_ref().map_or(String::new(), |note| note.path.clone());
        div()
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
            .on_action(cx.listener(|this, _: &NewNote, _, cx| this.new_note(cx)))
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
                    .child(div().flex_1().overflow_hidden().child(self.editor.clone())),
            )
    }
}
