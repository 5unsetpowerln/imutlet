//! A linked note shown in a popup while the mouse rests on the link: the note's
//! text, or the part under a heading, in a read-only editor in reading view.

use std::time::Duration;

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Subscription,
    anchored, deferred, div, point, px,
};

use super::tabs::section;
use super::links::with_extension;
use super::{Workspace, parent};
use crate::editor::{Editor, EditorEvent};
use crate::theme::{self, color};

/// How long the preview stays after the mouse leaves the link, to let it move into it.
const LINGER: Duration = Duration::from_millis(350);

pub(super) struct Preview {
    editor: Entity<Editor>,
    /// The note shown, with the heading whose part is shown.
    shown: (String, Option<String>),
    position: Point<Pixels>,
    hovered: bool,
    _subscription: Subscription,
}

impl Workspace {
    /// Shows the note a link of tab `id` points at, or lets the preview go when the
    /// mouse left the link.
    pub(super) fn hover_link(&mut self, id: usize, hover: Option<(String, bool, Point<Pixels>)>, cx: &mut Context<Self>) {
        self.preview_generation += 1;
        let Some((target, wiki, position)) = hover else {
            let generation = self.preview_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LINGER).await;
                this.update(cx, |this, cx| {
                    if this.preview_generation == generation && !this.preview.as_ref().is_some_and(|preview| preview.hovered) {
                        this.preview = None;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
            return;
        };
        if target.contains("://") || target.starts_with("mailto:") {
            return;
        }
        let (file, heading) = match target.split_once('#') {
            Some((file, headings)) => (file, headings.rsplit('#').next().filter(|heading| !heading.is_empty()).map(str::to_string)),
            None => (target.as_str(), None),
        };
        let here = self.tab(id).and_then(|tab| tab.path()).map(str::to_string).unwrap_or_default();
        let path = if file.is_empty() { here } else { self.resolve(parent(&here), &with_extension(file), wiki) };
        let Some(text) = self.cache.notes.get(&path).map(|note| note.text.clone()) else {
            self.preview = None;
            cx.notify();
            return;
        };
        let shown = (path.clone(), heading.clone());
        if self.preview.as_ref().is_some_and(|preview| preview.shown == shown) {
            return;
        }
        let text = match &heading {
            Some(heading) => section(&text, heading).map_or(text.to_string(), str::to_string),
            None => text.to_string(),
        };
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(&text, cx);
            editor.set_reading(true, cx);
            editor
        });
        let note = path.clone();
        let subscription = cx.subscribe(&editor, move |this, editor, event: &EditorEvent, cx| {
            if let EditorEvent::NeedImage { source, wiki } = event {
                let shown = note.clone();
                let still = move |this: &Workspace| this.preview.as_ref().is_some_and(|preview| preview.shown.0 == shown);
                this.load_image_into(editor, Some(note.clone()), source.clone(), *wiki, still, cx);
            }
        });
        self.preview = Some(Preview { editor, shown, position, hovered: false, _subscription: subscription });
        cx.notify();
    }

    pub(super) fn render_preview(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let preview = self.preview.as_ref()?;
        let card = div()
            .id("note-preview")
            .occlude()
            .w(px(480.))
            .h(px(320.))
            .bg(color(theme::BACKGROUND))
            .border_1()
            .border_color(color(theme::BORDER))
            .rounded_md()
            .shadow_lg()
            .overflow_hidden()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered {
                    if let Some(preview) = this.preview.as_mut() {
                        preview.hovered = true;
                    }
                } else {
                    this.preview = None;
                    cx.notify();
                }
            }))
            .child(preview.editor.clone());
        Some(deferred(anchored().position(preview.position + point(px(8.), px(16.))).snap_to_window_with_margin(px(8.)).child(card)).with_priority(2))
    }
}
