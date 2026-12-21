//! A one-line text field, for names in prompts and queries in pickers and search.
//! It takes input methods the way the editor does, through `EntityInputHandler`.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine, SharedString, Style, TextAlign,
    TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px, relative,
};
use imutlet_text::{Document, EditKind, Selection, next_grapheme, next_word_end, prev_grapheme, prev_word_start};

use crate::editor::{
    Backspace, Copy, Cut, Delete, DeleteWordLeft, DeleteWordRight, MoveDown, MoveLeft, MoveLineEnd, MoveLineStart,
    MoveRight, MoveUp, MoveWordLeft, MoveWordRight, Paste, Redo, SelectAll, SelectLeft, SelectLineEnd, SelectLineStart,
    SelectRight, SelectWordLeft, SelectWordRight, Undo, primary,
};
use crate::theme::{self, color, color_alpha, text_font};

actions!(text_input, [Confirm, ConfirmSecondary, ConfirmShift, Cancel]);

const KEY_CONTEXT: &str = "TextInput";
const FONT_SIZE: f32 = 14.;
const LINE_HEIGHT: f32 = 20.;

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("left", MoveLeft, context),
        KeyBinding::new("right", MoveRight, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("home", MoveLineStart, context),
        KeyBinding::new("end", MoveLineEnd, context),
        KeyBinding::new("shift-home", SelectLineStart, context),
        KeyBinding::new("shift-end", SelectLineEnd, context),
        KeyBinding::new("up", MoveUp, context),
        KeyBinding::new("down", MoveDown, context),
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new(primary!("enter"), ConfirmSecondary, context),
        KeyBinding::new("shift-enter", ConfirmShift, context),
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new(primary!("a"), SelectAll, context),
        KeyBinding::new(primary!("z"), Undo, context),
        KeyBinding::new(primary!("shift-z"), Redo, context),
        KeyBinding::new(primary!("c"), Copy, context),
        KeyBinding::new(primary!("x"), Cut, context),
        KeyBinding::new(primary!("v"), Paste, context),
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
            KeyBinding::new("alt-backspace", DeleteWordLeft, context),
            KeyBinding::new("alt-delete", DeleteWordRight, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-left", MoveWordLeft, context),
            KeyBinding::new("ctrl-right", MoveWordRight, context),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
            KeyBinding::new("ctrl-delete", DeleteWordRight, context),
            KeyBinding::new("ctrl-y", Redo, context),
        ]);
    }
    cx.bind_keys(bindings);
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextInputEvent {
    Changed,
    /// Enter, with the primary modifier (`secondary`) or shift held.
    Confirm { secondary: bool, shift: bool },
    Cancel,
    /// Up or down: a picker moves its selection.
    Up,
    Down,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    document: Document,
    /// The text an input method is composing.
    marked: Option<Range<usize>>,
    placeholder: SharedString,
    /// How far the text is scrolled left to keep the cursor in view.
    scroll_x: Pixels,
    selecting: bool,
    /// The line last painted and where, to place clicks.
    last: Option<(ShapedLine, Point<Pixels>)>,
    /// Whether the text is shown as dots and kept off the clipboard, for a password.
    masked: bool,
}

/// What stands for each character of a masked text.
const MASK: char = '\u{2022}';

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            document: Document::new(""),
            marked: None,
            placeholder: placeholder.into(),
            scroll_x: px(0.),
            selecting: false,
            last: None,
            masked: false,
        }
    }

    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
    }

    /// Where an offset in the text is in the line shown.
    fn shown_offset(&self, offset: usize) -> usize {
        if !self.masked {
            return offset;
        }
        let text = self.document.text();
        text[..offset.min(text.len())].chars().count() * MASK.len_utf8()
    }

    /// Where an offset in the line shown is in the text.
    fn text_offset(&self, shown: usize) -> usize {
        if !self.masked {
            return shown;
        }
        let text = self.document.text();
        text.char_indices().nth(shown / MASK.len_utf8()).map_or(text.len(), |(offset, _)| offset)
    }

    pub fn text(&self) -> &str {
        self.document.text()
    }

    /// Replaces the text, selecting `selected` of it (clipped to the text).
    pub fn set_text(&mut self, text: &str, selected: Range<usize>, cx: &mut Context<Self>) {
        let text = text.replace(['\n', '\r'], " ");
        self.document = Document::new(&text);
        let buffer = self.document.buffer();
        let clip = |offset: usize| buffer.clip(offset.min(buffer.len()));
        let selection = Selection::new(clip(selected.start), clip(selected.end));
        self.document.set_selection(selection);
        self.marked = None;
        self.scroll_x = px(0.);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let next = if select { Selection::new(selection.anchor, offset) } else { Selection::cursor(offset) };
        self.document.set_selection(next);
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
        self.move_to(target, select, window, cx);
    }

    fn edit(&mut self, range: Range<usize>, text: &str, kind: EditKind, window: &mut Window, cx: &mut Context<Self>) {
        // One line: a pasted or composed line break becomes a space.
        let text = text.replace(['\n', '\r'], " ");
        self.document.edit(range, &text, kind);
        self.marked = None;
        self.after_edit(window, cx);
    }

    fn after_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn delete_toward(&mut self, target: usize, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let range =
            if selection.is_empty() { selection.head.min(target)..selection.head.max(target) } else { selection.range() };
        if !range.is_empty() {
            self.edit(range, "", EditKind::Deleting, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        if !range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.document.text()[range].to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        if !range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.document.text()[range.clone()].to_string()));
            self.edit(range, "", EditKind::Other, window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let range = self.document.selection().range();
            self.edit(range, &text, EditKind::Other, window, cx);
        }
    }

    fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        let (line, origin) = self.last.as_ref()?;
        if self.document.text().is_empty() {
            return Some(0);
        }
        Some(self.text_offset(line.closest_index_for_x(position.x - origin.x)).min(self.document.text().len()))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some(offset) = self.offset_at(event.position) else {
            return;
        };
        if event.click_count >= 2 {
            let end = self.document.text().len();
            self.document.set_selection(Selection::new(0, end));
            cx.notify();
            return;
        }
        self.selecting = true;
        self.move_to(offset, event.modifiers.shift, window, cx);
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting
            && event.pressed_button == Some(MouseButton::Left)
            && let Some(offset) = self.offset_at(event.position)
        {
            self.move_to(offset, true, window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .w_full()
            .px(px(8.))
            .py(px(5.))
            .rounded(px(4.))
            .bg(color(theme::SURFACE))
            .border_1()
            .border_color(color(if focused { theme::LINK } else { theme::BORDER }))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|this, _: &MoveLeft, window, cx| this.horizontal(false, false, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveRight, window, cx| this.horizontal(true, false, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectLeft, window, cx| this.horizontal(false, false, true, window, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, window, cx| this.horizontal(true, false, true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveWordLeft, window, cx| this.horizontal(false, true, false, window, cx)))
            .on_action(cx.listener(|this, _: &MoveWordRight, window, cx| this.horizontal(true, true, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectWordLeft, window, cx| this.horizontal(false, true, true, window, cx)))
            .on_action(cx.listener(|this, _: &SelectWordRight, window, cx| this.horizontal(true, true, true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveLineStart, window, cx| this.move_to(0, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectLineStart, window, cx| this.move_to(0, true, window, cx)))
            .on_action(cx.listener(|this, _: &MoveLineEnd, window, cx| {
                let end = this.document.text().len();
                this.move_to(end, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLineEnd, window, cx| {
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
            .on_action(cx.listener(|_, _: &MoveUp, _, cx| cx.emit(TextInputEvent::Up)))
            .on_action(cx.listener(|_, _: &MoveDown, _, cx| cx.emit(TextInputEvent::Down)))
            .on_action(cx.listener(|_, _: &Confirm, _, cx| cx.emit(TextInputEvent::Confirm { secondary: false, shift: false })))
            .on_action(cx.listener(|_, _: &ConfirmSecondary, _, cx| cx.emit(TextInputEvent::Confirm { secondary: true, shift: false })))
            .on_action(cx.listener(|_, _: &ConfirmShift, _, cx| cx.emit(TextInputEvent::Confirm { secondary: false, shift: true })))
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(TextInputEvent::Cancel)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(TextInputElement { input: cx.entity() })
    }
}

impl EntityInputHandler for TextInput {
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
        let range = range_utf16
            .map(|range| self.document.buffer().range_from_utf16(&range))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.document.selection().range());
        let new_text = new_text.replace(['\n', '\r'], " ");
        self.document.edit(range.clone(), &new_text, EditKind::Typing);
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
        let (line, origin) = self.last.as_ref()?;
        let range = self.document.buffer().range_from_utf16(&range_utf16);
        let start = line.x_for_index(self.shown_offset(range.start).min(line.len()));
        let end = line.x_for_index(self.shown_offset(range.end).min(line.len()));
        Some(Bounds::from_corners(
            point(origin.x + start, origin.y),
            point(origin.x + end.max(start + px(1.)), origin.y + px(LINE_HEIGHT)),
        ))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let offset = self.offset_at(point)?;
        Some(self.document.buffer().offset_to_utf16(offset))
    }
}

struct TextInputElement {
    input: Entity<TextInput>,
}

struct Prepainted {
    line: ShapedLine,
    origin: Point<Pixels>,
    selection: Option<Bounds<Pixels>>,
    cursor: Bounds<Pixels>,
}

impl Element for TextInputElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(LINE_HEIGHT).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.input.update(cx, |input, _| {
            let text = input.document.text().to_string();
            let empty = text.is_empty();
            let shown: SharedString = if empty {
                input.placeholder.clone()
            } else if input.masked {
                MASK.to_string().repeat(text.chars().count()).into()
            } else {
                text.into()
            };
            let run = |len: usize, underline: bool| TextRun {
                len,
                font: text_font(),
                color: color(if empty { theme::MUTED } else { theme::TEXT }),
                background_color: None,
                underline: underline.then(|| UnderlineStyle { thickness: px(1.), color: Some(color(theme::TEXT)), wavy: false }),
                strikethrough: None,
            };
            let runs = match input.marked.clone().filter(|_| !empty && !input.masked) {
                Some(marked) => [run(marked.start, false), run(marked.len(), true), run(shown.len() - marked.end, false)]
                    .into_iter()
                    .filter(|run| run.len > 0)
                    .collect(),
                None => vec![run(shown.len(), false)],
            };
            let line = window.text_system().shape_line(shown, px(FONT_SIZE), &runs, None);

            let selection = input.document.selection();
            let head_x = if empty { px(0.) } else { line.x_for_index(input.shown_offset(selection.head)) };
            // Keep the cursor in view, with a little room after it.
            let width = bounds.size.width;
            if head_x - input.scroll_x > width - px(2.) {
                input.scroll_x = head_x - width + px(2.);
            } else if head_x < input.scroll_x {
                input.scroll_x = head_x;
            }
            if line.width() < width {
                input.scroll_x = px(0.);
            }
            let origin = point(bounds.origin.x - input.scroll_x, bounds.origin.y);
            let range = selection.range();
            let selection = (!range.is_empty() && !empty).then(|| {
                Bounds::from_corners(
                    point(origin.x + line.x_for_index(input.shown_offset(range.start)), origin.y),
                    point(origin.x + line.x_for_index(input.shown_offset(range.end)), origin.y + px(LINE_HEIGHT)),
                )
            });
            let cursor = Bounds::from_corners(
                point(origin.x + head_x, origin.y + px(2.)),
                point(origin.x + head_x + px(1.5), origin.y + px(LINE_HEIGHT - 2.)),
            );
            input.last = Some((line.clone(), origin));
            Prepainted { line, origin, selection, cursor }
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepainted: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let focused = focus_handle.is_focused(window);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepainted.selection {
                window.paint_quad(fill(selection, color_alpha(theme::SELECTION)));
            }
            let _ = prepainted.line.paint(prepainted.origin, px(LINE_HEIGHT), TextAlign::Left, None, window, cx);
            if focused {
                window.paint_quad(fill(prepainted.cursor, color(theme::CURSOR)));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn input<'a>(cx: &'a mut TestAppContext) -> (Entity<TextInput>, &'a mut VisualTestContext) {
        cx.add_window_view(|_, cx| TextInput::new("Name", cx))
    }

    #[gpui::test]
    fn keeps_one_line_and_composes(cx: &mut TestAppContext) {
        let (input, cx) = input(cx);
        input.update_in(cx, |input, window, cx| {
            input.set_text("Note.md", 0..4, cx);
            assert_eq!(input.document.selection(), Selection::new(0, 4));
            input.replace_text_in_range(None, "a\nb", window, cx);
            assert_eq!(input.text(), "a b.md");
            // "nihon" in hiragana, then the kanji it converts to.
            input.replace_and_mark_text_in_range(None, "\u{306b}\u{307b}\u{3093}", Some(3..3), window, cx);
            assert_eq!(input.marked_text_range(window, cx), Some(3..6));
            input.replace_text_in_range(None, "\u{65e5}\u{672c}", window, cx);
            assert_eq!(input.text(), "a b\u{65e5}\u{672c}.md");
            assert_eq!(input.marked_text_range(window, cx), None);
        });
    }
}
