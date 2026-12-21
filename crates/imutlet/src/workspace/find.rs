//! Finding and replacing text in the open note, with Ctrl+F and Ctrl+H: a
//! bar over the note marks every match, steps through them, and replaces one or all.

use std::ops::Range;

use gpui::{AnyElement, ClickEvent, Context, Entity, Focusable, Subscription, Window, div, prelude::*, px};

use super::Workspace;
use super::search::fold;
use crate::theme::{self, color};
use crate::ui::{TextInput, TextInputEvent};

pub(super) struct FindBar {
    query: Entity<TextInput>,
    replacement: Entity<TextInput>,
    replacing: bool,
    case_sensitive: bool,
    matches: Vec<Range<usize>>,
    current: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

/// Where `query` occurs in `text`, without overlaps, case ignored unless asked.
pub(super) fn find_matches(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        return text.match_indices(query).map(|(at, part)| at..at + part.len()).collect();
    }
    let (folded, map) = fold(text);
    let query = fold(query).0;
    let mut found: Vec<Range<usize>> = Vec::new();
    for (at, part) in folded.match_indices(query.as_str()) {
        let range = map[at]..map[at + part.len()];
        if found.last().is_none_or(|last| last.end <= range.start) && !range.is_empty() {
            found.push(range);
        }
    }
    found
}

impl Workspace {
    /// Opens the find bar over the active note, with the replace field when asked.
    pub(super) fn open_find(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().filter(|tab| tab.note.is_some()) else {
            return;
        };
        let id = tab.id;
        let selected = {
            let editor = tab.editor.read(cx);
            let range = editor.selected_range();
            let text = &editor.text()[range];
            (!text.is_empty() && !text.contains('\n')).then(|| text.to_string())
        };
        let bar_exists = tab.find.is_some();
        if !bar_exists {
            let query = cx.new(|cx| TextInput::new("Find", cx));
            let replacement = cx.new(|cx| TextInput::new("Replace", cx));
            let on_query = cx.subscribe_in(&query, window, move |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.update_find(id, true, cx),
                TextInputEvent::Confirm { shift, .. } => this.step_find(id, if *shift { -1 } else { 1 }, cx),
                TextInputEvent::Cancel => this.close_find(id, window, cx),
                TextInputEvent::Up => this.step_find(id, -1, cx),
                TextInputEvent::Down => this.step_find(id, 1, cx),
            });
            let on_replacement =
                cx.subscribe_in(&replacement, window, move |this, _, event: &TextInputEvent, window, cx| match event {
                    TextInputEvent::Confirm { secondary: true, .. } => this.replace_all(id, cx),
                    TextInputEvent::Confirm { .. } => this.replace_current(id, cx),
                    TextInputEvent::Cancel => this.close_find(id, window, cx),
                    _ => {}
                });
            if let Some(tab) = self.tab_mut(id) {
                tab.find = Some(FindBar {
                    query,
                    replacement,
                    replacing,
                    case_sensitive: false,
                    matches: Vec::new(),
                    current: None,
                    _subscriptions: vec![on_query, on_replacement],
                });
            }
        }
        let Some(bar) = self.tab_mut(id).and_then(|tab| tab.find.as_mut()) else {
            return;
        };
        bar.replacing |= replacing;
        let (query, replacement, show_replacement) = (bar.query.clone(), bar.replacement.clone(), bar.replacing);
        if let Some(selected) = selected {
            let length = selected.len();
            query.update(cx, |input, cx| input.set_text(&selected, 0..length, cx));
        } else {
            let length = query.read(cx).text().len();
            query.update(cx, |input, cx| input.set_text(&input.text().to_string(), 0..length, cx));
        }
        let focus = if replacing && bar_exists && show_replacement { replacement } else { query };
        window.focus(&focus.focus_handle(cx), cx);
        self.update_find(id, true, cx);
    }

    /// Finds the query again in the note. With `select`, the first match from the
    /// cursor on becomes the current one and is selected.
    pub(super) fn update_find(&mut self, id: usize, select: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let Some(bar) = tab.find.as_ref() else {
            return;
        };
        let editor = tab.editor.clone();
        let query = bar.query.read(cx).text().to_string();
        let matches = find_matches(editor.read(cx).text(), &query, bar.case_sensitive);
        let cursor = editor.read(cx).selected_range().start;
        let current = if matches.is_empty() {
            None
        } else if select {
            Some(matches.iter().position(|range| range.start >= cursor).unwrap_or(0))
        } else {
            bar.current.map(|current| current.min(matches.len() - 1))
        };
        editor.update(cx, |editor, cx| {
            editor.set_marks(matches.clone(), cx);
            if select && let Some(current) = current {
                editor.select_range(matches[current].clone(), cx);
            }
        });
        if let Some(bar) = self.tab_mut(id).and_then(|tab| tab.find.as_mut()) {
            bar.matches = matches;
            bar.current = current;
        }
        cx.notify();
    }

    fn step_find(&mut self, id: usize, delta: isize, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        let editor = tab.editor.clone();
        let Some(bar) = tab.find.as_mut().filter(|bar| !bar.matches.is_empty()) else {
            return;
        };
        let count = bar.matches.len() as isize;
        let next = match bar.current {
            Some(current) => (current as isize + delta).rem_euclid(count) as usize,
            None => 0,
        };
        bar.current = Some(next);
        let range = bar.matches[next].clone();
        editor.update(cx, |editor, cx| editor.select_range(range, cx));
        cx.notify();
    }

    fn replace_current(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let editor = tab.editor.clone();
        let Some(bar) = tab.find.as_ref() else {
            return;
        };
        let Some(range) = bar.current.and_then(|current| bar.matches.get(current)).cloned() else {
            return;
        };
        let replacement = bar.replacement.read(cx).text().to_string();
        let after = range.start + replacement.len();
        editor.update(cx, |editor, cx| {
            editor.apply_edits(vec![(range, replacement)], cx);
            editor.select_range(after..after, cx);
        });
        self.update_find(id, true, cx);
    }

    fn replace_all(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let editor = tab.editor.clone();
        let Some(bar) = tab.find.as_ref().filter(|bar| !bar.matches.is_empty()) else {
            return;
        };
        let replacement = bar.replacement.read(cx).text().to_string();
        let edits: Vec<(Range<usize>, String)> = bar.matches.iter().map(|range| (range.clone(), replacement.clone())).collect();
        let count = edits.len();
        editor.update(cx, |editor, cx| editor.apply_edits(edits, cx));
        self.update_find(id, false, cx);
        self.status = Some(format!("Replaced {count} matches.").into());
        cx.notify();
    }

    pub(super) fn close_find(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.find = None;
        let editor = tab.editor.clone();
        editor.update(cx, |editor, cx| editor.set_marks(Vec::new(), cx));
        window.focus(&editor.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn render_find_bar(&self, id: usize, bar: &FindBar, cx: &mut Context<Self>) -> AnyElement {
        let count = match (bar.current, bar.matches.len()) {
            (_, 0) if bar.query.read(cx).text().is_empty() => String::new(),
            (_, 0) => "No results".to_string(),
            (Some(current), total) => format!("{}/{total}", current + 1),
            (None, total) => format!("{total}"),
        };
        let button = |label: &'static str, tooltip_id: &'static str| {
            div()
                .id(tooltip_id)
                .px(px(7.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .text_color(color(theme::MUTED))
                .hover(|style| style.bg(color(theme::SURFACE)).text_color(color(theme::TEXT)))
                .child(label)
        };
        let case = button("Aa", "find-case")
            .when(bar.case_sensitive, |style| style.bg(color(theme::BORDER)).text_color(color(theme::TEXT)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(bar) = this.tab_mut(id).and_then(|tab| tab.find.as_mut()) {
                    bar.case_sensitive = !bar.case_sensitive;
                }
                this.update_find(id, true, cx);
            }));
        let first_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .child(div().w(px(260.)).child(bar.query.clone()))
            .child(div().min_w(px(64.)).text_size(px(12.)).text_color(color(theme::MUTED)).child(count))
            .child(case)
            .child(button("\u{2191}", "find-previous").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.step_find(id, -1, cx))))
            .child(button("\u{2193}", "find-next").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.step_find(id, 1, cx))))
            .child(button("Replace", "find-toggle-replace").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(bar) = this.tab_mut(id).and_then(|tab| tab.find.as_mut()) {
                    bar.replacing = !bar.replacing;
                }
                cx.notify();
            })))
            .child(div().flex_1())
            .child(button("\u{2715}", "find-close").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.close_find(id, window, cx))));
        let second_row = bar.replacing.then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .child(div().w(px(260.)).child(bar.replacement.clone()))
                .child(button("Replace", "find-replace-one").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.replace_current(id, cx))))
                .child(button("Replace all", "find-replace-all").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.replace_all(id, cx))))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(12.))
            .py(px(6.))
            .bg(color(theme::PANEL))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(first_row)
            .children(second_row)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_without_overlaps_and_by_case() {
        assert_eq!(find_matches("aaaa", "aa", false), vec![0..2, 2..4]);
        assert_eq!(find_matches("Plan plan PLAN", "plan", false), vec![0..4, 5..9, 10..14]);
        assert_eq!(find_matches("Plan plan PLAN", "plan", true), vec![5..9]);
        assert_eq!(find_matches("x", "", false), Vec::<Range<usize>>::new());
    }

    #[test]
    fn finds_in_japanese_with_byte_ranges() {
        let text = "\u{307e}\u{3060}\u{306e}\u{30bf}\u{30b9}\u{30af}\n\u{30bf}\u{30b9}\u{30af}";
        let found = find_matches(text, "\u{30bf}\u{30b9}\u{30af}", false);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|range| &text[range.clone()] == "\u{30bf}\u{30b9}\u{30af}"));
    }
}
