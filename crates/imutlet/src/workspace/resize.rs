//! Resizing the sidebars by dragging their inner edges.

use gpui::{
    AppContext, Context, CursorStyle, DragMoveEvent, InteractiveElement, IntoElement, Render, StatefulInteractiveElement, Styled, Window,
    div, prelude::FluentBuilder, px,
};

use super::Workspace;

/// The left sidebar's width before it is changed.
pub(super) const SIDEBAR_WIDTH: f32 = 260.;
/// The right sidebar's width before it is changed.
pub(super) const PANEL_WIDTH: f32 = 270.;
/// A sidebar is not made narrower than this.
const MIN_WIDTH: f32 = 160.;
/// The notes keep at least this much of the window.
const MIN_NOTES: f32 = 320.;

/// The sidebar whose edge is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Left,
    Right,
}

/// An edge being dragged.
pub(super) struct DraggedEdge(pub Edge);

/// What follows the pointer while an edge is dragged: nothing, as the sidebar
/// itself shows the new width.
pub(super) struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A strip along a sidebar's inner edge that resizes the sidebar when dragged. Its
/// parent must be positioned.
pub(super) fn edge_handle(edge: Edge) -> impl IntoElement {
    div()
        .id(match edge {
            Edge::Left => "sidebar-edge",
            Edge::Right => "panel-edge",
        })
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(5.))
        .when(edge == Edge::Left, |handle| handle.right_0())
        .when(edge == Edge::Right, |handle| handle.left_0())
        .cursor(CursorStyle::ResizeLeftRight)
        .occlude()
        .on_drag(DraggedEdge(edge), |_, _, _, cx| cx.new(|_| NoPreview))
}

impl Workspace {
    /// Follows the pointer with the edge being dragged, leaving the notes room.
    pub(super) fn drag_edge(&mut self, event: &DragMoveEvent<DraggedEdge>, _window: &mut Window, cx: &mut Context<Self>) {
        let bounds = event.bounds;
        let x = event.event.position.x;
        let total = f32::from(bounds.size.width);
        match event.drag(cx).0 {
            Edge::Left => {
                let other = if self.right_sidebar { self.panel_width } else { 0. };
                self.sidebar_width = f32::from(x - bounds.left()).min(total - other - MIN_NOTES).max(MIN_WIDTH).round();
            }
            Edge::Right => {
                self.panel_width = f32::from(bounds.right() - x).min(total - self.sidebar_width - MIN_NOTES).max(MIN_WIDTH).round();
            }
        }
        cx.notify();
    }
}
