//! Pickers over the window: the quick switcher, which finds a note by its name or
//! folder, and the command palette, which runs a command by its name.

use std::ops::Range;

use gpui::{
    Action, ClickEvent, Context, Entity, Focusable, FontWeight, HighlightStyle, MouseButton, StyledText, Subscription, Window, deferred,
    div, prelude::*, px,
};

use super::files::{FileAction, Overlay, file_name};
use super::tabs::OpenIn;
use super::{
    BookmarkNote, CloseTab, DeleteNote, OpenGraph, OpenSettings, OpenVault, ShowLocalGraph, ShowBookmarks, ToggleReadingView, FindInNote, InsertTemplate, OpenDailyNote, OpenNextDailyNote, OpenPreviousDailyNote, ReplaceInNote, SearchVault, ShowBacklinks, ShowOutgoingLinks, ShowOutline, ShowTags, ToggleRightSidebar, GoBack, GoForward, NewNote, NewTab, NextTab, PreviousTab, QuickSwitcher, RenameNote,
    ExtractSelection, MoveNote, OpenRemote, Reconnect, RevealActiveFile, Save, SplitDown, SplitRight, Workspace, join, parent,
};
use crate::editor::{FoldAll, InsertLink, MoveLineDown, MoveLineUp, Redo, ToggleBold, ToggleCheckbox, ToggleCode, ToggleComment, ToggleHighlight, ToggleItalic, ToggleFold, ToggleStrikethrough, Undo, UnfoldAll};
use crate::theme::{self, color};
use crate::ui::fuzzy::fuzzy_match;
use crate::ui::{TextInput, TextInputEvent};

/// How many rows a picker shows at once.
const ROWS: usize = 12;

pub(super) struct PickerItem {
    pub label: String,
    pub detail: String,
    pub hint: String,
}

pub(super) enum PickerTarget {
    /// Vault paths of notes, in the order of the items.
    Notes(Vec<String>),
    Commands(Vec<Box<dyn Action>>),
    /// Vault paths of templates to insert.
    Templates(Vec<String>),
    /// Vaults to open in a new window.
    Vaults(Vec<crate::settings::RecentVault>),
    /// Folders to move a file into, with the file's path.
    Folders { path: String, folders: Vec<String> },
    /// Remote vaults to open again, and ssh hosts to connect to, to pick a folder there.
    Hosts(Vec<super::remote::RemoteChoice>),
    /// The folders in a folder of a remote home, and what each item does.
    RemoteFolders { browse: std::rc::Rc<super::remote::RemoteBrowse>, folder: String, choices: Vec<super::remote::FolderChoice> },
}

pub(super) struct Picker {
    input: Entity<TextInput>,
    items: Vec<PickerItem>,
    target: PickerTarget,
    /// The items that match the query, best first, with the label's matched bytes.
    matches: Vec<(usize, Vec<usize>)>,
    selected: usize,
    _subscription: Subscription,
}

/// The commands of the palette, by name.
pub(super) fn commands() -> Vec<(&'static str, Box<dyn Action>)> {
    vec![
        ("Create new note", Box::new(NewNote)),
        ("Rename note", Box::new(RenameNote)),
        ("Delete note", Box::new(DeleteNote)),
        ("Save note", Box::new(Save)),
        ("Open quick switcher", Box::new(QuickSwitcher)),
        ("New tab", Box::new(NewTab)),
        ("Close tab", Box::new(CloseTab)),
        ("Go to next tab", Box::new(NextTab)),
        ("Go to previous tab", Box::new(PreviousTab)),
        ("Navigate back", Box::new(GoBack)),
        ("Navigate forward", Box::new(GoForward)),
        ("Split right", Box::new(SplitRight)),
        ("Split down", Box::new(SplitDown)),
        ("Search the vault", Box::new(SearchVault)),
        ("Open today's daily note", Box::new(OpenDailyNote)),
        ("Open previous daily note", Box::new(OpenPreviousDailyNote)),
        ("Open next daily note", Box::new(OpenNextDailyNote)),
        ("Insert template", Box::new(InsertTemplate)),
        ("Bookmark this note", Box::new(BookmarkNote)),
        ("Toggle reading view", Box::new(ToggleReadingView)),
        ("Open settings", Box::new(OpenSettings)),
        ("Open another vault", Box::new(OpenVault)),
        ("Open remote vault (ssh)", Box::new(OpenRemote)),
        ("Reconnect to the vault", Box::new(Reconnect)),
        ("Open graph view", Box::new(OpenGraph)),
        ("Show local graph", Box::new(ShowLocalGraph)),
        ("Show bookmarks", Box::new(ShowBookmarks)),
        ("Find in note", Box::new(FindInNote)),
        ("Replace in note", Box::new(ReplaceInNote)),
        ("Toggle right sidebar", Box::new(ToggleRightSidebar)),
        ("Show backlinks", Box::new(ShowBacklinks)),
        ("Show outgoing links", Box::new(ShowOutgoingLinks)),
        ("Show outline", Box::new(ShowOutline)),
        ("Show tags", Box::new(ShowTags)),
        ("Toggle bold", Box::new(ToggleBold)),
        ("Toggle italic", Box::new(ToggleItalic)),
        ("Toggle highlight", Box::new(ToggleHighlight)),
        ("Toggle strikethrough", Box::new(ToggleStrikethrough)),
        ("Toggle inline code", Box::new(ToggleCode)),
        ("Toggle comment", Box::new(ToggleComment)),
        ("Toggle checkbox status", Box::new(ToggleCheckbox)),
        ("Insert Markdown link", Box::new(InsertLink)),
        ("Move file to another folder", Box::new(MoveNote)),
        ("Reveal file in navigation", Box::new(RevealActiveFile)),
        ("Extract current selection to a new note", Box::new(ExtractSelection)),
        ("Toggle fold on the current line", Box::new(ToggleFold)),
        ("Fold all headings and lists", Box::new(FoldAll)),
        ("Unfold all headings and lists", Box::new(UnfoldAll)),
        ("Move line up", Box::new(MoveLineUp)),
        ("Move line down", Box::new(MoveLineDown)),
        ("Undo", Box::new(Undo)),
        ("Redo", Box::new(Redo)),
        ("Quit", Box::new(crate::Quit)),
    ]
}

impl Workspace {
    pub(super) fn open_picker(&mut self, placeholder: &str, items: Vec<PickerItem>, target: PickerTarget, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(placeholder.to_string(), cx));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Changed => this.filter_picker(cx),
            TextInputEvent::Up => this.move_picker(-1, cx),
            TextInputEvent::Down => this.move_picker(1, cx),
            TextInputEvent::Confirm { secondary, shift } => this.confirm_picker(None, *secondary, *shift, window, cx),
            TextInputEvent::Cancel => this.close_overlay(window, cx),
        });
        window.focus(&input.focus_handle(cx), cx);
        let matches = (0..items.len()).map(|index| (index, Vec::new())).collect();
        self.overlay = Some(Overlay::Picker(Picker { input, items, target, matches, selected: 0, _subscription: subscription }));
        cx.notify();
    }

    /// The quick switcher: the notes opened lately first, then the rest by path.
    pub(super) fn open_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fs.is_none() {
            return;
        }
        let mut notes: Vec<String> = self.index.values().flatten().filter(|path| path.ends_with(".md")).cloned().collect();
        notes.sort_by_key(|path| (self.recent.iter().position(|recent| recent == path).unwrap_or(usize::MAX), path.to_lowercase()));
        let items = notes
            .iter()
            .map(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                let folder = super::parent(path);
                PickerItem { label: name.trim_end_matches(".md").to_string(), detail: folder.to_string(), hint: String::new() }
            })
            .collect();
        self.open_picker("Find or create a note...", items, PickerTarget::Notes(notes), window, cx);
    }

    /// Lists recent vaults to open one, or a typed folder or ssh:// URL, in a new window.
    pub(super) fn open_vaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vaults = crate::settings::AppSettings::load().recent_vaults;
        let items = vaults
            .iter()
            .map(|vault| {
                let name = vault.target.trim_end_matches('/').rsplit(['/', '\\']).next().unwrap_or(&vault.target);
                let current = if vault.target == self.vault.target { "this window" } else { "" };
                PickerItem { label: name.to_string(), detail: vault.target.clone(), hint: current.to_string() }
            })
            .collect();
        self.open_picker("Open a vault: pick one, or type a folder or ssh:// URL...", items, PickerTarget::Vaults(vaults), window, cx);
    }

    /// Asks for a folder to move the active note into.
    pub(super) fn open_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_note().map(|note| note.path.clone()) else {
            self.status = Some("Open a note to move it.".into());
            cx.notify();
            return;
        };
        let mut folders: Vec<String> = vec![String::new()];
        for file in self.index.values().flatten() {
            let mut folder = parent(file);
            while !folder.is_empty() && !folders.iter().any(|known| known == folder) {
                folders.push(folder.to_string());
                folder = parent(folder);
            }
        }
        folders.retain(|folder| folder != parent(&path) && !folder.starts_with('.'));
        folders.sort();
        let items = folders
            .iter()
            .map(|folder| PickerItem {
                label: if folder.is_empty() { "/".to_string() } else { folder.clone() },
                detail: String::new(),
                hint: String::new(),
            })
            .collect();
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        self.open_picker(&format!("Move {name} to a folder..."), items, PickerTarget::Folders { path, folders }, window, cx);
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (names, actions): (Vec<_>, Vec<_>) = commands().into_iter().unzip();
        let items = names
            .iter()
            .zip(&actions)
            .map(|(name, action)| {
                let hint = window
                    .highest_precedence_binding_for_action(action.as_ref())
                    .map(|binding| {
                        let os = cx.platform_info().os;
                        binding.keystrokes().iter().map(|keystroke| keystroke.display(os).to_string()).collect::<Vec<_>>().join(" ")
                    })
                    .unwrap_or_default();
                PickerItem { label: name.to_string(), detail: String::new(), hint }
            })
            .collect();
        self.open_picker("Type a command...", items, PickerTarget::Commands(actions), window, cx);
    }

    fn filter_picker(&mut self, cx: &mut Context<Self>) {
        let Some(Overlay::Picker(picker)) = &mut self.overlay else {
            return;
        };
        let query = picker.input.read(cx).text().to_string();
        let mut scored: Vec<(i64, usize, Vec<usize>)> = picker
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let by_name = fuzzy_match(&query, &item.label).map(|(score, positions)| (score + 20, positions));
                let full = join(&item.detail, &item.label);
                let by_path = fuzzy_match(&query, &full).map(|(score, _)| (score, Vec::new()));
                let (score, positions) = match (by_name, by_path) {
                    (Some(name), Some(path)) => if name.0 >= path.0 { name } else { path },
                    (name, path) => name.or(path)?,
                };
                Some((score, index, positions))
            })
            .collect();
        // Ties keep the base order (lately opened notes first).
        scored.sort_by_key(|(score, index, _)| (-score, *index));
        picker.matches = scored.into_iter().map(|(_, index, positions)| (index, positions)).collect();
        picker.selected = 0;
        cx.notify();
    }

    fn move_picker(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(Overlay::Picker(picker)) = &mut self.overlay
            && !picker.matches.is_empty()
        {
            let count = picker.matches.len() as isize;
            picker.selected = (picker.selected as isize + step).rem_euclid(count) as usize;
            cx.notify();
        }
    }

    /// Acts on the selected item (or `chosen`, when clicked). In the quick switcher,
    /// `secondary` opens the note in a new tab, and `shift`, or a query nothing
    /// matches, creates a note named by the query.
    fn confirm_picker(&mut self, chosen: Option<usize>, secondary: bool, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Overlay::Picker(picker)) = self.overlay.take() else {
            return;
        };
        let query = picker.input.read(cx).text().trim().to_string();
        let selected = chosen.or_else(|| picker.matches.get(picker.selected).map(|(index, _)| *index));
        self.restore_focus(window, cx);
        cx.notify();
        match picker.target {
            PickerTarget::Notes(notes) => {
                if (shift || selected.is_none()) && !query.is_empty() {
                    match file_name(&query, true) {
                        Ok(name) => self.create_note(join("", &name), cx),
                        Err(error) => self.status = Some(error),
                    }
                } else if let Some(index) = selected {
                    let open_in = if secondary { OpenIn::NewTab } else { OpenIn::Current };
                    self.open(notes[index].clone(), open_in, window, cx);
                }
            }
            PickerTarget::Commands(actions) => {
                if let Some(index) = selected {
                    window.dispatch_action(actions[index].boxed_clone(), cx);
                }
            }
            PickerTarget::Templates(templates) => {
                if let Some(index) = selected {
                    self.insert_template(&templates[index], window, cx);
                }
            }
            PickerTarget::Vaults(vaults) => {
                let vault = match selected {
                    Some(index) if !shift => vaults[index].clone(),
                    _ if !query.is_empty() => crate::settings::RecentVault { target: query, ssh_args: Vec::new() },
                    _ => return,
                };
                match crate::parse_target(&vault.target, vault.ssh_args) {
                    Ok((location, initial)) => crate::open_vault(location, initial, cx),
                    Err(error) => self.status = Some(error),
                }
            }
            PickerTarget::Hosts(choices) => {
                let host = match selected.map(|index| choices[index].clone()) {
                    Some(super::remote::RemoteChoice::Vault(vault)) if !shift => return self.reopen_remote(vault, cx),
                    Some(super::remote::RemoteChoice::Host(host)) if !shift => Some(host),
                    _ => super::remote::parse_host(&query),
                };
                match host {
                    Some(host) => self.connect_remote(host, window, cx),
                    None if !query.is_empty() => self.status = Some(format!("Not a host or an ssh command: {query}")),
                    None => {}
                }
            }
            PickerTarget::RemoteFolders { browse, folder, choices } => {
                let typed = (shift || selected.is_none()).then_some(query).filter(|query| !query.is_empty());
                let choice = selected.and_then(|index| choices.get(index));
                self.choose_remote_folder(browse, folder, choice, typed, window, cx);
            }
            PickerTarget::Folders { path, folders } => {
                if let Some(index) = selected {
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    self.drop_into(&super::files::DraggedEntry { path, name }, &folders[index], cx);
                }
            }
        }
    }

    pub(super) fn delete_active_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(note) = self.active_note() {
            let path = note.path.clone();
            self.start(FileAction::Delete { path, is_dir: false }, window, cx);
        }
    }

    pub(super) fn render_picker(&self, picker: &Picker, cx: &mut Context<Self>) -> impl IntoElement {
        let first = picker.selected.saturating_sub(ROWS - 1);
        let rows: Vec<_> = picker
            .matches
            .iter()
            .enumerate()
            .skip(first)
            .take(ROWS)
            .map(|(row, (index, positions))| {
                let item = &picker.items[*index];
                let selected = row == picker.selected;
                let highlight = HighlightStyle { color: Some(color(theme::LINK)), font_weight: Some(FontWeight::BOLD), ..Default::default() };
                let highlights: Vec<(Range<usize>, HighlightStyle)> = positions
                    .iter()
                    .map(|&offset| {
                        let length = item.label[offset..].chars().next().map_or(1, char::len_utf8);
                        (offset..offset + length, highlight)
                    })
                    .collect();
                let index = *index;
                div()
                    .id(("picker-row", row))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(selected, |style| style.bg(color(theme::BORDER)))
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(14.))
                            .text_color(color(theme::TEXT))
                            .child(StyledText::new(item.label.clone()).with_highlights(highlights)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .text_color(color(theme::MUTED))
                            .child(item.detail.clone()),
                    )
                    .child(div().flex_none().text_size(px(12.)).text_color(color(theme::MUTED)).child(item.hint.clone()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let secondary = event.modifiers().secondary(cx);
                        this.confirm_picker(Some(index), secondary, false, window, cx)
                    }))
            })
            .collect();
        let query_empty = picker.input.read(cx).text().trim().is_empty();
        let footer = match (&picker.target, picker.matches.is_empty() && !query_empty) {
            (PickerTarget::Notes(_), true) => "Enter to create this note".to_string(),
            (PickerTarget::Notes(_), false) => {
                let primary = super::PRIMARY;
                format!("Enter to open, {primary}+Enter in a new tab, Shift+Enter to create, Esc to close")
            }
            (PickerTarget::Commands(_), _) => "Enter to run, Esc to close".to_string(),
            (PickerTarget::Templates(_), _) => "Enter to insert at the cursor, Esc to close".to_string(),
            (PickerTarget::Folders { .. }, _) => "Enter to move the note there, Esc to close".to_string(),
            (PickerTarget::Hosts(_), _) => "Enter to open the vault or connect to the host, Shift+Enter to connect to what is typed, Esc to close".to_string(),
            (PickerTarget::RemoteFolders { .. }, _) => {
                "Enter to open or go into a folder, Shift+Enter to open the path typed, Esc to close".to_string()
            }
            (PickerTarget::Vaults(_), _) => {
                "Enter to open in a new window; type a folder or ssh://host/folder and Shift+Enter to open it".to_string()
            }
        };
        deferred(
            div()
                .id("picker-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(80.))
                .bg(color(theme::OVERLAY))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlay(window, cx);
                    }),
                )
                .child(
                    div()
                        .id("picker")
                        .w(px(600.))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .bg(color(theme::BACKGROUND))
                        .border_1()
                        .border_color(color(theme::BORDER))
                        .rounded(px(8.))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(picker.input.clone())
                        .child(div().flex().flex_col().children(rows))
                        .child(div().px(px(4.)).text_size(px(12.)).text_color(color(theme::MUTED)).child(footer)),
                ),
        )
        .with_priority(2)
    }
}
