//! A list of suggestions under the text being typed, such as notes after
//! `[[` and tags after `#`. The owner of the editor works out what to suggest; the
//! editor shows the list, takes the keys that move in it, and writes the choice.

use std::ops::Range;

use gpui::{
    App, ClickEvent, Context, HighlightStyle, KeyBinding, StyledText, Window, actions, anchored, deferred, div, point,
    prelude::*, px,
};

use super::{Editor, EditKind, KEY_CONTEXT};
use crate::theme::{self, color};

actions!(editor, [SuggestNext, SuggestPrevious, SuggestConfirm, SuggestCancel]);

/// The key context added while suggestions show, so that their keys win over the
/// editor's own.
pub(super) const SUGGESTING: &str = "suggesting";

pub(super) fn bind_keys(cx: &mut App) {
    let context = Some("Editor && suggesting");
    cx.bind_keys([
        KeyBinding::new("down", SuggestNext, context),
        KeyBinding::new("up", SuggestPrevious, context),
        KeyBinding::new("ctrl-n", SuggestNext, context),
        KeyBinding::new("ctrl-p", SuggestPrevious, context),
        KeyBinding::new("enter", SuggestConfirm, context),
        KeyBinding::new("tab", SuggestConfirm, context),
        KeyBinding::new("escape", SuggestCancel, context),
    ]);
    let _ = KEY_CONTEXT;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub detail: String,
    /// What replaces the typed query when it is chosen.
    pub insert: String,
    /// Byte offsets of `label` that the query matched.
    pub matched: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestions {
    /// The typed query the choice replaces.
    pub range: Range<usize>,
    pub items: Vec<Suggestion>,
    pub selected: usize,
}

/// How many suggestions show at once.
const SHOWN: usize = 10;

impl Editor {
    /// Shows suggestions for the query at `range`, or hides them with `None`. The
    /// selection is kept on the same label when it is still offered.
    pub fn set_suggestions(&mut self, suggestions: Option<Suggestions>, cx: &mut Context<Self>) {
        let previous = self.suggestions.take();
        self.suggestions = suggestions.map(|mut new| {
            if let Some(label) = previous.as_ref().and_then(|old| old.items.get(old.selected)).map(|item| &item.label) {
                new.selected = new.items.iter().position(|item| &item.label == label).unwrap_or(0);
            }
            new
        });
        cx.notify();
    }

    /// Whether suggestions still belong where the cursor is.
    pub(super) fn suggestions_live(&self) -> bool {
        let selection = self.document.selection();
        self.suggestions.as_ref().is_some_and(|suggestions| {
            selection.range().is_empty()
                && selection.head >= suggestions.range.start
                && selection.head <= suggestions.range.end
        })
    }

    pub(super) fn suggest_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(suggestions) = self.suggestions.as_mut().filter(|suggestions| !suggestions.items.is_empty()) {
            let count = suggestions.items.len() as isize;
            suggestions.selected = (suggestions.selected as isize + delta).rem_euclid(count) as usize;
            cx.notify();
        }
    }

    pub(super) fn suggest_confirm(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggestions) = self.suggestions.take() else {
            return;
        };
        let Some(item) = suggestions.items.get(index.unwrap_or(suggestions.selected)) else {
            return;
        };
        self.edit(suggestions.range.clone(), &item.insert, EditKind::Other, window, cx);
    }

    pub(super) fn suggest_cancel(&mut self, cx: &mut Context<Self>) {
        self.suggestions = None;
        cx.notify();
    }

    /// Takes where the query starts from the layout just made, and draws again when
    /// it moved, so that the list follows it.
    pub(super) fn place_suggestions(&mut self, cx: &mut Context<Self>) {
        let anchor = self.suggestions.as_ref().and_then(|suggestions| self.bounds_for_offsets(suggestions.range.start..suggestions.range.start));
        if anchor != self.suggestion_anchor {
            self.suggestion_anchor = anchor;
            cx.notify();
        }
    }

    /// The list under the query, placed where the last layout put the query.
    pub(super) fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let suggestions = self.suggestions.as_ref().filter(|_| self.suggestions_live())?;
        let anchor = self.suggestion_anchor?;
        let first = suggestions.selected.saturating_sub(SHOWN - 1);
        let rows: Vec<_> = suggestions
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take(SHOWN)
            .map(|(index, item)| {
                let highlight = HighlightStyle { color: Some(color(theme::LINK)), ..Default::default() };
                let highlights: Vec<(Range<usize>, HighlightStyle)> = item
                    .matched
                    .iter()
                    .map(|&at| {
                        let length = item.label[at..].chars().next().map_or(1, char::len_utf8);
                        (at..at + length, highlight)
                    })
                    .collect();
                div()
                    .id(("suggestion", index))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(index == suggestions.selected, |style| style.bg(color(theme::BORDER)))
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(div().text_color(color(theme::TEXT)).child(StyledText::new(item.label.clone()).with_highlights(highlights)))
                    .child(div().text_size(px(11.)).text_color(color(theme::MUTED)).child(item.detail.clone()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.suggest_confirm(Some(index), window, cx)))
            })
            .collect();
        Some(
            deferred(
                anchored().position(point(anchor.left(), anchor.bottom() + px(4.))).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("suggestions")
                        .occlude()
                        .min_w(px(260.))
                        .max_w(px(520.))
                        .p(px(4.))
                        .rounded(px(6.))
                        .bg(color(theme::PANEL))
                        .border_1()
                        .border_color(color(theme::BORDER))
                        .shadow_lg()
                        .children(rows),
                ),
            )
            .with_priority(2),
        )
    }
}
