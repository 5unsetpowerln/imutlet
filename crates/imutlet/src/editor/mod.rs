//! The note editor: live preview of markdown, where the lines holding the cursor or
//! the selection show their source and every other line is rendered.

mod commands;
mod element;
mod embed;
mod fold;
mod suggest;
mod table;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, Image, KeyBinding, KeyContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, UTF16Selection, Window, actions, div, prelude::*, px,
};
use imutlet_highlight::{Highlighter, Token};
use imutlet_markdown::{Analysis, LineKind, ListContinuation, analyze, continue_line};
use imutlet_text::{Document, EditKind, Selection, next_grapheme, next_word_end, prev_grapheme, prev_word_start};

use element::{EditorElement, Layout};
pub use suggest::{Suggestion, Suggestions};
use suggest::{SuggestCancel, SuggestConfirm, SuggestNext, SuggestPrevious};

actions!(
    editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        MoveWordLeft,
        MoveWordRight,
        SelectWordLeft,
        SelectWordRight,
        MoveLineStart,
        MoveLineEnd,
        SelectLineStart,
        SelectLineEnd,
        MoveDocStart,
        MoveDocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        SelectAll,
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Newline,
        Indent,
        Outdent,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        ToggleBold,
        ToggleItalic,
        ToggleHighlight,
        ToggleStrikethrough,
        ToggleCode,
        ToggleComment,
        ToggleCheckbox,
        InsertLink,
        MoveLineUp,
        MoveLineDown,
        ToggleFold,
        FoldAll,
        UnfoldAll,
    ]
);

const KEY_CONTEXT: &str = "Editor";
/// The key context in reading view, where only keys that move and copy are bound.
const READING_CONTEXT: &str = "EditorReading";
const INDENT: &str = "\t";

/// A keystroke with the platform's primary modifier: cmd on macOS, ctrl elsewhere.
/// (gpui's keymap parser does not take a "secondary-" prefix.)
/// It expands to a `&'static str`, which `KeyBinding::new` requires.
macro_rules! primary {
    ($keystroke:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $keystroke) } else { concat!("ctrl-", $keystroke) }
    };
}
pub(crate) use primary;

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("left", MoveLeft, context),
        KeyBinding::new("right", MoveRight, context),
        KeyBinding::new("up", MoveUp, context),
        KeyBinding::new("down", MoveDown, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("home", MoveLineStart, context),
        KeyBinding::new("end", MoveLineEnd, context),
        KeyBinding::new("shift-home", SelectLineStart, context),
        KeyBinding::new("shift-end", SelectLineEnd, context),
        KeyBinding::new("pageup", PageUp, context),
        KeyBinding::new("pagedown", PageDown, context),
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("enter", Newline, context),
        KeyBinding::new("tab", Indent, context),
        KeyBinding::new("shift-tab", Outdent, context),
        KeyBinding::new(primary!("a"), SelectAll, context),
        KeyBinding::new(primary!("z"), Undo, context),
        KeyBinding::new(primary!("shift-z"), Redo, context),
        KeyBinding::new(primary!("c"), Copy, context),
        KeyBinding::new(primary!("x"), Cut, context),
        KeyBinding::new(primary!("v"), Paste, context),
        KeyBinding::new(primary!("b"), ToggleBold, context),
        KeyBinding::new(primary!("i"), ToggleItalic, context),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("alt-left", MoveWordLeft, context),
            KeyBinding::new("alt-right", MoveWordRight, context),
            KeyBinding::new("alt-shift-left", SelectWordLeft, context),
            KeyBinding::new("alt-shift-right", SelectWordRight, context),
            KeyBinding::new("cmd-left", MoveLineStart, context),
            KeyBinding::new("cmd-right", MoveLineEnd, context),
            KeyBinding::new("cmd-shift-left", SelectLineStart, context),
            KeyBinding::new("cmd-shift-right", SelectLineEnd, context),
            KeyBinding::new("cmd-up", MoveDocStart, context),
            KeyBinding::new("cmd-down", MoveDocEnd, context),
            KeyBinding::new("cmd-shift-up", SelectDocStart, context),
            KeyBinding::new("cmd-shift-down", SelectDocEnd, context),
            KeyBinding::new("alt-backspace", DeleteWordLeft, context),
            KeyBinding::new("alt-delete", DeleteWordRight, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-left", MoveWordLeft, context),
            KeyBinding::new("ctrl-right", MoveWordRight, context),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
            KeyBinding::new("ctrl-home", MoveDocStart, context),
            KeyBinding::new("ctrl-end", MoveDocEnd, context),
            KeyBinding::new("ctrl-shift-home", SelectDocStart, context),
            KeyBinding::new("ctrl-shift-end", SelectDocEnd, context),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
            KeyBinding::new("ctrl-delete", DeleteWordRight, context),
            KeyBinding::new("ctrl-y", Redo, context),
        ]);
    }
    cx.bind_keys(bindings);
    cx.bind_keys([
        KeyBinding::new(primary!("k"), InsertLink, context),
        KeyBinding::new(primary!("l"), ToggleCheckbox, context),
        KeyBinding::new(primary!("/"), ToggleComment, context),
        KeyBinding::new("alt-up", MoveLineUp, context),
        KeyBinding::new("alt-down", MoveLineDown, context),
        KeyBinding::new(primary!("]"), Indent, context),
        KeyBinding::new(primary!("["), Outdent, context),
    ]);
    let reading = Some(READING_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", MoveUp, reading),
        KeyBinding::new("down", MoveDown, reading),
        KeyBinding::new("pageup", PageUp, reading),
        KeyBinding::new("pagedown", PageDown, reading),
        KeyBinding::new("space", PageDown, reading),
        KeyBinding::new("shift-space", PageUp, reading),
        KeyBinding::new(primary!("a"), SelectAll, reading),
        KeyBinding::new(primary!("c"), Copy, reading),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-up" } else { "ctrl-home" }, MoveDocStart, reading),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-down" } else { "ctrl-end" }, MoveDocEnd, reading),
    ]);
    // After the editor's own, so that they win while suggestions show.
    suggest::bind_keys(cx);
}

#[derive(Clone, Debug)]
pub enum EditorEvent {
    /// The text changed.
    Changed,
    /// An image was pasted. Whoever owns the editor stores it and inserts a link.
    PasteImage(Image),
    /// A link was clicked with the secondary modifier (ctrl, or cmd on macOS).
    OpenLink { target: String, wiki: bool },
    /// The mouse went onto a link with the secondary modifier held (or any link in
    /// reading view), at a point of the window; `None` when it left it.
    HoverLink(Option<(String, bool, Point<Pixels>)>),
    /// The note embeds an image the editor has not got. Whoever owns the editor
    /// loads it and hands it over with `set_image`.
    NeedImage { source: String, wiki: bool },
}

/// An image a note embeds, by its source as written.
#[derive(Clone)]
pub enum ImageState {
    Loading,
    Ready { image: Arc<Image>, width: f32, height: f32 },
    /// An embedded note, or the part of it under a heading.
    Note(Arc<str>),
    Failed(String),
}

type Tokens = Rc<Vec<(Range<usize>, Token)>>;

pub struct Editor {
    focus_handle: FocusHandle,
    document: Document,
    analysis: Analysis,
    analysis_version: Option<u64>,
    highlighter: Highlighter,
    /// The tokens of each code block, in the order of `analysis.code_blocks`, with
    /// ranges relative to the block's content.
    block_tokens: Vec<Tokens>,
    token_cache: HashMap<u64, Tokens>,
    /// The text an input method is composing, as a source range.
    marked: Option<Range<usize>>,
    scroll_y: Pixels,
    /// The x a run of up/down moves keeps aiming at.
    goal_x: Option<Pixels>,
    autoscroll: bool,
    selecting: bool,
    /// The link last reported under the mouse.
    hovered_link: Option<(String, bool)>,
    /// Folded rows with their text, to find them again after edits.
    folds: Vec<(usize, String)>,
    /// Which rows the last layout hid in folds.
    hidden: Vec<bool>,
    /// Link targets (without a heading) that lead to no file, drawn dimmed.
    unresolved: std::collections::HashSet<String>,
    heights: HashMap<u64, Pixels>,
    /// Column widths of the tables drawn as grids, by table.
    table_columns: HashMap<usize, table::TableColumns>,
    /// How far each table wider than the column is scrolled sideways.
    table_scroll: HashMap<usize, Pixels>,
    /// The table whose scroll bar is being dragged, and where on its thumb it was taken.
    bar_drag: Option<(usize, Pixels)>,
    last_layout: Option<Rc<Layout>>,
    images: HashMap<String, ImageState>,
    /// Pictures of the note's drawings (Mermaid diagrams, display math), by
    /// `drawing_key`.
    drawings: HashMap<u64, ImageState>,
    /// Images found by the analysis and not yet asked for.
    wanted_images: Vec<(String, bool)>,
    /// Ranges painted behind the text, as the find bar's matches.
    marks: Vec<Range<usize>>,
    suggestions: Option<Suggestions>,
    /// Where the suggestions' query starts on screen, taken from the last layout
    /// while it was current, for render, which runs before the next layout.
    suggestion_anchor: Option<Bounds<Pixels>>,
    /// Where the input method was last told the text is, while this editor has focus.
    input_method_bounds: Option<Bounds<Pixels>>,
    /// Reading view: everything rendered, no caret, no edits but checkboxes.
    reading: bool,
    /// The note's name, shown as a title above its first line.
    title: Option<gpui::SharedString>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Editor {
    pub fn new(text: &str, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            document: Document::new(text),
            analysis: Analysis::default(),
            analysis_version: None,
            highlighter: Highlighter::new(),
            block_tokens: Vec::new(),
            token_cache: HashMap::new(),
            marked: None,
            scroll_y: px(0.),
            goal_x: None,
            autoscroll: false,
            selecting: false,
            hovered_link: None,
            folds: Vec::new(),
            hidden: Vec::new(),
            unresolved: Default::default(),
            title: None,
            heights: HashMap::new(),
            table_columns: HashMap::new(),
            table_scroll: HashMap::new(),
            bar_drag: None,
            last_layout: None,
            images: HashMap::new(),
            drawings: HashMap::new(),
            wanted_images: Vec::new(),
            marks: Vec::new(),
            suggestions: None,
            suggestion_anchor: None,
            input_method_bounds: None,
            reading: false,
        }
    }

    pub fn text(&self) -> &str {
        self.document.text()
    }

    pub fn version(&self) -> u64 {
        self.document.version()
    }

    /// Replaces the whole text and starts the undo history over: for another note
    /// (`keep_position` false: the cursor and the scroll go to the top), or for the
    /// same note changed elsewhere (they stay where they can).
    pub fn reset(&mut self, text: &str, keep_position: bool, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        self.document = Document::new(text);
        // The new document counts versions from the start, so the last layout, of
        // the old text, could pass for one of the new.
        self.last_layout = None;
        if keep_position {
            let buffer = self.document.buffer();
            let clip = |offset: usize| buffer.clip(offset.min(buffer.len()));
            let selection = Selection::new(clip(selection.anchor), clip(selection.head));
            self.document.set_selection(selection);
        } else {
            self.scroll_y = px(0.);
            // Another note: the same source may name another file.
            self.images.clear();
            self.wanted_images.clear();
        }
        // A new document counts versions from the start again.
        self.analysis_version = None;
        self.marked = None;
        self.goal_x = None;
        cx.notify();
    }

    /// Inserts text in place of the selection, as one undo step.
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        self.edit(range, text, EditKind::Other, window, cx);
    }

    /// Sets which link targets lead to no file, to draw them dimmed.
    pub fn set_unresolved(&mut self, unresolved: std::collections::HashSet<String>, cx: &mut Context<Self>) {
        if unresolved != self.unresolved {
            self.unresolved = unresolved;
            cx.notify();
        }
    }

    /// Applies edits made to the note from outside, such as links written again after
    /// a file moved, as one undo step. Ranges are in the text before any of them.
    pub fn apply_edits(&mut self, edits: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) {
        self.document.edit_many(edits);
        self.marked = None;
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    pub fn reading(&self) -> bool {
        self.reading
    }

    pub fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        self.reading = reading;
        self.suggestions = None;
        self.marked = None;
        cx.notify();
    }

    /// Sets the title shown above the first line, or none.
    pub fn set_title(&mut self, title: Option<gpui::SharedString>, cx: &mut Context<Self>) {
        if title != self.title {
            self.title = title;
            cx.notify();
        }
    }

    /// Where the editor is in its note: the selection's anchor and head, and how far
    /// it is scrolled, in pixels.
    pub fn position(&self) -> (usize, usize, f32) {
        let selection = self.document.selection();
        (selection.anchor, selection.head, f32::from(self.scroll_y))
    }

    /// Goes back to a position taken with `position`, as far as the text allows.
    pub fn set_position(&mut self, anchor: usize, head: usize, scroll: f32, cx: &mut Context<Self>) {
        let buffer = self.document.buffer();
        let clip = |offset: usize| buffer.clip(offset.min(buffer.len()));
        let selection = Selection::new(clip(anchor), clip(head));
        self.document.set_selection(selection);
        self.scroll_y = px(scroll.max(0.));
        self.autoscroll = false;
        self.goal_x = None;
        cx.notify();
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.document.selection().range()
    }

    /// Paints ranges of the text behind it, until set again.
    pub fn set_marks(&mut self, marks: Vec<Range<usize>>, cx: &mut Context<Self>) {
        self.marks = marks;
        cx.notify();
    }

    /// Selects a range of the text and scrolls it into view, as for a search hit.
    pub fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let buffer = self.document.buffer();
        let clip = |offset: usize| buffer.clip(offset.min(buffer.len()));
        let selection = Selection::new(clip(range.start), clip(range.end));
        self.document.set_selection(selection);
        self.autoscroll = true;
        self.goal_x = None;
        cx.notify();
    }

    fn refresh_analysis(&mut self) {
        let version = self.document.version();
        if self.analysis_version == Some(version) {
            return;
        }
        let text = self.document.text();
        self.analysis = analyze(text);
        self.analysis_version = Some(version);
        for image in self.analysis.lines.iter().flat_map(|line| &line.images) {
            if !self.images.contains_key(&image.source) {
                self.images.insert(image.source.clone(), ImageState::Loading);
                self.wanted_images.push((image.source.clone(), image.wiki));
            }
        }
        if self.token_cache.len() > 256 {
            self.token_cache.clear();
        }
        let mut block_tokens = Vec::with_capacity(self.analysis.code_blocks.len());
        for block in &self.analysis.code_blocks {
            let code = &text[block.content.clone()];
            let language = block.language.as_deref().unwrap_or("");
            let mut hasher = DefaultHasher::new();
            (language, code).hash(&mut hasher);
            let tokens = self
                .token_cache
                .entry(hasher.finish())
                .or_insert_with(|| Rc::new(self.highlighter.highlight(language, code)))
                .clone();
            block_tokens.push(tokens);
        }
        self.block_tokens = block_tokens;
    }

    pub fn set_image(&mut self, source: &str, state: ImageState, cx: &mut Context<Self>) {
        self.images.insert(source.to_string(), state);
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let next = if select { Selection::new(selection.anchor, offset) } else { Selection::cursor(offset) };
        self.document.set_selection(next);
        self.autoscroll = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn horizontal(&mut self, forward: bool, word: bool, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let text = self.document.text();
        let target = if !select && !word && !selection.is_empty() {
            if forward { selection.range().end } else { selection.range().start }
        } else {
            match (forward, word) {
                (true, false) => next_grapheme(text, selection.head),
                (false, false) => prev_grapheme(text, selection.head),
                (true, true) => next_word_end(text, selection.head),
                (false, true) => prev_word_start(text, selection.head),
            }
        };
        self.goal_x = None;
        self.move_to(target, select, window, cx);
    }

    fn vertical(&mut self, lines: f32, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let head = if !select && !selection.is_empty() {
            if lines < 0. { selection.range().start } else { selection.range().end }
        } else {
            selection.head
        };
        let goal_x = self
            .goal_x
            .or_else(|| self.bounds_for_offsets(head..head).map(|bounds| bounds.left()))
            .unwrap_or(px(0.));
        let target = self.vertical_target(head, lines, goal_x).unwrap_or_else(|| {
            // Off the laid-out rows: move by source rows, keeping the byte column.
            let buffer = self.document.buffer();
            let row = buffer.row_for_offset(head);
            let column = head - buffer.line_start(row);
            let rows = lines.abs().max(1.) as usize;
            let count = buffer.line_count();
            let mut target_row = if lines < 0. { row.saturating_sub(rows) } else { (row + rows).min(count - 1) };
            // Folded rows are passed over; the first row is never folded away.
            let hidden = |row: usize| self.hidden.get(row).copied().unwrap_or(false);
            while hidden(target_row) && target_row > 0 && target_row + 1 < count {
                target_row = if lines < 0. { target_row - 1 } else { target_row + 1 };
            }
            if hidden(target_row) {
                return buffer.line_start(row) + buffer.line(row).len();
            }
            if target_row == row {
                return if lines < 0. { 0 } else { buffer.len() };
            }
            buffer.clip(buffer.line_start(target_row) + column.min(buffer.line(target_row).len()))
        });
        self.move_to(target, select, window, cx);
        self.goal_x = Some(goal_x);
    }

    /// The end of the cursor's line, or its start: after the tabs that indent it, and
    /// before them only from right after them.
    fn line_bound(&self, end: bool) -> usize {
        let buffer = self.document.buffer();
        let head = self.document.selection().head;
        let row = buffer.row_for_offset(head);
        let range = buffer.line_range(row);
        if end {
            return range.end;
        }
        let text = range.start + leading_tabs(buffer.line(row));
        if head == text { range.start } else { text }
    }

    fn edit(&mut self, range: Range<usize>, text: &str, kind: EditKind, window: &mut Window, cx: &mut Context<Self>) {
        self.document.edit(range, text, kind);
        self.marked = None;
        self.after_edit(window, cx);
    }

    fn after_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.autoscroll = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn delete_toward(&mut self, target: usize, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let range = if selection.is_empty() {
            selection.head.min(target)..selection.head.max(target)
        } else {
            selection.range()
        };
        if !range.is_empty() {
            self.edit(range, "", EditKind::Deleting, window, cx);
        }
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let buffer = self.document.buffer();
        let row = buffer.row_for_offset(selection.head);
        let line_start = buffer.line_start(row);
        match continue_line(buffer.line(row)) {
            Some(ListContinuation::End(range)) if selection.is_empty() => {
                self.edit(line_start + range.start..line_start + range.end, "", EditKind::Other, window, cx);
            }
            Some(ListContinuation::Prefix(prefix)) => {
                self.edit(selection.range(), &format!("\n{prefix}"), EditKind::Other, window, cx);
            }
            _ => {
                // Writing goes on at the level the line is indented to with tabs.
                let start = selection.range().start;
                let row = buffer.row_for_offset(start);
                let tabs = leading_tabs(&buffer.line(row)[..start - buffer.line_start(row)]);
                self.edit(selection.range(), &format!("\n{}", INDENT.repeat(tabs)), EditKind::Typing, window, cx);
            }
        }
    }

    fn selected_rows(&self) -> Range<usize> {
        let buffer = self.document.buffer();
        let range = self.document.selection().range();
        buffer.row_for_offset(range.start)..buffer.row_for_offset(range.end) + 1
    }

    /// A tab at the head of each selected row indents it as a whole, wherever the
    /// cursor is in it; only in the code of a code block is a tab text at the cursor.
    fn indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_analysis();
        let rows = self.selected_rows();
        let in_code = rows.len() == 1 && self.analysis.lines.get(rows.start).is_some_and(|line| line.kind == LineKind::Code);
        if in_code {
            let range = self.document.selection().range();
            self.edit(range, INDENT, EditKind::Other, window, cx);
        } else {
            let buffer = self.document.buffer();
            let starts: Vec<usize> = rows.map(|row| buffer.line_start(row)).collect();
            // A cursor at the head of a row goes after its new tab, or typing would go
            // in front of it.
            let selection = self.document.selection();
            let past = |offset: usize| offset + starts.iter().filter(|&&start| start <= offset).count() * INDENT.len();
            self.document.edit_many(starts.iter().map(|&start| (start..start, INDENT.to_string())).collect());
            self.document.set_selection(Selection::new(past(selection.anchor), past(selection.head)));
            self.after_edit(window, cx);
        }
    }

    fn outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        let buffer = self.document.buffer();
        let edits: Vec<(Range<usize>, String)> = self
            .selected_rows()
            .filter_map(|row| {
                let line = buffer.line(row);
                let start = buffer.line_start(row);
                let width = if line.starts_with('\t') {
                    1
                } else {
                    line.bytes().take(INDENT.len()).take_while(|&b| b == b' ').count()
                };
                (width > 0).then(|| (start..start + width, String::new()))
            })
            .collect();
        if !edits.is_empty() {
            self.document.edit_many(edits);
            self.after_edit(window, cx);
        }
    }

    fn wrap_selection(&mut self, marker: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        let selected = self.document.text()[range.clone()].to_string();
        self.edit(range.clone(), &format!("{marker}{selected}{marker}"), EditKind::Other, window, cx);
        let start = range.start + marker.len();
        self.document.set_selection(Selection::new(start, start + selected.len()));
    }

    fn toggle_task(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let checked = self.document.text()[range.clone()] != *"[ ]";
        self.edit(range, if checked { "[ ]" } else { "[x]" }, EditKind::Other, window, cx);
        self.document.set_selection(selection);
    }

    /// The text of `range` for the clipboard, with the tabs before it on its first
    /// line, which indent that line but are not in the text, so that a paste here
    /// can keep the levels of its lines.
    fn clipboard_item(&self, range: Range<usize>) -> ClipboardItem {
        let buffer = self.document.buffer();
        let row = buffer.row_for_offset(range.start);
        let level = leading_tabs(&buffer.line(row)[..range.start - buffer.line_start(row)]);
        ClipboardItem::new_string_with_json_metadata(self.document.text()[range].to_string(), level)
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        if !range.is_empty() {
            cx.write_to_clipboard(self.clipboard_item(range));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        if !range.is_empty() {
            cx.write_to_clipboard(self.clipboard_item(range.clone()));
            self.edit(range, "", EditKind::Other, window, cx);
        }
    }

    /// Pasted text with its lines at the level of the line it goes into. The first
    /// line goes where the cursor is, without its own tabs when only tabs are before
    /// the cursor; each line after it keeps its level relative to the first, which
    /// was `copied` tabs deeper than its own tabs say; and the line the rest of the
    /// cursor's line ends up on stays at its level.
    fn at_level(&self, text: &str, at: usize, copied: usize) -> String {
        let Some((first, rest)) = text.split_once('\n') else {
            return text.to_string();
        };
        let buffer = self.document.buffer();
        let row = buffer.row_for_offset(at);
        let before = &buffer.line(row)[..at - buffer.line_start(row)];
        let level = leading_tabs(before);
        let base = copied + leading_tabs(first);
        let mut result = String::from(if level == before.len() { &first[leading_tabs(first)..] } else { first });
        let lines: Vec<&str> = rest.split('\n').collect();
        for (index, line) in lines.iter().enumerate() {
            let own = leading_tabs(line);
            let tabs = if index + 1 == lines.len() && line.is_empty() { level } else { (level + own).saturating_sub(base) };
            result.push('\n');
            result.push_str(&INDENT.repeat(tabs));
            result.push_str(&line[own..]);
        }
        result
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let image = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.clone()),
            _ => None,
        });
        if let Some(image) = image {
            cx.emit(EditorEvent::PasteImage(image));
        } else if let Some(text) = item.text() {
            let copied = item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::String(text) => text.metadata_json::<usize>(),
                _ => None,
            });
            let range = self.document.selection().range();
            let text = self.at_level(&text.replace("\r\n", "\n"), range.start, copied.unwrap_or(0));
            self.edit(range, &text, EditKind::Other, window, cx);
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if let Some(row) = self.fold_arrow_at(event.position) {
            self.toggle_fold(row, window, cx);
            return;
        }
        // A wide table's scroll bar is taken by its thumb, or the thumb comes under the
        // pointer from elsewhere on the bar.
        if let Some(bar) = self.table_bar_at(event.position) {
            let (left, width) = bar.thumb();
            let grab = if left <= event.position.x && event.position.x < left + width { event.position.x - left } else { width / 2. };
            self.table_scroll.insert(bar.table, bar.scroll_for(event.position.x - grab));
            self.bar_drag = Some((bar.table, grab));
            cx.notify();
            return;
        }
        let Some(hit) = self.hit(event.position) else {
            return;
        };
        if !event.modifiers.shift
            && let Some(task) = hit.task
        {
            self.toggle_task(task, window, cx);
            return;
        }
        if (event.modifiers.secondary(cx) || self.reading)
            && let Some((target, wiki)) = hit.link
        {
            if target.starts_with("[^") {
                self.follow_footnote(&target, window, cx);
            } else {
                cx.emit(EditorEvent::OpenLink { target, wiki });
            }
            return;
        }
        self.goal_x = None;
        match event.click_count {
            2 => {
                let text = self.document.text();
                let start = prev_word_start(text, next_grapheme(text, hit.offset).min(text.len()));
                let end = next_word_end(text, start);
                self.document.set_selection(Selection::new(start, end));
                cx.notify();
            }
            3 => {
                let buffer = self.document.buffer();
                let range = buffer.line_range(buffer.row_for_offset(hit.offset));
                let end = (range.end + 1).min(buffer.len());
                self.document.set_selection(Selection::new(range.start, end));
                cx.notify();
            }
            _ => {
                self.selecting = true;
                self.move_to(hit.offset, event.modifiers.shift, window, cx);
            }
        }
    }

    /// Moves from a footnote reference ("[^1]") to its definition, or from a
    /// definition ("[^1]:") to the first reference to it.
    fn follow_footnote(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.document.text();
        let found = match target.strip_suffix(':') {
            Some(reference) => text.match_indices(reference).map(|(at, _)| at).find(|&at| !text[at + reference.len()..].starts_with(':')),
            None => text
                .match_indices(&format!("{target}:"))
                .map(|(at, _)| at)
                .find(|&at| at == 0 || text[..at].ends_with('\n')),
        };
        if let Some(at) = found {
            self.move_to(at, false, window, cx);
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((table, grab)) = self.bar_drag
            && event.pressed_button == Some(MouseButton::Left)
        {
            if let Some(bar) = self.table_bar(table) {
                self.table_scroll.insert(table, bar.scroll_for(event.position.x - grab));
                cx.notify();
            }
            return;
        }
        if self.selecting
            && event.pressed_button == Some(MouseButton::Left)
            && let Some(hit) = self.hit(event.position)
        {
            self.move_to(hit.offset, true, window, cx);
            return;
        }
        let inside = self.last_layout.as_ref().is_some_and(|layout| layout.bounds.contains(&event.position));
        let link = (inside && (event.modifiers.secondary(cx) || self.reading))
            .then(|| self.hit(event.position))
            .flatten()
            .and_then(|hit| hit.link);
        if link != self.hovered_link {
            self.hovered_link = link.clone();
            cx.emit(EditorEvent::HoverLink(link.map(|(target, wiki)| (target, wiki, event.position))));
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
        self.bar_drag = None;
    }

    /// Tells the input method where the text is whenever a layout moves it. The
    /// platform asks by itself only when focus comes into the window and right
    /// after the input method changes the text, before that text is laid out, so
    /// without this its candidate window stays where focus came in.
    pub(super) fn place_input_method(&mut self, window: &mut Window) {
        if !self.focus_handle.is_focused(window) {
            // Told again when focus comes back, as another editor may have moved it.
            self.input_method_bounds = None;
            return;
        }
        let buffer = self.document.buffer();
        let marked = self.marked.as_ref().map(|range| buffer.range_to_utf16(range));
        let selection = self.document.selection();
        let selection = UTF16Selection { range: buffer.range_to_utf16(&selection.range()), reversed: selection.is_reversed() };
        // The same place the platform asks for, so the two never disagree.
        let bounds = gpui::PlatformInputHandler::compute_ime_candidate_bounds(marked, &selection, |range| {
            self.bounds_for_offsets(buffer.range_from_utf16(&range))
        });
        if bounds.is_some() && bounds != self.input_method_bounds {
            self.input_method_bounds = bounds;
            window.invalidate_character_coordinates();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let mut delta = event.delta.pixel_delta(px(24.));
        // Shift turns a wheel sideways.
        if event.modifiers.shift && delta.x == px(0.) {
            delta = gpui::point(delta.y, px(0.));
        }
        // Mostly sideways over a table wider than the column, the table moves.
        if delta.x.abs() > delta.y.abs()
            && let Some((table, overflow)) = self.wide_table_at(event.position)
        {
            let scroll = self.table_scroll.entry(table).or_default();
            *scroll = (*scroll - delta.x).max(px(0.)).min(overflow);
            cx.notify();
            return;
        }
        self.scroll_y = (self.scroll_y - delta.y).max(px(0.));
        cx.notify();
    }
}

impl Render for Editor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.suggestions.is_some() && !self.suggestions_live() {
            self.suggestions = None;
        }
        let mut key_context = KeyContext::default();
        key_context.add(if self.reading { READING_CONTEXT } else { KEY_CONTEXT });
        if self.suggestions.is_some() {
            key_context.add(suggest::SUGGESTING);
        }
        let suggestions = self.render_suggestions(cx);
        div()
            .key_context(key_context)
            .on_action(cx.listener(|this, _: &SuggestNext, _, cx| this.suggest_step(1, cx)))
            .on_action(cx.listener(|this, _: &SuggestPrevious, _, cx| this.suggest_step(-1, cx)))
            .on_action(cx.listener(|this, _: &SuggestConfirm, window, cx| this.suggest_confirm(None, window, cx)))
            .on_action(cx.listener(|this, _: &SuggestCancel, _, cx| this.suggest_cancel(cx)))
            .track_focus(&self.focus_handle)
            .size_full()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|this, _: &MoveLeft, window, cx| this.horizontal(false, false, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, window, cx| this.horizontal(true, false, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, window, cx| this.horizontal(false, false, true, window, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, window, cx| this.horizontal(true, false, true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveWordLeft, window, cx| this.horizontal(false, true, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveWordRight, window, cx| this.horizontal(true, true, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectWordLeft, window, cx| this.horizontal(false, true, true, window, cx)))
            .on_action(cx.listener(|this, _: &SelectWordRight, window, cx| this.horizontal(true, true, true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, window, cx| this.vertical(-1., false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.vertical(1., false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, window, cx| this.vertical(-1., true, window, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, window, cx| this.vertical(1., true, window, cx)))
            .on_action(cx.listener(|this, _: &PageUp, window, cx| {
                let lines = (this.viewport_height() / px(BASE_LINE)).floor().max(1.);
                this.vertical(-lines, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PageDown, window, cx| {
                let lines = (this.viewport_height() / px(BASE_LINE)).floor().max(1.);
                this.vertical(lines, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineStart, window, cx| {
                let target = this.line_bound(false);
                this.move_to(target, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineEnd, window, cx| {
                let target = this.line_bound(true);
                this.move_to(target, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLineStart, window, cx| {
                let target = this.line_bound(false);
                this.move_to(target, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLineEnd, window, cx| {
                let target = this.line_bound(true);
                this.move_to(target, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveDocStart, window, cx| this.move_to(0, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectDocStart, window, cx| this.move_to(0, true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveDocEnd, window, cx| {
                let end = this.document.text().len();
                this.move_to(end, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectDocEnd, window, cx| {
                let end = this.document.text().len();
                this.move_to(end, true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                let end = this.document.text().len();
                this.document.set_selection(Selection::new(0, end));
                window.notify_text_selection_changed(&this.focus_handle);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Backspace, window, cx| {
                let target = prev_grapheme(this.document.text(), this.document.selection().head);
                this.delete_toward(target, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Delete, window, cx| {
                let target = next_grapheme(this.document.text(), this.document.selection().head);
                this.delete_toward(target, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteWordLeft, window, cx| {
                let target = prev_word_start(this.document.text(), this.document.selection().head);
                this.delete_toward(target, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteWordRight, window, cx| {
                let target = next_word_end(this.document.text(), this.document.selection().head);
                this.delete_toward(target, window, cx)
            }))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(|this, _: &Undo, window, cx| {
                if this.document.undo() {
                    this.marked = None;
                    this.after_edit(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Redo, window, cx| {
                if this.document.redo() {
                    this.marked = None;
                    this.after_edit(window, cx);
                }
            }))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &ToggleBold, window, cx| this.wrap_selection("**", window, cx)))
            .on_action(cx.listener(|this, _: &ToggleItalic, window, cx| this.wrap_selection("*", window, cx)))
            .on_action(cx.listener(|this, _: &ToggleHighlight, window, cx| {
                this.run_command(|text, selection| Some(commands::toggle_marker(text, selection, "==")), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleStrikethrough, window, cx| {
                this.run_command(|text, selection| Some(commands::toggle_marker(text, selection, "~~")), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleCode, window, cx| {
                this.run_command(|text, selection| Some(commands::toggle_marker(text, selection, "`")), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleComment, window, cx| {
                this.run_command(|text, selection| Some(commands::toggle_comment(text, selection)), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleCheckbox, window, cx| {
                this.run_command(|text, selection| Some(commands::toggle_checkbox(text, selection)), window, cx)
            }))
            .on_action(cx.listener(|this, _: &InsertLink, window, cx| {
                this.run_command(|text, selection| Some(commands::insert_link(text, selection)), window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.run_command(|text, selection| commands::move_lines(text, selection, true), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleFold, window, cx| this.toggle_fold_at_cursor(window, cx)))
            .on_action(cx.listener(|this, _: &FoldAll, _, cx| this.fold_all(true, cx)))
            .on_action(cx.listener(|this, _: &UnfoldAll, _, cx| this.fold_all(false, cx)))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.run_command(|text, selection| commands::move_lines(text, selection, false), window, cx)
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(EditorElement { editor: cx.entity() })
            .children(suggestions)
    }
}

/// The line height of body text, which page up and down step by.
const BASE_LINE: f32 = 26.4;

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let buffer = self.document.buffer();
        let range = buffer.range_from_utf16(&range_utf16);
        actual_range.replace(buffer.range_to_utf16(&range));
        Some(buffer.text()[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let selection = self.document.selection();
        Some(UTF16Selection {
            range: self.document.buffer().range_to_utf16(&selection.range()),
            reversed: selection.is_reversed(),
        })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.buffer().range_from_utf16(&range_utf16);
        self.document.set_selection_in_group(Selection::new(range.start, range.end));
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.document.buffer().len_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.document.buffer().range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading {
            return;
        }
        let range = range_utf16
            .map(|range| self.document.buffer().range_from_utf16(&range))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.document.selection().range());
        self.edit(range, text, EditKind::Typing, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading {
            return;
        }
        let range = range_utf16
            .map(|range| self.document.buffer().range_from_utf16(&range))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.document.selection().range());
        self.document.edit(range.clone(), new_text, EditKind::Typing);
        self.marked = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        if let Some(selected) = new_selected_range_utf16 {
            let buffer = self.document.buffer();
            let start = buffer.offset_to_utf16(range.start);
            let length: usize = new_text.chars().map(char::len_utf16).sum();
            let anchor = buffer.offset_from_utf16(start + selected.start.min(length));
            let head = buffer.offset_from_utf16(start + selected.end.min(length));
            self.document.set_selection_in_group(Selection::new(anchor, head));
        }
        self.after_edit(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.document.buffer().range_from_utf16(&range_utf16);
        self.bounds_for_offsets(range)
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, element_bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let hit = self.hit(point)?;
        Some(self.document.buffer().offset_to_utf16(hit.offset))
    }
}

/// How many tabs a line starts with.
fn leading_tabs(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b'\t').count()
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;

    // "niho" and "nihongo" in hiragana, as an input method shows them while composing,
    // and the kanji "nihongo" converts to.
    const NIHO: &str = "\u{306b}\u{307b}";
    const NIHONGO: &str = "\u{306b}\u{307b}\u{3093}\u{3054}";
    const KANJI: &str = "\u{65e5}\u{672c}\u{8a9e}";

    fn editor_at_end<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<Editor>, &'a mut VisualTestContext) {
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::new(text, cx));
        editor.update(cx, |editor, _| {
            let end = editor.text().len();
            editor.document.set_selection(Selection::cursor(end));
        });
        (editor, cx)
    }

    fn selected(editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>) -> Option<Range<usize>> {
        editor.selected_text_range(false, window, cx).map(|selection| selection.range)
    }

    #[gpui::test]
    fn composes_converts_and_commits(cx: &mut TestAppContext) {
        let (editor, cx) = editor_at_end("Note: ", cx);
        editor.update_in(cx, |editor, window, cx| {
            editor.replace_and_mark_text_in_range(None, NIHO, Some(2..2), window, cx);
            assert_eq!(editor.text(), format!("Note: {NIHO}"));
            assert_eq!(editor.marked_text_range(window, cx), Some(6..8));
            assert_eq!(selected(editor, window, cx), Some(8..8));

            editor.replace_and_mark_text_in_range(None, NIHONGO, Some(4..4), window, cx);
            assert_eq!(editor.text(), format!("Note: {NIHONGO}"));
            assert_eq!(editor.marked_text_range(window, cx), Some(6..10));

            // A conversion candidate comes selected.
            editor.replace_and_mark_text_in_range(None, KANJI, Some(0..3), window, cx);
            assert_eq!(editor.text(), format!("Note: {KANJI}"));
            assert_eq!(editor.marked_text_range(window, cx), Some(6..9));
            assert_eq!(selected(editor, window, cx), Some(6..9));

            editor.replace_text_in_range(None, KANJI, window, cx);
            assert_eq!(editor.text(), format!("Note: {KANJI}"));
            assert_eq!(editor.marked_text_range(window, cx), None);
            assert_eq!(selected(editor, window, cx), Some(9..9));
            assert_eq!(editor.text_for_range(6..9, &mut None, window, cx).as_deref(), Some(KANJI));

            // The whole composition is one step to undo.
            assert!(editor.document.undo());
            assert_eq!(editor.text(), "Note: ");
        });
    }

    #[gpui::test]
    fn cancels_a_composition(cx: &mut TestAppContext) {
        let (editor, cx) = editor_at_end("a", cx);
        editor.update_in(cx, |editor, window, cx| {
            editor.replace_and_mark_text_in_range(None, NIHO, Some(2..2), window, cx);
            editor.replace_and_mark_text_in_range(None, "", None, window, cx);
            assert_eq!(editor.text(), "a");
            assert_eq!(editor.marked_text_range(window, cx), None);
            assert_eq!(selected(editor, window, cx), Some(1..1));
        });
    }

    #[gpui::test]
    fn counts_utf16_around_an_emoji(cx: &mut TestAppContext) {
        // A smiling face: two UTF-16 units, four bytes.
        let (editor, cx) = editor_at_end("\u{1f600}x", cx);
        editor.update_in(cx, |editor, window, cx| {
            assert_eq!(selected(editor, window, cx), Some(3..3));
            assert_eq!(editor.text_length_utf16(window, cx), Some(3));
            editor.replace_and_mark_text_in_range(Some(2..3), NIHO, Some(1..1), window, cx);
            assert_eq!(editor.text(), format!("\u{1f600}{NIHO}"));
            assert_eq!(editor.marked_text_range(window, cx), Some(2..4));
            assert_eq!(selected(editor, window, cx), Some(3..3));
            editor.unmark_text(window, cx);
            assert_eq!(editor.marked_text_range(window, cx), None);
            assert_eq!(editor.text(), format!("\u{1f600}{NIHO}"));
        });
    }

    /// What an input method does on a real platform, where no frame is drawn between
    /// setting the composed text and asking where it is: both in one update. Returns
    /// the answer then, and the answer once the next frame is drawn.
    fn compose_then_ask(
        text: &str,
        cursor: usize,
        steps: &[&str],
        cx: &mut TestAppContext,
    ) -> (Option<Bounds<Pixels>>, Option<Bounds<Pixels>>) {
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::new(text, cx));
        editor.update(cx, |editor, _| editor.document.set_selection(Selection::cursor(cursor)));
        let (last, earlier) = steps.split_last().expect("a step at least");
        for step in earlier {
            cx.run_until_parked();
            let length: usize = step.chars().map(char::len_utf16).sum();
            editor.update_in(cx, |editor, window, cx| editor.replace_and_mark_text_in_range(None, step, Some(length..length), window, cx));
        }
        cx.run_until_parked();
        let ask = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
            let bounds = editor.last_layout.as_ref().expect("drawn").bounds;
            let marked = editor.marked_text_range(window, cx);
            let selection = editor.selected_text_range(true, window, cx).expect("a selection");
            gpui::PlatformInputHandler::compute_ime_candidate_bounds(marked, &selection, |range| editor.bounds_for_range(range, bounds, window, cx))
        };
        let before = editor.update_in(cx, |editor, window, cx| {
            let length: usize = last.chars().map(char::len_utf16).sum();
            editor.replace_and_mark_text_in_range(None, last, Some(length..length), window, cx);
            ask(editor, window, cx)
        });
        cx.run_until_parked();
        let after = editor.update_in(cx, |editor, window, cx| ask(editor, window, cx));
        (before, after)
    }

    #[gpui::test]
    fn input_method_asks_where_its_text_is_before_the_frame(cx: &mut TestAppContext) {
        // Composing before text whose characters do not line up with the composed
        // ones, and converting to a candidate of another length at a line's end.
        let cases: [(&str, usize, &[&str]); 6] = [
            ("\u{65e5}\u{672c}", 0, &["n"]),
            ("a\u{65e5}\u{672c}", 0, &["\u{ff4b}"]),
            ("12\u{6708}", 0, &["\u{ff4b}"]),
            ("\u{1f600}", 0, &["\u{304b}"]),
            ("Note: ", 6, &["\u{3048}\u{304c}\u{304a}", "\u{1f600}"]),
            ("", 0, &["\u{3042}\u{3044}", "ai"]),
        ];
        for (text, cursor, steps) in cases {
            let (_, after) = compose_then_ask(text, cursor, steps, cx);
            assert!(after.is_some(), "the next frame tells where the text is: {text:?} {steps:?}");
        }
    }

    #[gpui::test]
    fn tells_the_input_method_where_the_text_moved(cx: &mut TestAppContext) {
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::new("Paragraph one", cx));
        editor.update_in(cx, |editor, window, cx| {
            window.focus(&editor.focus_handle, cx);
            editor.document.set_selection(Selection::cursor(13));
        });
        cx.run_until_parked();
        let told = |editor: &Entity<Editor>, cx: &mut gpui::VisualTestContext| {
            editor.read_with(cx, |editor, _| editor.input_method_bounds).expect("told once laid out")
        };
        let at_end = told(&editor, cx);

        // A new line: the next text starts below, at the left.
        editor.update_in(cx, |editor, window, cx| editor.replace_text_in_range(None, "\n", window, cx));
        cx.run_until_parked();
        let below = told(&editor, cx);
        assert!(below.origin.y > at_end.origin.y && below.origin.x < at_end.origin.x, "{at_end:?} then {below:?}");

        // Composing there: where the composed text starts, as the platform asks.
        editor.update_in(cx, |editor, window, cx| {
            editor.replace_and_mark_text_in_range(None, "\u{304b}", Some(1..1), window, cx);
        });
        cx.run_until_parked();
        let composing = told(&editor, cx);
        let start = editor.read_with(cx, |editor, _| editor.bounds_for_offsets(14..14)).expect("in view");
        assert_eq!(composing, start);
        let after = editor.update_in(cx, |editor, window, cx| {
            editor.replace_and_mark_text_in_range(None, "\u{304b}\u{3044}", Some(2..2), window, cx);
            editor.unmark_text(window, cx);
            editor.document.selection().head
        });
        cx.run_until_parked();
        let typed = told(&editor, cx);
        let caret = editor.read_with(cx, |editor, _| editor.bounds_for_offsets(after..after)).expect("in view");
        assert_eq!(typed, caret);
        assert!(typed.origin.x > composing.origin.x);
    }

    #[gpui::test]
    fn moving_down_right_after_an_edit_goes_by_rows(cx: &mut TestAppContext) {
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::new("\u{65e5}\u{672c}\nx", cx));
        cx.run_until_parked();
        let head = editor.update_in(cx, |editor, window, cx| {
            editor.replace_text_in_range(None, "a", window, cx);
            editor.vertical(1., false, window, cx);
            editor.document.selection().head
        });
        assert_eq!(editor.read_with(cx, |editor, _| editor.document.buffer().row_for_offset(head)), 1);

        let (editor, cx) = cx.add_window_view(|_, cx| Editor::new("a\nb\nc", cx));
        cx.run_until_parked();
        let head = editor.update_in(cx, |editor, window, cx| {
            let end = editor.text().len();
            editor.edit(0..end, "", EditKind::Deleting, window, cx);
            editor.vertical(1., false, window, cx);
            editor.document.selection().head
        });
        assert_eq!(head, 0);
    }

    #[gpui::test]
    fn writing_goes_on_at_the_level_of_the_tabs(cx: &mut TestAppContext) {
        let (editor, cx) = editor_at_end("\tabc", cx);
        editor.update_in(cx, |editor, window, cx| {
            editor.newline(&Newline, window, cx);
            assert_eq!(editor.text(), "\tabc\n\t");
            // An empty item ends, and its line stays at its level.
            editor.replace_text_in_range(None, "- ", window, cx);
            editor.newline(&Newline, window, cx);
            assert_eq!(editor.text(), "\tabc\n\t");
            editor.replace_text_in_range(None, "> q", window, cx);
            editor.newline(&Newline, window, cx);
            assert_eq!(editor.text(), "\tabc\n\t> q\n\t> ");
        });
    }

    #[gpui::test]
    fn tab_indents_the_line_and_home_stops_after_its_tabs(cx: &mut TestAppContext) {
        let (editor, cx) = editor_at_end("ab\n```\nx\n```", cx);
        editor.update_in(cx, |editor, window, cx| {
            editor.document.set_selection(Selection::cursor(1));
            editor.indent(&Indent, window, cx);
            assert_eq!(editor.text(), "\tab\n```\nx\n```");
            assert_eq!(editor.document.selection().head, 2);
            assert_eq!(editor.line_bound(false), 1);
            editor.document.set_selection(Selection::cursor(1));
            assert_eq!(editor.line_bound(false), 0);
            editor.document.set_selection(Selection::cursor(0));
            assert_eq!(editor.line_bound(false), 1);
            // In code a tab is text at the cursor.
            editor.document.set_selection(Selection::cursor(9));
            editor.indent(&Indent, window, cx);
            assert_eq!(editor.text(), "\tab\n```\nx\t\n```");
        });
    }

    #[gpui::test]
    fn pasted_lines_take_the_level_they_go_to(cx: &mut TestAppContext) {
        let (editor, cx) = editor_at_end("\tA\n\tB\n\t", cx);
        editor.update_in(cx, |editor, window, cx| {
            // Copied from after the tabs of a level-1 line, into a level-1 line.
            editor.document.set_selection(Selection::new(1, 5));
            editor.copy(&Copy, window, cx);
            editor.document.set_selection(Selection::cursor(8));
            editor.paste(&Paste, window, cx);
            assert_eq!(editor.text(), "\tA\n\tB\n\tA\n\tB");
        });
        let (editor, cx) = editor_at_end("\t", cx);
        editor.update_in(cx, |editor, window, cx| {
            // From elsewhere, each line keeps its own tabs on top of the level.
            cx.write_to_clipboard(ClipboardItem::new_string("x\n\ty\nz".to_string()));
            editor.paste(&Paste, window, cx);
            assert_eq!(editor.text(), "\tx\n\t\ty\n\tz");
        });
        let (editor, cx) = editor_at_end("\tA\n\t\tB\nC", cx);
        editor.update_in(cx, |editor, window, cx| {
            // Whole lines pasted at the head of a line one level up keep their shape
            // from there, and the rest of the line keeps its level.
            editor.document.set_selection(Selection::new(0, 7));
            editor.copy(&Copy, window, cx);
            editor.document.set_selection(Selection::cursor(7));
            editor.paste(&Paste, window, cx);
            assert_eq!(editor.text(), "\tA\n\t\tB\nA\n\tB\nC");
        });
    }

    #[gpui::test]
    fn tab_on_an_empty_line_leaves_the_cursor_after_the_tab(cx: &mut TestAppContext) {
        let (editor, cx) = editor_at_end("a\n", cx);
        editor.update_in(cx, |editor, window, cx| {
            editor.indent(&Indent, window, cx);
            assert_eq!(editor.document.selection(), Selection::cursor(3));
            editor.replace_text_in_range(None, "x", window, cx);
            assert_eq!(editor.text(), "a\n\tx");
        });
    }
}
