//! The notes area split into panes side by side and one above another: a tree of
//! splits whose leaves are the workspace's panes, with dividers that resize them.

use gpui::{
    AppContext, Context, CursorStyle, Div, DragMoveEvent, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, relative,
};
use serde::{Deserialize, Serialize};

use super::Workspace;
use super::files::DraggedEntry;
use super::resize::NoPreview;
use super::tabs::Pane;
use crate::theme::{self, color};

/// The weight of a child that has not been resized; a split's children share its
/// space in proportion to their weights.
const EVEN: u32 = 1000;
/// A pane is not made smaller than this along its split.
const MIN_PANE: f32 = 120.;
/// The width of a divider, which takes the drag.
const DIVIDER: f32 = 5.;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum Node {
    /// A pane, by its index in the workspace's panes.
    Pane(usize),
    /// Children side by side, or one above another when `vertical`, each with its
    /// weight.
    Split { vertical: bool, children: Vec<(Node, u32)> },
}

impl Node {
    /// The panes `0..count` side by side.
    pub fn row(count: usize) -> Node {
        if count <= 1 {
            return Node::Pane(0);
        }
        Node::Split { vertical: false, children: (0..count).map(|index| (Node::Pane(index), EVEN)).collect() }
    }

    fn panes(&self, out: &mut Vec<usize>) {
        match self {
            Node::Pane(index) => out.push(*index),
            Node::Split { children, .. } => children.iter().for_each(|(child, _)| child.panes(out)),
        }
    }

    /// Whether the leaves are the panes `0..count`, each once.
    pub fn fits(&self, count: usize) -> bool {
        let mut panes = Vec::new();
        self.panes(&mut panes);
        panes.sort_unstable();
        panes == (0..count).collect::<Vec<_>>()
    }

    /// Puts the pane `new` after `pane` (before it when `before`), beside it or below
    /// it: in `pane`'s split when that goes the same way, sharing `pane`'s room, else in
    /// a new split in its place.
    pub fn split(&mut self, pane: usize, new: usize, vertical: bool, before: bool) -> bool {
        match self {
            Node::Pane(index) if *index == pane => {
                let mut children = vec![(Node::Pane(pane), EVEN), (Node::Pane(new), EVEN)];
                if before {
                    children.reverse();
                }
                *self = Node::Split { vertical, children };
                true
            }
            Node::Pane(_) => false,
            Node::Split { vertical: direction, children } => {
                if *direction == vertical
                    && let Some(at) = children.iter().position(|(child, _)| *child == Node::Pane(pane))
                {
                    let half = (children[at].1 / 2).max(1);
                    children[at].1 = children[at].1.saturating_sub(half).max(1);
                    children.insert(if before { at } else { at + 1 }, (Node::Pane(new), half));
                    return true;
                }
                children.iter_mut().any(|(child, _)| child.split(pane, new, vertical, before))
            }
        }
    }

    /// Takes a pane away and numbers the panes after it one less; a split left with
    /// one child becomes that child.
    pub fn remove(&mut self, pane: usize) {
        match self {
            Node::Pane(index) => {
                if *index > pane {
                    *index -= 1;
                }
            }
            Node::Split { children, .. } => {
                children.retain(|(child, _)| *child != Node::Pane(pane));
                children.iter_mut().for_each(|(child, _)| child.remove(pane));
                if children.len() == 1 {
                    *self = children.pop().expect("one child").0;
                }
            }
        }
    }

    fn first(&self) -> usize {
        match self {
            Node::Pane(index) => *index,
            Node::Split { children, .. } => children[0].0.first(),
        }
    }

    fn last(&self) -> usize {
        match self {
            Node::Pane(index) => *index,
            Node::Split { children, .. } => children[children.len() - 1].0.last(),
        }
    }

    /// The pane nearest to `pane` in its split: the closest of the child before it,
    /// else of the child after it.
    pub fn neighbour(&self, pane: usize) -> Option<usize> {
        let Node::Split { children, .. } = self else {
            return None;
        };
        if let Some(at) = children.iter().position(|(child, _)| *child == Node::Pane(pane)) {
            return match at {
                0 => children.get(1).map(|(child, _)| child.first()),
                _ => Some(children[at - 1].0.last()),
            };
        }
        children.iter().find_map(|(child, _)| child.neighbour(pane))
    }

    fn node_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        match path.split_first() {
            None => Some(self),
            Some((first, rest)) => match self {
                Node::Split { children, .. } => children.get_mut(*first)?.0.node_mut(rest),
                Node::Pane(_) => None,
            },
        }
    }
}

/// A divider being dragged: the split it is in, by the child indices that lead to
/// it, and the child before it.
pub(super) struct DraggedDivider {
    path: Vec<usize>,
    index: usize,
}

fn divider(vertical: bool, path: Vec<usize>, index: usize) -> impl IntoElement {
    let id = SharedString::from(format!("divider-{path:?}-{index}"));
    let line = div().bg(color(theme::BORDER)).when(vertical, |line| line.h(px(1.)).w_full()).when(!vertical, |line| line.w(px(1.)).h_full());
    div()
        .id(id)
        .flex_none()
        .flex()
        .justify_center()
        .items_center()
        .bg(color(theme::BACKGROUND))
        .when(vertical, |strip| strip.flex_col().h(px(DIVIDER)).w_full().cursor(CursorStyle::ResizeUpDown))
        .when(!vertical, |strip| strip.flex_row().w(px(DIVIDER)).h_full().cursor(CursorStyle::ResizeLeftRight))
        .child(line)
        .on_drag(DraggedDivider { path, index }, |_, _, _, cx| cx.new(|_| NoPreview))
}

impl Workspace {
    /// Opens a pane right of the focused one, or below it, showing the same note.
    pub(super) fn split_pane(&mut self, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.active_note().map(|note| note.path.clone());
        let tab = self.make_tab(window, cx);
        let id = tab.id;
        let new = self.panes.len();
        self.panes.push(Pane { tabs: vec![tab], active: 0 });
        self.pane_tree.split(self.pane, new, vertical, false);
        self.pane = new;
        if let Some(path) = path {
            self.load(id, path, false, cx);
        }
        self.refocus = true;
        cx.notify();
    }

    /// Takes away a pane that is not the last; the focus goes to its neighbour when it
    /// had it.
    pub(super) fn remove_pane(&mut self, index: usize) {
        let neighbour = self.pane_tree.neighbour(index).unwrap_or(0);
        self.panes.remove(index);
        self.pane_tree.remove(index);
        let renumber = |pane: usize| if pane > index { pane - 1 } else { pane };
        self.pane = if self.pane == index { renumber(neighbour) } else { renumber(self.pane) };
        self.pane = self.pane.min(self.panes.len() - 1);
    }

    /// Moves a divider to the pointer, keeping both panes beside it usable.
    fn drag_divider(&mut self, path: &[usize], event: &DragMoveEvent<DraggedDivider>, cx: &mut Context<Self>) {
        let (dragged, index) = {
            let drag = event.drag(cx);
            (drag.path.clone(), drag.index)
        };
        if dragged != path {
            return;
        }
        let Some(Node::Split { vertical, children }) = self.pane_tree.node_mut(path) else {
            return;
        };
        if index + 1 >= children.len() {
            return;
        }
        let bounds = event.bounds;
        let position = event.event.position;
        let (start, size, at) = if *vertical {
            (bounds.top(), bounds.size.height, position.y)
        } else {
            (bounds.left(), bounds.size.width, position.x)
        };
        // The room the children share, without the dividers between them.
        let room = f32::from(size) - DIVIDER * (children.len() - 1) as f32;
        if room <= 0. {
            return;
        }
        let total: u32 = children.iter().map(|(_, weight)| weight).sum();
        let per_pixel = total as f32 / room;
        let before: u32 = children[..index].iter().map(|(_, weight)| weight).sum();
        let pair = children[index].1 + children[index + 1].1;
        let least = (MIN_PANE * per_pixel).ceil() as u32;
        if pair < 2 * least {
            return;
        }
        let offset = f32::from(at - start) - DIVIDER * index as f32 - DIVIDER / 2.;
        let wanted = (offset * per_pixel).round() as i64 - before as i64;
        let first = (wanted.max(least as i64) as u32).min(pair - least);
        children[index].1 = first;
        children[index + 1].1 = pair - first;
        cx.notify();
    }

    /// The element of a node of the pane tree, to be sized by its parent.
    pub(super) fn render_node(&self, node: &Node, path: Vec<usize>, cx: &mut Context<Self>) -> Div {
        match node {
            Node::Pane(index) => match self.panes.get(*index) {
                Some(pane) => self.render_pane(*index, pane, cx),
                None => div(),
            },
            Node::Split { vertical, children } => {
                let vertical = *vertical;
                let own = path.clone();
                let mut split = div()
                    .flex()
                    .when(vertical, |split| split.flex_col())
                    .when(!vertical, |split| split.flex_row())
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedDivider>, _, cx| this.drag_divider(&own, event, cx)));
                for (index, (child, weight)) in children.iter().enumerate() {
                    if index > 0 {
                        split = split.child(divider(vertical, path.clone(), index - 1));
                    }
                    let mut child_path = path.clone();
                    child_path.push(index);
                    let mut element = self.render_node(child, child_path, cx).flex_basis(px(0.)).min_w(px(0.)).min_h(px(0.));
                    element.style().flex_grow = Some(*weight as f32);
                    element.style().flex_shrink = Some(1.);
                    split = split.child(element);
                }
                split
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_removes_panes() {
        let mut tree = Node::Pane(0);
        assert!(tree.split(0, 1, false, false));
        assert!(tree.split(1, 2, true, false));
        assert_eq!(
            tree,
            Node::Split {
                vertical: false,
                children: vec![
                    (Node::Pane(0), EVEN),
                    (Node::Split { vertical: true, children: vec![(Node::Pane(1), EVEN), (Node::Pane(2), EVEN)] }, EVEN)
                ]
            }
        );
        assert!(tree.fits(3));
        // A split the same way shares the pane's room.
        assert!(tree.split(0, 3, false, false));
        assert_eq!(tree.neighbour(2), Some(1));
        assert_eq!(tree.neighbour(0), Some(3));
        tree.remove(2);
        assert_eq!(tree, Node::Split { vertical: false, children: vec![(Node::Pane(0), 500), (Node::Pane(2), 500), (Node::Pane(1), EVEN)] });
        tree.remove(0);
        tree.remove(0);
        assert_eq!(tree, Node::Pane(0));
        assert!(!Node::row(2).fits(3));
        // Before the pane, on its left.
        let mut tree = Node::Pane(0);
        tree.split(0, 1, false, true);
        assert_eq!(tree, Node::Split { vertical: false, children: vec![(Node::Pane(1), EVEN), (Node::Pane(0), EVEN)] });
    }
}

/// Where over a pane a dragged tab is dropped: on a side, to split the pane there, or
/// in the middle, to join it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
    Top,
    Bottom,
    Middle,
}

/// A tab being dragged to another place.
#[derive(Clone)]
pub(super) struct DraggedTab {
    pub id: usize,
    pub title: String,
}

impl Workspace {
    fn pane_of(&self, id: usize) -> Option<usize> {
        self.panes.iter().position(|pane| pane.tabs.iter().any(|tab| tab.id == id))
    }

    /// Takes a tab out of its pane, which may be left empty.
    fn take_tab(&mut self, pane: usize, index: usize) -> super::tabs::Tab {
        let pane = &mut self.panes[pane];
        let tab = pane.tabs.remove(index);
        if index < pane.active || pane.active >= pane.tabs.len() {
            pane.active = pane.active.saturating_sub(1);
        }
        tab
    }

    /// Makes a tab the one shown and focused.
    pub(super) fn show_tab(&mut self, id: usize) {
        if let Some(pane) = self.pane_of(id) {
            self.pane = pane;
            self.panes[pane].active = self.panes[pane].tabs.iter().position(|tab| tab.id == id).unwrap_or(0);
        }
    }

    /// Moves a tab into a pane, before the tab at `at` or after the others; the pane
    /// it leaves goes when it is left empty.
    pub(super) fn move_tab(&mut self, id: usize, to: usize, at: Option<usize>, cx: &mut Context<Self>) {
        let Some(from) = self.pane_of(id) else {
            return;
        };
        if to >= self.panes.len() {
            return;
        }
        let index = self.panes[from].tabs.iter().position(|tab| tab.id == id).expect("found above");
        let tab = self.take_tab(from, index);
        let mut at = at.unwrap_or(usize::MAX);
        if from == to && at > index && at != usize::MAX {
            at -= 1;
        }
        let pane = &mut self.panes[to];
        let at = at.min(pane.tabs.len());
        pane.tabs.insert(at, tab);
        pane.active = at;
        self.pane = to;
        if self.panes[from].tabs.is_empty() {
            self.remove_pane(from);
        }
        self.refocus = true;
        cx.notify();
    }

    /// Puts a tab in a new pane on one side of `target`; the pane it leaves goes when
    /// it is left empty.
    pub(super) fn split_with_tab(&mut self, id: usize, target: usize, side: Side, cx: &mut Context<Self>) {
        let (vertical, before) = match side {
            Side::Left => (false, true),
            Side::Right => (false, false),
            Side::Top => (true, true),
            Side::Bottom => (true, false),
            Side::Middle => return self.move_tab(id, target, None, cx),
        };
        let Some(from) = self.pane_of(id) else {
            return;
        };
        if target >= self.panes.len() || (from == target && self.panes[from].tabs.len() == 1) {
            return;
        }
        let index = self.panes[from].tabs.iter().position(|tab| tab.id == id).expect("found above");
        let tab = self.take_tab(from, index);
        let new = self.panes.len();
        self.panes.push(Pane { tabs: vec![tab], active: 0 });
        self.pane_tree.split(target, new, vertical, before);
        self.pane = new;
        if self.panes[from].tabs.is_empty() {
            self.remove_pane(from);
        }
        self.refocus = true;
        cx.notify();
    }

    /// Opens a file dragged from the file tree in a new pane on one side of `target`,
    /// or, in the middle, in a tab of its own in `target`.
    fn split_with_entry(&mut self, entry: &DraggedEntry, target: usize, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        if !self.is_file(&path) || !(path.ends_with(".md") || super::viewable(&path)) || target >= self.panes.len() {
            self.status = Some(format!("{} cannot be opened in a pane.", entry.name));
            cx.notify();
            return;
        }
        let (vertical, before) = match side {
            Side::Left => (false, true),
            Side::Right => (false, false),
            Side::Top => (true, true),
            Side::Bottom => (true, false),
            Side::Middle => {
                self.pane = target;
                return self.open(path, super::tabs::OpenIn::OwnTab, window, cx);
            }
        };
        let tab = self.make_tab(window, cx);
        let id = tab.id;
        let new = self.panes.len();
        self.panes.push(Pane { tabs: vec![tab], active: 0 });
        self.pane_tree.split(target, new, vertical, before);
        self.pane = new;
        self.refocus = true;
        self.load(id, path, true, cx);
        cx.notify();
    }

    /// The places over a pane's note to drop a dragged tab or file on, lit while it is
    /// over them.
    pub(super) fn drop_zones(&self, pane: usize, cx: &mut Context<Self>) -> Vec<impl IntoElement + use<>> {
        [Side::Left, Side::Right, Side::Top, Side::Bottom, Side::Middle]
            .into_iter()
            .map(|side| {
                let zone = div().absolute();
                let zone = match side {
                    Side::Left => zone.left_0().top_0().bottom_0().w(relative(0.25)),
                    Side::Right => zone.right_0().top_0().bottom_0().w(relative(0.25)),
                    Side::Top => zone.top_0().left(relative(0.25)).right(relative(0.25)).h(relative(0.25)),
                    Side::Bottom => zone.bottom_0().left(relative(0.25)).right(relative(0.25)).h(relative(0.25)),
                    Side::Middle => zone.top(relative(0.25)).bottom(relative(0.25)).left(relative(0.25)).right(relative(0.25)),
                };
                zone.drag_over::<DraggedTab>(|style, _, _, _| style.bg(theme::faded(theme::ACCENT, 0x30)))
                    .drag_over::<DraggedEntry>(|style, _, _, _| style.bg(theme::faded(theme::ACCENT, 0x30)))
                    .on_drop(cx.listener(move |this, tab: &DraggedTab, _, cx| this.split_with_tab(tab.id, pane, side, cx)))
                    .on_drop(cx.listener(move |this, entry: &DraggedEntry, window, cx| {
                        this.split_with_entry(entry, pane, side, window, cx)
                    }))
            })
            .collect()
    }
}
