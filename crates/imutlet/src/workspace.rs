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
    App, ClickEvent, Context, Entity, FocusHandle, Focusable, Image, ImageFormat, KeyBinding, MouseButton, MouseDownEvent,
    SharedString, Subscription, Task, Window, actions, div, prelude::*, px,
};
use imutlet_remote::{Entry, Error, Fs, LocalFs, SshOptions, SshTarget, connect_ssh};

use crate::editor::{ImageState, primary};
use crate::theme::{self, color};
use crate::ui::text_input::{Cancel, Confirm};
use crate::ui::{TextInput, TextInputEvent};

pub use hotkeys::apply_hotkeys;
mod ask;
mod bookmarks;
mod cache;
mod daily;
mod files;
mod find;
mod graph;
mod hotkeys;
mod links;
mod panels;
mod picker;
mod preview;
mod reconnect;
mod remote;
mod resize;
mod search;
mod session;
mod settings_view;
mod split;
mod suggest;
mod tabs;

use cache::NoteCache;
use files::{DragPreview, DraggedEntry, FileAction, Overlay};
use panels::{Backlinks, Panel};
use search::NoteMatch;
use tabs::{OpenIn, Pane};

actions!(
    workspace,
    [
        Save,
        NewNote,
        RenameNote,
        DeleteNote,
        NewTab,
        CloseTab,
        NextTab,
        PreviousTab,
        GoBack,
        GoForward,
        SplitRight,
        SplitDown,
        QuickSwitcher,
        CommandPalette,
        SearchVault,
        FindInNote,
        ReplaceInNote,
        ToggleRightSidebar,
        ShowBacklinks,
        ShowOutgoingLinks,
        ShowOutline,
        ShowTags,
        OpenDailyNote,
        OpenPreviousDailyNote,
        OpenNextDailyNote,
        InsertTemplate,
        BookmarkNote,
        ShowBookmarks,
        ToggleReadingView,
        OpenSettings,
        OpenVault,
        OpenRemote,
        Reconnect,
        OpenGraph,
        ShowLocalGraph,
        MoveNote,
        RevealActiveFile,
        ExtractSelection
    ]
);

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
        KeyBinding::new(primary!("t"), NewTab, None),
        KeyBinding::new(primary!("o"), QuickSwitcher, None),
        KeyBinding::new(primary!("p"), CommandPalette, None),
        KeyBinding::new(primary!("shift-f"), SearchVault, None),
        KeyBinding::new(primary!("f"), FindInNote, None),
        KeyBinding::new(primary!("e"), ToggleReadingView, None),
        KeyBinding::new(primary!(","), OpenSettings, None),
        KeyBinding::new(primary!("shift-o"), OpenVault, None),
        KeyBinding::new(primary!("g"), OpenGraph, None),
        KeyBinding::new(primary!("h"), ReplaceInNote, None),
        KeyBinding::new(primary!("w"), CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new(primary!("alt-left"), GoBack, None),
        KeyBinding::new(primary!("alt-right"), GoForward, None),
        KeyBinding::new(primary!("\\"), SplitRight, None),
        KeyBinding::new("enter", Confirm, Some("Dialog")),
        KeyBinding::new("escape", Cancel, Some("Dialog")),
    ]);
}

#[derive(Clone)]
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

    /// The location as it can be typed to open it again.
    pub fn recent(&self) -> crate::settings::RecentVault {
        match self {
            Location::Local(path) => crate::settings::RecentVault {
                target: std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()).display().to_string(),
                ssh_args: Vec::new(),
            },
            Location::Ssh(target, options) => {
                let user = target.user.as_ref().map(|user| format!("{user}@")).unwrap_or_default();
                let port = target.port.map(|port| format!(":{port}")).unwrap_or_default();
                let path = if target.path.starts_with('/') { target.path.clone() } else { format!("/{}", target.path) };
                crate::settings::RecentVault {
                    target: format!("ssh://{user}{}{port}{path}", target.host),
                    ssh_args: options.extra_args.clone(),
                }
            }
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

/// Whether a file is one the app shows in a tab of its own, rather than as text.
pub(crate) fn viewable(path: &str) -> bool {
    image_format(path).is_some() || is_pdf(path)
}

pub(crate) fn is_pdf(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("pdf"))
}

/// A page of a PDF, counted from 1, drawn to embed in a note.
fn pdf_state(path: &str, bytes: Vec<u8>, page: usize) -> ImageState {
    match crate::render::Pdf::open(bytes).and_then(|pdf| pdf.page(page.saturating_sub(1))) {
        Ok(picture) => ImageState::Ready { image: picture.image, width: picture.width, height: picture.height },
        Err(error) => ImageState::Failed(format!("{path}: {error}")),
    }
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
    if format == ImageFormat::Svg {
        return match crate::render::svg(&bytes) {
            Ok(picture) => ImageState::Ready { image: picture.image, width: picture.width, height: picture.height },
            Err(error) => ImageState::Failed(format!("{path}: {error}")),
        };
    }
    let (width, height) = match imagesize::blob_size(&bytes) {
        Ok(size) => (size.width as f32, size.height as f32),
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

impl Workspace {
    /// Where a link in a note of folder `here` points, as `resolve_in` finds it, or
    /// for a wiki target that names no file, the note that goes by it as an alias.
    pub(super) fn resolve(&self, here: &str, target: &str, wiki: bool) -> String {
        let path = resolve_in(&self.index, here, target, wiki);
        if wiki && !self.is_file(&path) {
            let alias = target.strip_suffix(".md").unwrap_or(target);
            if let Some(found) = self.cache.by_alias(alias) {
                return found.to_string();
            }
        }
        path
    }

    pub(super) fn is_file(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or_default();
        self.index.get(name).is_some_and(|paths| paths.iter().any(|known| known == path))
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

/// What the left sidebar shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarMode {
    Files,
    Search,
    Bookmarks,
}

struct Row {
    path: String,
    name: String,
    depth: usize,
    is_dir: bool,
    /// For this row and each folder above it below the vault's top, whether more
    /// entries of the same folder come after it: where the lines of the folders go on.
    more: Vec<bool>,
    /// An open folder with entries shown under it.
    open: bool,
}

/// The height of a row of the file tree whose name takes one line; a longer name
/// wraps and makes its row taller.
const TREE_ROW: f32 = 26.;
/// The height of a line of a name in the file tree, and the space above the first.
const TREE_LINE: f32 = 18.;
/// Where the rows of the top of the vault start.
const TREE_LEFT: f32 = 12.;
/// How much further right each level of folders starts.
const TREE_STEP: f32 = 22.;
const TREE_ICON: f32 = 14.;
/// The radius where a folder's line bends into one of its entries.
const TREE_BEND: f32 = 7.;

impl Row {
    /// Where the line of the folder at `depth` runs down, under its icon.
    fn line_x(depth: usize) -> f32 {
        TREE_LEFT + depth as f32 * TREE_STEP + (TREE_ICON / 2. - 0.5).floor()
    }

    /// The faint lines that join open folders to their entries, as the replies of
    /// a comment are joined to it: the line of each folder above that goes on past
    /// this row, the bend from the line of this row's folder into its first line,
    /// and under an open folder's icon the start of its own line. The straight lines
    /// run the whole height of the row, however many lines its name wraps to.
    fn guides(&self) -> Vec<gpui::AnyElement> {
        let line = theme::faded(theme::MUTED, 0x70);
        let middle = TREE_ROW / 2.;
        let down = |x: f32, top: f32| div().absolute().left(px(x)).top(px(top)).bottom(px(0.)).w(px(1.)).bg(line).into_any_element();
        let mut guides = Vec::new();
        let Some((own, above)) = self.more.split_last() else {
            return guides;
        };
        for (depth, more) in above.iter().enumerate() {
            if *more {
                guides.push(down(Row::line_x(depth), 0.));
            }
        }
        let x = Row::line_x(self.depth - 1);
        let end = TREE_LEFT + self.depth as f32 * TREE_STEP - 2.;
        guides.push(
            div()
                .absolute()
                .left(px(x))
                .top(px(0.))
                .w(px(end - x))
                .h(px(middle + 0.5))
                .border_l_1()
                .border_b_1()
                .border_color(line)
                .rounded_bl(px(TREE_BEND))
                .into_any_element(),
        );
        if *own {
            guides.push(down(x, middle - TREE_BEND));
        }
        if self.open {
            guides.push(down(Row::line_x(self.depth), middle + TREE_ICON / 2. + 2.));
        }
        guides
    }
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
    /// Where the vault is, to connect to it again.
    location: Location,
    /// Counts the connections made, so that the news of one that is gone is not
    /// taken for the current one.
    connection: u64,
    /// Opens the vault and then passes its changes and its loss on.
    connection_task: Option<Task<()>>,
    /// The connection to the vault was lost.
    lost: Option<reconnect::Lost>,
    fs: Option<Arc<dyn Fs>>,
    status: Option<String>,
    /// Folder listings by path, for the folders shown.
    listings: HashMap<String, Vec<Entry>>,
    expanded: HashSet<String>,
    /// Every file of the vault by its name, for links and embeds that name a file
    /// wherever it is (`[[Note]]`, `![[image.png]]`).
    index: HashMap<String, Vec<String>>,
    /// The note area's panes, each with tabs.
    panes: Vec<Pane>,
    /// How the panes are arranged, side by side and one above another.
    pane_tree: split::Node,
    /// Where ssh's questions come from while this window's vault is remote.
    _askpass: Option<crate::askpass::Session>,
    /// Questions from ssh waiting for the one shown to be answered.
    questions: std::collections::VecDeque<crate::askpass::Question>,
    /// The pane that takes what is opened.
    pane: usize,
    /// The layout kept in the vault, read and waiting for the next render to open it.
    restore: Option<session::SavedLayout>,
    /// The last layout seen, to write it only when it changes.
    layout_signature: Option<u64>,
    /// Where each note was when a tab last left it, kept with the layout.
    positions: std::collections::BTreeMap<String, session::SavedPosition>,
    /// Writes the layout once it has stayed the same for a moment.
    layout_task: Option<Task<()>>,
    /// The linked note shown while the mouse rests on a link.
    preview: Option<preview::Preview>,
    /// Counts hovers, so that a preview waiting to close stays when the mouse comes back.
    preview_generation: u64,
    next_tab: usize,
    /// Notes opened lately, the latest first, for the quick switcher.
    recent: Vec<String>,
    /// Every note's text, for search and the panes that list notes.
    cache: NoteCache,
    sidebar_mode: SidebarMode,
    search_input: Entity<TextInput>,
    search_results: Vec<NoteMatch>,
    search_task: Option<Task<()>>,
    /// Whether the right sidebar shows, and which of its panels.
    right_sidebar: bool,
    /// The widths of the left and right sidebars, which their edges change.
    sidebar_width: f32,
    panel_width: f32,
    panel: Panel,
    backlinks: Option<std::rc::Rc<Backlinks>>,
    vault_settings: daily::VaultSettings,
    app_settings: crate::settings::AppSettings,
    /// This vault, as the recent vaults list it.
    vault: crate::settings::RecentVault,
    /// The whole vault's graph, when open, and the open note's.
    graph: Option<graph::GraphView>,
    local_graph: Option<graph::GraphView>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(mut location: Location, initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // What ssh asks while it connects is asked in this window.
        let mut askpass = None;
        if let Location::Ssh(_, options) = &mut location
            && let Some((session, mut questions)) = crate::askpass::session()
        {
            options.askpass = session.askpass();
            askpass = Some(session);
            cx.spawn_in(window, async move |this, cx| {
                while let Some(question) = questions.next().await {
                    if this.update_in(cx, |this, window, cx| this.ask(question, window, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let vault = location.recent();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let search_input = cx.new(|cx| TextInput::new("Search the vault...", cx));
        let search_subscription = cx.subscribe_in(&search_input, window, |this, _, event: &TextInputEvent, window, cx| {
            match event {
                TextInputEvent::Changed => this.run_search(cx),
                TextInputEvent::Confirm { secondary, .. } => {
                    if let Some(found) = this.search_results.first() {
                        let open_in = if *secondary { OpenIn::NewTab } else { OpenIn::Current };
                        let target = found.lines.first().and_then(|line| {
                            line.ranges.first().map(|range| line.offset + range.start..line.offset + range.end)
                        });
                        this.open_at(found.path.clone(), target, open_in, window, cx);
                    }
                }
                TextInputEvent::Cancel => this.restore_focus(window, cx),
                TextInputEvent::Up | TextInputEvent::Down => {}
            }
        });

        let label = location.label();

        let mut workspace = Self {
            focus_handle,
            refocus: false,
            overlay: None,
            label,
            location,
            connection: 0,
            connection_task: None,
            lost: None,
            fs: None,
            status: Some("Opening...".into()),
            listings: HashMap::new(),
            expanded: HashSet::new(),
            index: HashMap::new(),
            panes: Vec::new(),
            pane_tree: split::Node::Pane(0),
            _askpass: askpass,
            questions: Default::default(),
            pane: 0,
            restore: None,
            layout_signature: None,
            positions: Default::default(),
            layout_task: None,
            preview: None,
            preview_generation: 0,
            next_tab: 0,
            recent: Vec::new(),
            cache: NoteCache::default(),
            sidebar_mode: SidebarMode::Files,
            search_input,
            search_results: Vec::new(),
            search_task: None,
            right_sidebar: true,
            sidebar_width: resize::SIDEBAR_WIDTH,
            panel_width: resize::PANEL_WIDTH,
            panel: Panel::Backlinks,
            backlinks: None,
            vault_settings: daily::VaultSettings::default(),
            app_settings: crate::settings::AppSettings::load(),
            vault,
            graph: None,
            local_graph: None,
            _tasks: Vec::new(),
            _subscriptions: vec![search_subscription],
        };
        let tab = workspace.make_tab(window, cx);
        workspace.panes.push(Pane { tabs: vec![tab], active: 0 });
        workspace.connect(initial, window, cx);
        workspace
    }

    /// Connects to the vault in the background, then passes on its changes until
    /// the connection is lost.
    fn connect(&mut self, initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        enum News {
            Changed(Vec<String>),
            Lost(String),
        }
        self.connection += 1;
        let connection = self.connection;
        let location = self.location.clone();
        let (changes_tx, changes) = mpsc::unbounded::<Vec<String>>();
        let (lost_tx, lost) = mpsc::unbounded::<String>();
        let connect = cx.background_executor().spawn(async move {
            let fs = location.connect()?;
            let handler = Box::new(move |paths| {
                let _ = changes_tx.unbounded_send(paths);
            });
            let watching = fs.watch(handler).err();
            fs.on_disconnect(Box::new(move |reason| {
                let _ = lost_tx.unbounded_send(reason);
            }));
            Ok::<_, Error>((fs, watching))
        });
        self.connection_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = connect.await;
            let connected = this.update(cx, |this, cx| this.connected(result, initial, cx)).unwrap_or(false);
            if !connected {
                return;
            }
            let mut news = futures::stream::select(changes.map(News::Changed), lost.map(News::Lost));
            while let Some(news) = news.next().await {
                let done = match news {
                    News::Changed(paths) => this.update(cx, |this, cx| this.on_changed(paths, cx)).is_err(),
                    News::Lost(reason) => {
                        this.update_in(cx, |this, window, cx| this.lose(connection, reason, window, cx)).ok();
                        true
                    }
                };
                if done {
                    break;
                }
            }
        }));
    }

    fn connected(
        &mut self,
        result: Result<(Arc<dyn Fs>, Option<Error>), Error>,
        initial: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (fs, watching) = match result {
            Ok(connected) => connected,
            Err(error) if self.lost.is_some() => {
                self.failed_to_reconnect(error.to_string(), cx);
                return false;
            }
            Err(error) => {
                self.status = Some(format!("Could not open {}: {error}", self.label));
                cx.notify();
                return false;
            }
        };
        if self.lost.is_some() {
            self.reconnected(fs, watching, cx);
            return true;
        }
        self.label = fs.location();
        self.fs = Some(fs);
        // Another window may have changed the settings since this one read them.
        self.app_settings = crate::settings::AppSettings::load();
        self.app_settings.remember_vault(self.vault.clone());
        if let Err(error) = self.app_settings.save() {
            self.status = Some(format!("Settings were not saved: {error}"));
        }
        self.status = watching.map(|error| format!("Changes made elsewhere will not show: {error}"));
        self.expanded.insert(String::new());
        self.load_vault_settings(cx);
        self.load_dir(String::new(), cx);
        // A note asked for on the command line replaces the kept tabs and panes.
        let tabs = initial.is_none();
        self.run(cx, walk, move |this, files, cx| {
            for path in files {
                this.index_file(path);
            }
            this.fill_cache(cx);
            this.load_layout(tabs, cx);
            cx.notify();
        })
        .detach();
        if let Some(path) = initial
            && let Some(id) = self.active_tab().map(|tab| tab.id)
        {
            self.load(id, path, false, cx);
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

    fn index_file(&mut self, path: String) {
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        let paths = self.index.entry(name).or_default();
        if !paths.contains(&path) {
            paths.push(path);
        }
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
        self.reload_changed(&paths, cx);
        self.refresh_cache(&paths, cx);
        if paths.iter().any(|path| path == daily::SETTINGS_PATH) {
            self.load_vault_settings(cx);
        }
    }

    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.active_note().map_or("", |note| parent(&note.path)).to_string();
        self.start(FileAction::NewNote { dir }, window, cx);
    }

    /// Gives the keyboard back to the note, or to the workspace when none is open.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refocus = false;
        match self.active_tab().filter(|tab| tab.note.is_some()) {
            Some(tab) => window.focus(&tab.editor.focus_handle(cx), cx),
            None => window.focus(&self.focus_handle, cx),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.push_rows("", 0, &[], &mut rows);
        rows
    }

    /// The entries of a folder shown in the tree, without hidden ones.
    fn shown_entries(&self, dir: &str) -> Vec<&Entry> {
        self.listings.get(dir).map(|entries| entries.iter().filter(|entry| !entry.name.starts_with('.')).collect()).unwrap_or_default()
    }

    fn push_rows(&self, dir: &str, depth: usize, more: &[bool], rows: &mut Vec<Row>) {
        let entries = self.shown_entries(dir);
        for (index, entry) in entries.iter().enumerate() {
            let path = join(dir, &entry.name);
            let expanded = entry.is_dir && self.expanded.contains(&path);
            let mut more = more.to_vec();
            if depth > 0 {
                more.push(index + 1 < entries.len());
            }
            let open = expanded && !self.shown_entries(&path).is_empty();
            rows.push(Row { path: path.clone(), name: entry.name.clone(), depth, is_dir: entry.is_dir, more: more.clone(), open });
            if expanded {
                self.push_rows(&path, depth + 1, &more, rows);
            }
        }
    }

    fn activate(&mut self, path: &str, is_dir: bool, open_in: OpenIn, window: &mut Window, cx: &mut Context<Self>) {
        if is_dir {
            if !self.expanded.remove(path) {
                self.expanded.insert(path.to_string());
                if !self.listings.contains_key(path) {
                    self.load_dir(path.to_string(), cx);
                }
            }
            cx.notify();
        } else if path.ends_with(".md") || viewable(path) {
            self.open(path.to_string(), open_in, window, cx);
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.active_note().map(|note| note.path.as_str());
        let rows = self.rows().into_iter().map(|row| {
            let selected = open == Some(row.path.as_str());
            let expanded = self.expanded.contains(&row.path);
            let icon = row.is_dir.then(|| {
                let shape = if expanded { crate::ui::icons::FOLDER_OPEN } else { crate::ui::icons::FOLDER };
                gpui::svg()
                    .data(shape)
                    .flex_none()
                    .size(px(TREE_ICON))
                    .mt(px((TREE_LINE - TREE_ICON) / 2.))
                    .mr(px(6.))
                    .text_color(color(theme::MUTED))
            });
            let muted = !row.is_dir && !row.name.ends_with(".md");
            let name = if row.is_dir { row.name.clone() } else { row.name.trim_end_matches(".md").to_string() };
            let path = row.path.clone();
            let drop_dir = row.path.clone();
            let is_dir = row.is_dir;
            div()
                .id(SharedString::from(row.path.clone()))
                .relative()
                .flex()
                .flex_row()
                .items_start()
                .min_h(px(TREE_ROW))
                .pt(px((TREE_ROW - TREE_LINE) / 2.))
                .pb(px((TREE_ROW - TREE_LINE) / 2.))
                .pl(px(TREE_LEFT + row.depth as f32 * TREE_STEP))
                .pr(px(8.))
                .text_size(px(13.))
                .line_height(px(TREE_LINE))
                .cursor_pointer()
                .text_color(color(if muted { theme::MUTED } else { theme::TEXT }))
                .hover(|style| style.bg(color(theme::SURFACE)))
                .when(selected, |style| style.bg(color(theme::BORDER)))
                .children(row.guides())
                .children(icon)
                .child(div().flex_1().min_w(px(0.)).child(name.clone()))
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
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    let open_in = if event.modifiers().secondary(cx) { OpenIn::NewTab } else { OpenIn::OwnTab };
                    this.activate(&path, is_dir, open_in, window, cx)
                }))
                .on_mouse_down(MouseButton::Middle, {
                    let path = row.path.clone();
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        this.activate(&path, is_dir, OpenIn::NewTab, window, cx)
                    })
                })
        });
        let rows: Vec<_> = rows.collect();
        let mode_button = |id: &'static str, label: &'static str, mode: SidebarMode, cx: &mut Context<Self>| {
            let active = self.sidebar_mode == mode;
            div()
                .id(id)
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .text_color(color(if active { theme::TEXT } else { theme::MUTED }))
                .when(active, |style| style.bg(color(theme::BORDER)))
                .hover(|style| style.text_color(color(theme::TEXT)))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if mode == SidebarMode::Search {
                        this.focus_search(window, cx);
                    } else {
                        this.sidebar_mode = mode;
                        cx.notify();
                    }
                }))
        };
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .pt(px(8.))
            .pb(px(4.))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.))
                    .text_color(color(theme::TEXT))
                    .child(vault_name(&self.label)),
            );
        let modes = div()
            .flex()
            .flex_row()
            .gap(px(2.))
            .px(px(8.))
            .pb(px(6.))
            .child(mode_button("mode-files", "Files", SidebarMode::Files, cx))
            .child(mode_button("mode-search", "Search", SidebarMode::Search, cx))
            .child(mode_button("mode-bookmarks", "Bookmarks", SidebarMode::Bookmarks, cx));
        let body = match self.sidebar_mode {
            SidebarMode::Search => self.render_search(cx).into_any_element(),
            SidebarMode::Bookmarks => self.render_bookmarks(cx).into_any_element(),
            SidebarMode::Files => div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(4.))
                        .px(px(8.))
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
                .into_any_element(),
        };
        div()
            .relative()
            .flex_none()
            .w(px(self.sidebar_width))
            .h_full()
            .flex()
            .flex_col()
            .bg(color(theme::PANEL))
            .border_r_1()
            .border_color(color(theme::BORDER))
            .child(header)
            .child(modes)
            .child(body)
            .child(resize::edge_handle(resize::Edge::Left))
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

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.restore_layout(window, cx);
        self.watch_layout(cx);
        self.update_unresolved(cx);
        if let Some(graph) = self.graph.as_mut().filter(|graph| graph.needs_focus) {
            graph.needs_focus = false;
            if let Some(focus) = graph.focus_handle.clone() {
                cx.defer_in(window, move |_, window, cx| window.focus(&focus, cx));
            }
        }
        if self.refocus && self.overlay.is_none() {
            self.refocus = false;
            let focus = match self.active_tab().filter(|tab| tab.note.is_some()) {
                Some(tab) => tab.editor.focus_handle(cx),
                None => self.focus_handle.clone(),
            };
            cx.defer_in(window, move |_, window, cx| window.focus(&focus, cx));
        }
        div()
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(color(theme::BACKGROUND))
            .text_color(color(theme::TEXT))
            .font_family(theme::text_font().family)
            .on_drag_move(cx.listener(Self::drag_edge))
            .on_action(cx.listener(|this, _: &Save, _, cx| {
                if let Some(tab) = this.active_tab() {
                    let (id, force) = (tab.id, tab.note.as_ref().is_some_and(|note| note.conflict));
                    this.save(id, force, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewNote, window, cx| this.new_note(window, cx)))
            .on_action(cx.listener(|this, _: &RenameNote, window, cx| {
                if let Some(note) = this.active_note() {
                    let path = note.path.clone();
                    this.start(FileAction::Rename { path, is_dir: false }, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.add_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(id) = this.active_tab().map(|tab| tab.id) {
                    this.close_tab(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle_tab(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.cycle_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go_back(false, cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go_back(true, cx)))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| this.split_pane(false, window, cx)))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| this.split_pane(true, window, cx)))
            .on_action(cx.listener(|this, _: &QuickSwitcher, window, cx| this.open_switcher(window, cx)))
            .on_action(cx.listener(|this, _: &CommandPalette, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteNote, window, cx| this.delete_active_note(window, cx)))
            .on_action(cx.listener(|this, _: &SearchVault, window, cx| this.focus_search(window, cx)))
            .on_action(cx.listener(|this, _: &FindInNote, window, cx| this.open_find(false, window, cx)))
            .on_action(cx.listener(|this, _: &ReplaceInNote, window, cx| this.open_find(true, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleRightSidebar, _, cx| {
                this.right_sidebar = !this.right_sidebar;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowBacklinks, _, cx| this.show_panel(Panel::Backlinks, cx)))
            .on_action(cx.listener(|this, _: &ShowOutgoingLinks, _, cx| this.show_panel(Panel::Links, cx)))
            .on_action(cx.listener(|this, _: &ShowOutline, _, cx| this.show_panel(Panel::Outline, cx)))
            .on_action(cx.listener(|this, _: &ShowTags, _, cx| this.show_panel(Panel::Tags, cx)))
            .on_action(cx.listener(|this, _: &OpenDailyNote, _, cx| this.open_daily(0, cx)))
            .on_action(cx.listener(|this, _: &OpenPreviousDailyNote, _, cx| this.step_daily(false, cx)))
            .on_action(cx.listener(|this, _: &OpenNextDailyNote, _, cx| this.step_daily(true, cx)))
            .on_action(cx.listener(|this, _: &InsertTemplate, window, cx| this.open_templates(window, cx)))
            .on_action(cx.listener(|this, _: &BookmarkNote, _, cx| this.bookmark_active_note(cx)))
            .on_action(cx.listener(|this, _: &ToggleReadingView, _, cx| this.toggle_reading(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &OpenVault, window, cx| this.open_vaults(window, cx)))
            .on_action(cx.listener(|this, _: &OpenRemote, window, cx| this.open_remote(window, cx)))
            .on_action(cx.listener(|this, _: &Reconnect, window, cx| this.reconnect(window, cx)))
            .on_action(cx.listener(|this, _: &OpenGraph, _, cx| this.open_graph(cx)))
            .on_action(cx.listener(|this, _: &ShowLocalGraph, _, cx| this.show_panel(Panel::Graph, cx)))
            .on_action(cx.listener(|this, _: &MoveNote, window, cx| this.open_folders(window, cx)))
            .on_action(cx.listener(|this, _: &ExtractSelection, window, cx| {
                let Some(tab) = this.active_tab().filter(|tab| tab.note.is_some()) else {
                    return;
                };
                let (id, editor) = (tab.id, tab.editor.read(cx));
                let range = editor.selected_range();
                if range.is_empty() {
                    this.status = Some("Select the text to extract first.".into());
                    cx.notify();
                    return;
                }
                let text = editor.text()[range.clone()].to_string();
                this.start(FileAction::Extract { id, range, text }, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RevealActiveFile, _, cx| {
                if let Some(path) = this.active_note().map(|note| note.path.clone()) {
                    this.reveal_dir(parent(&path), cx);
                    this.sidebar_mode = SidebarMode::Files;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ShowBookmarks, _, cx| {
                this.sidebar_mode = SidebarMode::Bookmarks;
                cx.notify();
            }))
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_panes(cx))
                    .child(self.render_status_bar(cx)),
            )
            .when(self.right_sidebar, |this| this.child(self.render_panels(cx)))
            .children(self.render_preview(cx))
            .children(self.render_graph(cx))
            .children(self.render_overlay(cx))
            .children(self.render_lost(cx))
    }
}
