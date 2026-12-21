//! The graph view: notes as circles, links as lines, laid out by a
//! force simulation in the background. The whole vault's graph opens over the notes;
//! the open note's neighbourhood shows in the right sidebar.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, FocusHandle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, ScrollEvent, TextRun, Window, canvas, deferred, div, fill, point, prelude::*, px,
};

use super::links::with_extension;
use super::tabs::OpenIn;
use super::{Workspace, parent, resolve_in};
use crate::theme::{self, color, text_font};
use crate::ui::text_input::Cancel;

/// Notes and the links between them.
#[derive(Default)]
pub(super) struct GraphData {
    pub paths: Vec<String>,
    pub edges: Vec<(usize, usize)>,
}

/// A graph laid out and how it is looked at.
pub(super) struct GraphView {
    data: Rc<GraphData>,
    /// Where each note sits, in layout units around the origin.
    positions: Rc<Vec<(f32, f32)>>,
    degree: Rc<Vec<usize>>,
    /// The note the graph is about, for a local graph.
    center: Option<String>,
    /// The cache version the graph was made from.
    pub version: u64,
    zoom: f32,
    offset: Point<Pixels>,
    hovered: Option<usize>,
    /// Where a drag that pans the view was last.
    dragging: Option<Point<Pixels>>,
    /// Where the graph was last painted, to turn mouse positions into nodes.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pub focus_handle: Option<FocusHandle>,
    /// Whether the keyboard should move to the graph, once it shows.
    pub needs_focus: bool,
}

/// Places nodes so that linked ones are near and others apart (Fruchterman and
/// Reingold's forces, with a pull to the middle so separate parts stay in view).
pub(super) fn layout(count: usize, edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    if count == 0 {
        return Vec::new();
    }
    // Start on a spiral, so the result is the same every time.
    let mut positions: Vec<(f32, f32)> = (0..count)
        .map(|index| {
            let angle = index as f32 * 2.399_963;
            let radius = 10. * (index as f32 + 1.).sqrt();
            (radius * angle.cos(), radius * angle.sin())
        })
        .collect();
    let k = 30.0_f32;
    // Fewer rounds for large vaults, whose pairs are many.
    let iterations = (200_000_000 / (count * count).max(1)).clamp(20, 300);
    let mut temperature = 10. * (count as f32).sqrt();
    let mut moves = vec![(0.0_f32, 0.0_f32); count];
    for _ in 0..iterations {
        moves.iter_mut().for_each(|delta| *delta = (0., 0.));
        for a in 0..count {
            for b in a + 1..count {
                let (dx, dy) = (positions[a].0 - positions[b].0, positions[a].1 - positions[b].1);
                let distance = (dx * dx + dy * dy).sqrt().max(0.01);
                let force = k * k / distance;
                let (fx, fy) = (dx / distance * force, dy / distance * force);
                moves[a].0 += fx;
                moves[a].1 += fy;
                moves[b].0 -= fx;
                moves[b].1 -= fy;
            }
        }
        for &(a, b) in edges {
            let (dx, dy) = (positions[a].0 - positions[b].0, positions[a].1 - positions[b].1);
            let distance = (dx * dx + dy * dy).sqrt().max(0.01);
            let force = distance * distance / k;
            let (fx, fy) = (dx / distance * force, dy / distance * force);
            moves[a].0 -= fx;
            moves[a].1 -= fy;
            moves[b].0 += fx;
            moves[b].1 += fy;
        }
        for (position, delta) in positions.iter_mut().zip(&moves) {
            // Strong enough that notes without links stay near the rest.
            let gravity = 0.3;
            let (dx, dy) = (delta.0 - position.0 * gravity, delta.1 - position.1 * gravity);
            let length = (dx * dx + dy * dy).sqrt().max(0.01);
            let step = length.min(temperature);
            position.0 += dx / length * step;
            position.1 += dy / length * step;
        }
        temperature = (temperature * 0.97).max(0.5);
    }
    fit(&mut positions);
    positions
}

/// How far from the middle the layout reaches once fitted.
const EXTENT: f32 = 260.;

/// Centres the layout and scales it to reach `EXTENT`, so it fills the view at zoom 1
/// however far the simulation spread it.
fn fit(positions: &mut [(f32, f32)]) {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in positions.iter() {
        (min_x, min_y, max_x, max_y) = (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y));
    }
    let (middle_x, middle_y) = ((min_x + max_x) / 2., (min_y + max_y) / 2.);
    let reach = ((max_x - min_x).max(max_y - min_y) / 2.).max(1.);
    let scale = (EXTENT / reach).min(3.);
    for position in positions.iter_mut() {
        *position = ((position.0 - middle_x) * scale, (position.1 - middle_y) * scale);
    }
}

impl GraphView {
    fn new(data: GraphData, center: Option<String>, version: u64, positions: Vec<(f32, f32)>, cx: &mut Context<Workspace>) -> Self {
        let mut degree = vec![0; data.paths.len()];
        for &(a, b) in &data.edges {
            degree[a] += 1;
            degree[b] += 1;
        }
        let focus_handle = center.is_none().then(|| cx.focus_handle());
        // The local graph shows in a narrow sidebar.
        let zoom = if center.is_some() { 0.45 } else { 1. };
        GraphView {
            data: Rc::new(data),
            positions: Rc::new(positions),
            degree: Rc::new(degree),
            center,
            version,
            zoom,
            offset: point(px(0.), px(0.)),
            hovered: None,
            dragging: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
            needs_focus: focus_handle.is_some(),
            focus_handle,
        }
    }

    fn screen(&self, index: usize, bounds: Bounds<Pixels>) -> Point<Pixels> {
        let (x, y) = self.positions[index];
        bounds.center() + self.offset + point(px(x * self.zoom), px(y * self.zoom))
    }

    fn radius(&self, index: usize) -> f32 {
        (3. + (self.degree[index] as f32).sqrt() * 1.6) * self.zoom.sqrt()
    }

    fn node_at(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.bounds.get();
        (0..self.positions.len())
            .map(|index| {
                let center = self.screen(index, bounds);
                let (dx, dy) = (f32::from(center.x - position.x), f32::from(center.y - position.y));
                (index, (dx * dx + dy * dy).sqrt() - self.radius(index))
            })
            .filter(|(_, distance)| *distance < 5.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }
}

impl Workspace {
    /// The notes and links of the vault, or of the notes within one link of `center`.
    fn graph_data(&self, center: Option<&str>) -> GraphData {
        let mut paths: Vec<String> = self.cache.notes.keys().cloned().collect();
        paths.sort();
        let index: HashMap<&str, usize> = paths.iter().enumerate().map(|(index, path)| (path.as_str(), index)).collect();
        let mut edges = HashSet::new();
        for (from, path) in paths.iter().enumerate() {
            let Some(note) = self.cache.notes.get(path) else {
                continue;
            };
            for span in note.links.iter() {
                let target = resolve_in(&self.index, parent(path), &with_extension(&span.target), span.wiki);
                if let Some(&to) = index.get(target.as_str())
                    && to != from
                {
                    edges.insert((from.min(to), from.max(to)));
                }
            }
        }
        let mut edges: Vec<(usize, usize)> = edges.into_iter().collect();
        edges.sort_unstable();
        let Some(center) = center.and_then(|center| index.get(center).copied()) else {
            return if center.is_some() { GraphData::default() } else { GraphData { paths, edges } };
        };
        // The local graph: the note and its neighbours, renumbered.
        let mut keep: Vec<usize> = vec![center];
        for &(a, b) in &edges {
            if a == center && !keep.contains(&b) {
                keep.push(b);
            } else if b == center && !keep.contains(&a) {
                keep.push(a);
            }
        }
        let renumber: HashMap<usize, usize> = keep.iter().enumerate().map(|(new, old)| (*old, new)).collect();
        let local_edges = edges
            .iter()
            .filter_map(|(a, b)| Some((*renumber.get(a)?, *renumber.get(b)?)))
            .collect();
        GraphData { paths: keep.into_iter().map(|old| paths[old].clone()).collect(), edges: local_edges }
    }

    /// Lays out a graph in the background and shows it when done.
    fn build_graph(&mut self, local: Option<String>, cx: &mut Context<Self>) {
        let data = self.graph_data(local.as_deref());
        let version = self.cache.version;
        let (count, edges) = (data.paths.len(), data.edges.clone());
        let task = cx.background_executor().spawn(async move { layout(count, &edges) });
        cx.spawn(async move |this, cx| {
            let positions = task.await;
            this.update(cx, |this, cx| {
                let view = GraphView::new(data, local.clone(), version, positions, cx);
                match local {
                    Some(_) => this.local_graph = Some(view),
                    None => this.graph = Some(view),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn open_graph(&mut self, cx: &mut Context<Self>) {
        self.build_graph(None, cx);
    }

    pub(super) fn close_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.graph = None;
        self.restore_focus(window, cx);
        cx.notify();
    }

    /// Keeps the local graph about the open note and up to date.
    pub(super) fn update_local_graph(&mut self, cx: &mut Context<Self>) {
        let center = self.active_note().map(|note| note.path.clone());
        let fresh = self
            .local_graph
            .as_ref()
            .is_some_and(|graph| graph.center == center && graph.version == self.cache.version);
        if !fresh && let Some(center) = center {
            // Mark it fresh now, so a layout is asked for once per change.
            if let Some(graph) = self.local_graph.as_mut() {
                graph.center = Some(center.clone());
                graph.version = self.cache.version;
            }
            self.build_graph(Some(center), cx);
        }
    }

    fn graph_mut(&mut self, local: bool) -> Option<&mut GraphView> {
        if local { self.local_graph.as_mut() } else { self.graph.as_mut() }
    }

    /// The graph's drawing and its mouse handling.
    pub(super) fn render_graph_canvas(&self, local: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = (if local { self.local_graph.as_ref() } else { self.graph.as_ref() }) else {
            return div().p(px(12.)).text_size(px(12.)).text_color(color(theme::MUTED)).child("Laying out...").into_any_element();
        };
        let data = view.data.clone();
        let positions = view.positions.clone();
        let degree = view.degree.clone();
        let (zoom, offset, hovered, bounds_cell) = (view.zoom, view.offset, view.hovered, view.bounds.clone());
        let center = view.center.as_ref().and_then(|center| data.paths.iter().position(|path| path == center));
        let active = self.active_note().map(|note| note.path.clone());
        let drawing = canvas(
            move |bounds, _, _| bounds_cell.set(bounds),
            move |bounds, _, window, cx| {
                let at = |index: usize| {
                    let (x, y) = positions[index];
                    bounds.center() + offset + point(px(x * zoom), px(y * zoom))
                };
                let radius = |index: usize| (3. + (degree[index] as f32).sqrt() * 1.6) * zoom.sqrt();
                let near = |index: usize| {
                    hovered.is_some_and(|hovered| {
                        hovered == index || data.edges.iter().any(|&(a, b)| (a == hovered && b == index) || (b == hovered && a == index))
                    })
                };
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let mut plain = PathBuilder::stroke(px(1.));
                    let mut lit = PathBuilder::stroke(px(1.5));
                    for &(a, b) in &data.edges {
                        let builder = if hovered.is_some_and(|hovered| hovered == a || hovered == b) { &mut lit } else { &mut plain };
                        builder.move_to(at(a));
                        builder.line_to(at(b));
                    }
                    if let Ok(path) = plain.build() {
                        window.paint_path(path, color(theme::BORDER));
                    }
                    if let Ok(path) = lit.build() {
                        window.paint_path(path, color(theme::LINK));
                    }
                    for index in 0..data.paths.len() {
                        let r = radius(index);
                        let middle = at(index);
                        let node: Hsla = if Some(index) == hovered || Some(index) == center {
                            color(theme::LINK)
                        } else if active.as_deref() == Some(data.paths[index].as_str()) {
                            color(theme::ACCENT)
                        } else if hovered.is_some() && !near(index) {
                            color(theme::BORDER)
                        } else {
                            color(theme::MUTED)
                        };
                        let square = Bounds::from_corners(middle - point(px(r), px(r)), middle + point(px(r), px(r)));
                        window.paint_quad(fill(square, node).corner_radii(px(r)));
                    }
                    for index in 0..data.paths.len() {
                        let show = zoom >= 0.7 || near(index) || Some(index) == center || data.paths.len() <= 40;
                        if !show {
                            continue;
                        }
                        let path = &data.paths[index];
                        let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md").to_string();
                        let text_color = if hovered.is_some() && !near(index) { theme::BORDER } else { theme::TEXT };
                        let run = TextRun {
                            len: name.len(),
                            font: text_font(),
                            color: color(text_color),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(name.into(), px(11.), &[run], None);
                        let middle = at(index);
                        let origin = point(middle.x - shaped.width / 2., middle.y + px(radius(index) + 2.));
                        let _ = shaped.paint(origin, px(14.), gpui::TextAlign::Left, None, window, cx);
                    }
                });
            },
        )
        .size_full();
        div()
            .id(if local { "local-graph" } else { "graph" })
            .size_full()
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(view) = this.graph_mut(local) else {
                    return;
                };
                if let Some(last) = view.dragging {
                    view.offset = view.offset + (event.position - last);
                    view.dragging = Some(event.position);
                    cx.notify();
                    return;
                }
                let hovered = view.node_at(event.position);
                if hovered != view.hovered {
                    view.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, _| {
                if let Some(view) = this.graph_mut(local)
                    && view.node_at(event.position).is_none()
                {
                    view.dragging = Some(event.position);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, _| {
                if let Some(view) = this.graph_mut(local) {
                    view.dragging = None;
                }
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                if let Some(view) = this.graph_mut(local) {
                    let delta = f32::from(event.delta.pixel_delta(px(20.)).y);
                    view.zoom = (view.zoom * 1.0015_f32.powf(delta)).clamp(0.1, 8.);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let Some(view) = this.graph_mut(local) else {
                    return;
                };
                let Some(index) = view.node_at(event.position()) else {
                    return;
                };
                let path = view.data.paths[index].clone();
                if !local {
                    this.close_graph(window, cx);
                }
                let open_in = if event.modifiers().secondary(cx) { OpenIn::NewTab } else { OpenIn::Current };
                this.open(path, open_in, window, cx);
            }))
            .child(drawing)
            .into_any_element()
    }

    /// The whole vault's graph, over the notes.
    pub(super) fn render_graph(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.graph.as_ref()?;
        let count = view.data.paths.len();
        let links = view.data.edges.len();
        let mut overlay = div()
            .id("graph-overlay")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(color(theme::BACKGROUND))
            .key_context("Dialog")
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_graph(window, cx)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .text_size(px(13.))
                    .child(format!("Graph: {count} notes, {links} links. Drag to move, scroll to zoom, click a note to open it."))
                    .child(
                        div()
                            .id("graph-close")
                            .px(px(8.))
                            .cursor_pointer()
                            .text_color(color(theme::MUTED))
                            .hover(|style| style.text_color(color(theme::TEXT)))
                            .child("Close \u{2715}")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_graph(window, cx))),
                    ),
            )
            .child(div().flex_1().min_h(px(0.)).child(self.render_graph_canvas(false, cx)));
        if let Some(focus) = &view.focus_handle {
            overlay = overlay.track_focus(focus);
        }
        Some(deferred(overlay).with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distance(positions: &[(f32, f32)], a: usize, b: usize) -> f32 {
        ((positions[a].0 - positions[b].0).powi(2) + (positions[a].1 - positions[b].1).powi(2)).sqrt()
    }

    #[test]
    fn linked_notes_end_up_closer_than_others() {
        // Two triangles joined by one link.
        let edges = [(0, 1), (1, 2), (0, 2), (3, 4), (4, 5), (3, 5), (2, 3)];
        let positions = layout(6, &edges);
        assert!(positions.iter().all(|(x, y)| x.is_finite() && y.is_finite()));
        assert!(distance(&positions, 0, 1) < distance(&positions, 0, 5));
        assert!(distance(&positions, 3, 4) < distance(&positions, 1, 4));
        assert_eq!(layout(0, &[]), Vec::<(f32, f32)>::new());
        assert_eq!(layout(1, &[]).len(), 1);
        let reach = positions.iter().map(|(x, y)| x.abs().max(y.abs())).fold(0., f32::max);
        assert!(reach <= EXTENT + 1.);
    }
}
