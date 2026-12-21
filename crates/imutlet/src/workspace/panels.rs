//! The right sidebar's panels: the active note's backlinks (and the
//! notes that name it without a link), its outgoing links, its outline, and the
//! vault's tags.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{AnyElement, ClickEvent, Context, HighlightStyle, StyledText, Window, div, prelude::*, px};
use imutlet_markdown::{headings, links};

use super::links::with_extension;
use super::search::{LineMatch, line_match, search};
use super::tabs::OpenIn;
use super::{SidebarMode, Workspace, parent};
use crate::theme::{self, color, color_alpha};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Backlinks,
    Links,
    Outline,
    Tags,
    Graph,
}

/// The backlinks of a note, kept until the notes change.
pub(super) struct Backlinks {
    path: String,
    version: u64,
    linked: Vec<Backlink>,
    mentioned: Vec<Backlink>,
}

/// A note that links to the active one, with the lines that do.
pub(super) struct Backlink {
    path: String,
    lines: Vec<LineMatch>,
}

/// The notes that link to `target`, and those that only name it, by path.
fn backlinks_of(workspace: &Workspace, target: &str) -> Backlinks {
    let mut linked = Vec::new();
    for (path, note) in &workspace.cache.notes {
        if path == target {
            continue;
        }
        let text = &note.text;
        let mut lines: Vec<LineMatch> = Vec::new();
        let mut line_ranges: Vec<(Range<usize>, Vec<Range<usize>>)> = Vec::new();
        for span in note.links.iter() {
            if workspace.resolve(parent(path), &with_extension(&span.target), span.wiki) != target {
                continue;
            }
            let start = text[..span.range.start].rfind('\n').map_or(0, |found| found + 1);
            match line_ranges.last_mut() {
                Some((line, ranges)) if line.start == start => ranges.push(span.range.clone()),
                _ => {
                    let end = text[span.range.start..].find('\n').map_or(text.len(), |found| span.range.start + found);
                    line_ranges.push((start..end, vec![span.range.clone()]));
                }
            }
        }
        for (line, ranges) in line_ranges {
            lines.push(line_match(text, line, &ranges));
        }
        if !lines.is_empty() {
            linked.push(Backlink { path: path.clone(), lines });
        }
    }
    linked.sort_by(|a, b| a.path.cmp(&b.path));
    let name = target.rsplit('/').next().unwrap_or(target).trim_end_matches(".md");
    let mentioned = search(&workspace.cache.searchable(), &format!("\"{name}\""))
        .into_iter()
        .filter(|found| found.path != target && !linked.iter().any(|backlink| backlink.path == found.path))
        .map(|found| Backlink { path: found.path, lines: found.lines })
        .collect();
    Backlinks { path: target.to_string(), version: workspace.cache.version, linked, mentioned }
}

impl Workspace {
    fn panel_heading(&self, text: String) -> AnyElement {
        div()
            .px(px(12.))
            .pt(px(10.))
            .pb(px(4.))
            .text_size(px(11.))
            .text_color(color(theme::MUTED))
            .child(text)
            .into_any_element()
    }

    fn note_row(&self, id: (&'static str, usize), path: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".md").to_string();
        let path = path.to_string();
        div()
            .id(id)
            .px(px(12.))
            .py(px(3.))
            .text_size(px(13.))
            .cursor_pointer()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .hover(|style| style.bg(color(theme::SURFACE)))
            .child(name)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let open_in = if event.modifiers().secondary(cx) { OpenIn::NewTab } else { OpenIn::Current };
                this.open_at(path.clone(), None, open_in, window, cx);
            }))
            .into_any_element()
    }

    fn line_rows(&self, base: usize, path: &str, lines: &[LineMatch], cx: &mut Context<Self>) -> Vec<AnyElement> {
        lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let highlight = HighlightStyle {
                    background_color: Some(color_alpha(theme::HIGHLIGHT_BACKGROUND)),
                    color: Some(color(theme::TEXT)),
                    ..Default::default()
                };
                let highlights: Vec<(Range<usize>, HighlightStyle)> = line.ranges.iter().map(|range| (range.clone(), highlight)).collect();
                let path = path.to_string();
                let target = line.ranges.first().map(|range| line.offset + range.start..line.offset + range.end);
                div()
                    .id(("panel-line", base + index))
                    .ml(px(18.))
                    .mr(px(8.))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(3.))
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(StyledText::new(line.text.clone()).with_highlights(highlights))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let open_in = if event.modifiers().secondary(cx) { OpenIn::NewTab } else { OpenIn::Current };
                        this.open_at(path.clone(), target.clone(), open_in, window, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn render_backlinks(&mut self, path: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let fresh = self.backlinks.as_ref().is_some_and(|known| known.path == path && known.version == self.cache.version);
        if !fresh {
            self.backlinks = Some(Rc::new(backlinks_of(self, path)));
        }
        let Some(backlinks) = self.backlinks.clone() else {
            return Vec::new();
        };
        let (linked, mentioned) = (&backlinks.linked, &backlinks.mentioned);
        let mut rows = vec![self.panel_heading(format!("Linked mentions ({})", linked.len()))];
        for (index, backlink) in linked.iter().enumerate() {
            rows.push(self.note_row(("backlink", index), &backlink.path, cx));
            rows.extend(self.line_rows(index * 100, &backlink.path, &backlink.lines, cx));
        }
        rows.push(self.panel_heading(format!("Unlinked mentions ({})", mentioned.len())));
        for (index, mention) in mentioned.iter().enumerate() {
            rows.push(self.note_row(("mention", index), &mention.path, cx));
            rows.extend(self.line_rows(100_000 + index * 100, &mention.path, &mention.lines, cx));
        }
        rows
    }

    fn render_outgoing(&self, path: &str, text: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut targets: Vec<String> = Vec::new();
        for span in links(text) {
            let target = self.resolve(parent(path), &with_extension(&span.target), span.wiki);
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        let mut rows = vec![self.panel_heading(format!("Outgoing links ({})", targets.len()))];
        for (index, target) in targets.iter().enumerate() {
            let name = target.rsplit('/').next().unwrap_or(target);
            let exists = self.index.get(name).is_some_and(|paths| paths.contains(target));
            let row = self.note_row(("outgoing", index), target, cx);
            rows.push(if exists {
                row
            } else {
                div().text_color(color(theme::MUTED)).child(row).into_any_element()
            });
        }
        rows
    }

    fn render_outline(&self, tab_id: usize, text: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let found = headings(text);
        let top = found.iter().map(|heading| heading.level).min().unwrap_or(1);
        let mut rows = vec![self.panel_heading(format!("Outline ({})", found.len()))];
        for (index, heading) in found.into_iter().enumerate() {
            let offset = heading.offset;
            rows.push(
                div()
                    .id(("outline", index))
                    .pl(px(12. + (heading.level - top) as f32 * 14.))
                    .pr(px(8.))
                    .py(px(3.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(heading.text)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if let Some(tab) = this.tab(tab_id) {
                            let editor = tab.editor.clone();
                            editor.update(cx, |editor, cx| editor.select_range(offset..offset, cx));
                            this.restore_focus(window, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        rows
    }

    fn render_tags(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for note in self.cache.notes.values() {
            for tag in note.tags.iter() {
                *counts.entry(tag.clone()).or_default() += 1;
            }
        }
        let mut rows = vec![self.panel_heading(format!("Tags ({})", counts.len()))];
        for (index, (tag, count)) in counts.into_iter().enumerate() {
            rows.push(
                div()
                    .id(("tag", index))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px(px(12.))
                    .py(px(3.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(div().text_color(color(theme::TAG)).child(format!("#{tag}")))
                    .child(div().text_color(color(theme::MUTED)).child(count.to_string()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.search_for(&format!("tag:#{tag}"), window, cx)))
                    .into_any_element(),
            );
        }
        rows
    }

    pub(super) fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.right_sidebar = true;
        self.panel = panel;
        cx.notify();
    }

    /// Shows the search pane with a query, as for a tag.
    pub(super) fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let length = query.len();
        self.search_input.update(cx, |input, cx| input.set_text(query, length..length, cx));
        self.sidebar_mode = SidebarMode::Search;
        self.focus_search(window, cx);
        self.run_search(cx);
    }

    pub(super) fn render_panels(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self
            .active_tab()
            .filter(|tab| tab.note.is_some())
            .map(|tab| (tab.id, tab.path().unwrap_or_default().to_string(), tab.editor.read(cx).text().to_string()));
        let rows = match (self.panel, tab) {
            (Panel::Tags, _) => self.render_tags(cx),
            (_, None) => vec![self.panel_heading("No note is open.".into())],
            (Panel::Backlinks, Some((_, path, _))) => self.render_backlinks(&path, cx),
            (Panel::Links, Some((_, path, text))) => self.render_outgoing(&path, &text, cx),
            (Panel::Outline, Some((id, _, text))) => self.render_outline(id, &text, cx),
            (Panel::Graph, Some(_)) => {
                self.update_local_graph(cx);
                vec![div().h(px(420.)).child(self.render_graph_canvas(true, cx)).into_any_element()]
            }
        };
        let button = |id: &'static str, label: &'static str, panel: Panel, cx: &mut Context<Self>| {
            let active = self.panel == panel;
            div()
                .id(id)
                .px(px(7.))
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .text_color(color(if active { theme::TEXT } else { theme::MUTED }))
                .when(active, |style| style.bg(color(theme::BORDER)))
                .hover(|style| style.text_color(color(theme::TEXT)))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.panel = panel;
                    cx.notify();
                }))
        };
        div()
            .relative()
            .flex_none()
            .w(px(self.panel_width))
            .h_full()
            .flex()
            .flex_col()
            .bg(color(theme::PANEL))
            .border_l_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(2.))
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .child(button("panel-backlinks", "Backlinks", Panel::Backlinks, cx))
                    .child(button("panel-links", "Links", Panel::Links, cx))
                    .child(button("panel-outline", "Outline", Panel::Outline, cx))
                    .child(button("panel-tags", "Tags", Panel::Tags, cx))
                    .child(button("panel-graph", "Graph", Panel::Graph, cx)),
            )
            .child(div().id("panel-body").flex_1().overflow_y_scroll().pb(px(20.)).children(rows))
            .child(super::resize::edge_handle(super::resize::Edge::Right))
    }
}
