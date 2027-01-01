//! Laying out and painting the editor.
//!
//! Every source line is its own block, shaped with its own font size (headings are
//! larger, code is monospace), so it is shaped alone. Only the rows in view are
//! shaped; the height of every row shaped once is kept by a key of what decides it
//! (its text, kind, whether it is the cursor line, the wrap width), and the rest are
//! estimated, which is enough to place the rows in view and to size the scroll range.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Bounds, ContentMask, Context, Corners, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, Image, InspectorElementId, LayoutId, PathBuilder, Pixels, Point, ShapedLine, SharedString, StrikethroughStyle, Style as LayoutStyle, TextAlign, TextRun, UnderlineStyle, Window, WrappedLine, fill, point, px, relative, size};
use imutlet_highlight::Token;
use imutlet_markdown::{BULLET, CalloutKind, CalloutLine, DisplayLine, Drawing, DrawingKind, ImageSize, LineInfo, LineKind, ListLine, PropertyRow, Style, TASK_OPEN, display_line};

use super::embed::{EmbedLayout, layout_embed};
use super::table::{TableRow, callout_color};
use super::{Editor, EditorEvent, ImageState};
use crate::theme::{self, color, mono_font, text_font, token_color};

const PADDING_X: f32 = 40.;
const PADDING_Y: f32 = 28.;
/// The note's title above its text: its size against the text's, and the room below it.
const TITLE_SCALE: f32 = 1.9;
const TITLE_GAP: f32 = 18.;
const MAX_TEXT_WIDTH: f32 = 780.;
const BASE_SIZE: f32 = 16.;
const LINE_SPACING: f32 = 1.65;
const CODE_SIZE: f32 = 14.;
const CODE_INSET: f32 = 14.;
/// How far right of the list it is in each list level's markers sit, in ems of its text.
const LIST_STEP: f32 = 1.6;
/// Where the guide of a list level runs, right of where its markers start, in ems.
const LIST_GUIDE: f32 = 0.2;
const QUOTE_INDENT: f32 = 18.;
/// How wide a selected line break is drawn.
const NEWLINE_WIDTH: f32 = 7.;
const IMAGE_GAP: f32 = 8.;
const MAX_IMAGE_HEIGHT: f32 = 640.;
const NOTE_SIZE: f32 = 13.;

#[derive(Clone, Copy, Debug)]
pub(super) struct RowStyle {
    pub font_size: Pixels,
    pub line_height: Pixels,
    mono: bool,
    bold: bool,
    color: theme::Slot,
    pad_top: Pixels,
    pad_bottom: Pixels,
    code_background: bool,
    /// From the left edge of the text column to where the text starts.
    indent: Pixels,
}

/// A row's style at the text size chosen in the settings.
fn row_style(info: &LineInfo, active: bool) -> RowStyle {
    let style = unscaled_row_style(info, active);
    let scale = theme::text_scale();
    RowStyle {
        font_size: style.font_size * scale,
        line_height: style.line_height * scale,
        pad_top: style.pad_top * scale,
        pad_bottom: style.pad_bottom * scale,
        ..style
    }
}

fn unscaled_row_style(info: &LineInfo, active: bool) -> RowStyle {
    let base = RowStyle {
        font_size: px(BASE_SIZE),
        line_height: px(BASE_SIZE * LINE_SPACING),
        mono: false,
        bold: false,
        color: theme::TEXT,
        pad_top: px(0.),
        pad_bottom: px(0.),
        code_background: false,
        indent: px(info.quote_depth as f32 * QUOTE_INDENT),
    };
    let heading = |scale: f32, pad: f32| RowStyle {
        font_size: px(BASE_SIZE * scale),
        line_height: px(BASE_SIZE * scale * 1.4),
        bold: true,
        color: theme::HEADING,
        pad_top: px(pad),
        pad_bottom: px(4.),
        ..base
    };
    let code = RowStyle {
        font_size: px(CODE_SIZE),
        line_height: px(CODE_SIZE * 1.6),
        mono: true,
        code_background: true,
        indent: base.indent + px(CODE_INSET),
        ..base
    };
    match info.kind {
        LineKind::Heading(1) => heading(1.9, 18.),
        LineKind::Heading(2) => heading(1.55, 14.),
        LineKind::Heading(3) => heading(1.3, 10.),
        LineKind::Heading(4) => heading(1.15, 8.),
        LineKind::Heading(_) => heading(1.0, 6.),
        LineKind::Code => code,
        LineKind::FenceOpen | LineKind::FenceClose if active => code,
        // An inactive opening fence shows only the language, small; a closing one is a thin strip.
        LineKind::FenceOpen => RowStyle { font_size: px(11.), line_height: px(22.), ..code },
        LineKind::FenceClose => RowStyle { font_size: px(6.), line_height: px(8.), ..code },
        LineKind::Frontmatter if active => RowStyle { color: theme::MUTED, ..code },
        // Away from the cursor, front matter is a box of properties under a small label.
        LineKind::Frontmatter => match info.property_row {
            Some(PropertyRow::Open) => RowStyle { color: theme::MUTED, font_size: px(12.), line_height: px(26.), indent: base.indent + px(CODE_INSET), ..base },
            Some(PropertyRow::Close) => RowStyle { font_size: px(6.), line_height: px(10.), ..base },
            _ => RowStyle { indent: base.indent + px(CODE_INSET), ..base },
        },
        LineKind::Table | LineKind::TableDelimiter if active => {
            RowStyle { mono: true, font_size: px(CODE_SIZE), line_height: px(CODE_SIZE * 1.6), ..base }
        }
        LineKind::Table => RowStyle { font_size: px(15.), line_height: px(15. * 1.5), pad_top: px(5.), pad_bottom: px(5.), ..base },
        LineKind::TableDelimiter => RowStyle { font_size: px(15.), line_height: px(0.), ..base },
        _ if info.callout.is_some_and(|callout| callout.title) => RowStyle {
            color: callout_color(info.callout.map_or(CalloutKind::Note, |callout| callout.kind)),
            bold: true,
            pad_top: px(6.),
            ..base
        },
        LineKind::SetextUnderline if !active => RowStyle { font_size: px(4.), line_height: px(6.), ..base },
        _ => base,
    }
}

fn kind_code(kind: &LineKind) -> u8 {
    match kind {
        LineKind::Text => 0,
        LineKind::Heading(level) => 10 + level,
        LineKind::FenceOpen => 1,
        LineKind::FenceClose => 2,
        LineKind::Code => 3,
        LineKind::Rule => 4,
        LineKind::Table => 5,
        LineKind::TableDelimiter => 8,
        LineKind::Frontmatter => 6,
        LineKind::SetextUnderline => 7,
    }
}

pub(super) struct LineLayout {
    pub row: usize,
    pub active: bool,
    /// The vertical extent of the row's block, in window coordinates.
    pub top: Pixels,
    pub bottom: Pixels,
    pub text_origin: Point<Pixels>,
    pub style: RowStyle,
    pub display: DisplayLine,
    pub wrapped: WrappedLine,
    kind: LineKind,
    quote_depth: u8,
    callout: Option<CalloutLine>,
    /// Whether the row is folded, when it can fold and shows its arrow.
    fold: Option<bool>,
    /// How the row is drawn when it belongs to a table shown as a grid.
    table: Option<TableRow>,
    /// The left edge and width of the row's block: the text column, less the steps
    /// the tabs at its head shift it.
    left: Pixels,
    width: Pixels,
    /// Where the faint guides of the levels the row is indented in go: of its tabs,
    /// then of the lists it is in.
    guides: Vec<Pixels>,
    /// Where the bullet the row's marker is drawn as goes, from its text origin.
    bullet: Option<Point<Pixels>>,
    /// The language shown on an inactive opening fence.
    label: Option<ShapedLine>,
    /// The images the line embeds, under its text.
    images: Vec<(Bounds<Pixels>, Arc<Image>)>,
    /// Why an embedded image is not shown, where it would be.
    notes: Vec<(Point<Pixels>, ShapedLine)>,
    /// The notes the line embeds, under its text.
    embeds: Vec<EmbedLayout>,
}

impl LineLayout {
    pub fn line_height(&self) -> Pixels {
        self.style.line_height
    }

    fn text_height(&self) -> Pixels {
        self.wrapped.size(self.style.line_height).height
    }

    /// Where the caret for a display offset is drawn. An offset where the line wraps is
    /// both the end of one visual line and the start of the next; gpui gives the end,
    /// but a caret there belongs at the start of the next line, or moving down from
    /// it would find the same offset again.
    fn caret_position(&self, index: usize) -> Option<Point<Pixels>> {
        let height = self.line_height();
        let position = self.wrapped.position_for_index(index, height)?;
        let next = self.display.text[index..].chars().next().map(|c| index + c.len_utf8());
        match next.and_then(|next| self.wrapped.position_for_index(next, height)) {
            Some(after) if after.y > position.y => Some(point(px(0.), after.y)),
            _ => Some(position),
        }
    }
}

pub(super) struct Layout {
    /// The version of the text it was made from: it says nothing about another.
    pub version: u64,
    pub bounds: Bounds<Pixels>,
    pub lines: Vec<LineLayout>,
    pub selection: Vec<Bounds<Pixels>>,
    pub marks: Vec<Bounds<Pixels>>,
    pub cursor: Option<Bounds<Pixels>>,
    /// The note's title above its first line: its shape, where it starts and its line
    /// height.
    pub title: Option<(ShapedLine, Point<Pixels>, Pixels)>,
}

/// What lies under a point of the editor.
pub(super) struct Hit {
    pub offset: usize,
    /// The source range of a task box drawn as a glyph, when the point is on it.
    pub task: Option<Range<usize>>,
    pub link: Option<(String, bool)>,
}

/// What stands for inline math drawn as a picture: narrow no-break spaces, as many
/// as make it as wide as the picture.
const MATH_SPACE: char = '\u{202f}';
const MATH_SPACES_MAX: usize = 400;
static MATH_SPACES: std::sync::LazyLock<&'static str> =
    std::sync::LazyLock::new(|| Box::leak(MATH_SPACE.to_string().repeat(MATH_SPACES_MAX).into_boxed_str()));

/// What a picture is drawn from.
enum Job {
    Mermaid(String),
    Math { tex: String, display: bool, size: f32 },
}

impl Editor {
    fn row_key(&self, row: usize, active: bool, width: Pixels) -> u64 {
        let info = &self.analysis.lines[row];
        let mut hasher = DefaultHasher::new();
        self.document.buffer().line(row).hash(&mut hasher);
        (active, kind_code(&info.kind), info.quote_depth, info.images.len(), info.list, info.indent).hash(&mut hasher);
        // Lines alike in text can differ in the syntax drawn around them.
        (info.property_row, info.spans.len(), info.hidden.len(), info.replacements.len()).hash(&mut hasher);
        f32::from(width).to_bits().hash(&mut hasher);
        theme::text_scale().to_bits().hash(&mut hasher);
        match self.drawing_at(row) {
            Some(ImageState::Ready { width, height, .. }) => (1u8, width.to_bits(), height.to_bits()).hash(&mut hasher),
            Some(ImageState::Failed(reason)) => (2u8, reason).hash(&mut hasher),
            _ => {}
        }
        for (_, _, width, height) in self.inline_pictures(row) {
            (width.to_bits(), height.to_bits()).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// The inline math of a row, by its range in the row and its TeX.
    fn inline_maths(&self, row: usize) -> Vec<(Range<usize>, String)> {
        let info = &self.analysis.lines[row];
        if info.drawing.is_some() {
            return Vec::new();
        }
        let line = self.document.buffer().line(row);
        info.spans
            .iter()
            .filter(|(_, style)| *style == Style::MATH)
            .filter_map(|(range, _)| {
                let text = line.get(range.clone())?;
                let tex = text
                    .strip_prefix("$$")
                    .and_then(|text| text.strip_suffix("$$"))
                    .or_else(|| text.strip_prefix('$').and_then(|text| text.strip_suffix('$')))?;
                (!tex.trim().is_empty()).then(|| (range.clone(), tex.trim().to_string()))
            })
            .collect()
    }

    fn inline_key(&self, tex: &str, size: f32) -> u64 {
        let mut hasher = DefaultHasher::new();
        ("inline", tex, size.to_bits(), theme::generation(), theme::text_scale().to_bits()).hash(&mut hasher);
        hasher.finish()
    }

    /// The inline math of a row that has its picture: range, picture and size.
    fn inline_pictures(&self, row: usize) -> Vec<(Range<usize>, Arc<Image>, f32, f32)> {
        let size = f32::from(row_style(&self.analysis.lines[row], false).font_size);
        self.inline_maths(row)
            .into_iter()
            .filter_map(|(range, tex)| match self.drawings.get(&self.inline_key(&tex, size)) {
                Some(ImageState::Ready { image, width, height }) => Some((range, image.clone(), *width, *height)),
                _ => None,
            })
            .collect()
    }

    fn drawing_key(&self, drawing: &Drawing) -> u64 {
        let mut hasher = DefaultHasher::new();
        (drawing.kind, &drawing.source, theme::generation(), theme::text_scale().to_bits()).hash(&mut hasher);
        hasher.finish()
    }

    /// The picture of the drawing whose first row is `row`.
    fn drawing_at(&self, row: usize) -> Option<&ImageState> {
        let drawing = self.analysis.drawings.get(self.analysis.lines.get(row)?.drawing?)?;
        (*drawing.rows.start() == row).then(|| self.drawings.get(&self.drawing_key(drawing))).flatten()
    }

    /// Draws, in the background, the drawings of the note that have no picture yet,
    /// and forgets the pictures of drawings it no longer has.
    fn request_drawings(&mut self, cx: &mut Context<Self>) {
        let size = f32::from(row_style(&LineInfo::default(), false).font_size) * 1.15;
        let mut keys: Vec<(u64, Job)> = self
            .analysis
            .drawings
            .iter()
            .map(|drawing| {
                let job = match drawing.kind {
                    DrawingKind::Mermaid => Job::Mermaid(drawing.source.clone()),
                    DrawingKind::Math => Job::Math { tex: drawing.source.clone(), display: true, size },
                };
                (self.drawing_key(drawing), job)
            })
            .collect();
        for row in 0..self.analysis.lines.len() {
            let size = f32::from(row_style(&self.analysis.lines[row], false).font_size);
            for (_, tex) in self.inline_maths(row) {
                keys.push((self.inline_key(&tex, size), Job::Math { tex, display: false, size }));
            }
        }
        self.drawings.retain(|key, _| keys.iter().any(|(wanted, _)| wanted == key));
        let light = theme::is_light();
        let colour = theme::hex(theme::TEXT);
        for (key, job) in keys {
            if self.drawings.contains_key(&key) {
                continue;
            }
            self.drawings.insert(key, ImageState::Loading);
            let colour = colour.clone();
            let drawn = cx.background_executor().spawn(async move {
                let picture = match job {
                    Job::Mermaid(source) => crate::render::mermaid(&source, !light),
                    Job::Math { tex, display, size } => crate::render::math(&tex, display, size, &colour),
                };
                match picture {
                    Ok(picture) => ImageState::Ready { image: picture.image, width: picture.width, height: picture.height },
                    Err(error) => ImageState::Failed(error),
                }
            });
            cx.spawn(async move |this, cx| {
                let state = drawn.await;
                this.update(cx, |this, cx| {
                    if this.drawings.contains_key(&key) {
                        this.drawings.insert(key, state);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    pub(super) fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Rc<Layout> {
        self.refresh_analysis();
        self.request_drawings(cx);
        let mut hidden = self.hidden_rows();
        for (source, wiki) in std::mem::take(&mut self.wanted_images) {
            cx.emit(EditorEvent::NeedImage { source, wiki });
        }
        let text_width = (bounds.size.width - px(2. * PADDING_X)).min(px(MAX_TEXT_WIDTH)).max(px(120.));
        let text_left = bounds.left() + (bounds.size.width - text_width) / 2.;
        let selection = self.document.selection();
        let range = selection.range();
        let buffer = self.document.buffer();
        let head_row = buffer.row_for_offset(selection.head);
        // Reading view shows every row rendered.
        #[allow(clippy::reversed_empty_ranges)]
        let active_rows = if self.reading {
            1..=0
        } else {
            self.analysis.active_rows(buffer.row_for_offset(range.start)..=buffer.row_for_offset(range.end))
        };
        let row_count = buffer.line_count();
        // A drawing shown as its picture keeps only its first row, where the picture is.
        for drawing in &self.analysis.drawings {
            let pictured = matches!(self.drawings.get(&self.drawing_key(drawing)), Some(ImageState::Ready { .. }));
            if pictured && !active_rows.contains(drawing.rows.start()) {
                drawing.rows.clone().skip(1).for_each(|row| hidden[row] = true);
            }
        }
        self.hidden = hidden.clone();

        // Heights: measured where known, estimated elsewhere.
        let keys: Vec<u64> = (0..row_count)
            .map(|row| self.row_key(row, active_rows.contains(&row), text_width))
            .collect();
        let heights: Vec<Pixels> = (0..row_count)
            .map(|row| {
                if hidden[row] {
                    return px(0.);
                }
                self.heights.get(&keys[row]).copied().unwrap_or_else(|| {
                    let style = row_style(&self.analysis.lines[row], active_rows.contains(&row));
                    style.pad_top + style.line_height + style.pad_bottom
                })
            })
            .collect();
        // The title takes the room above the first row and scrolls with the text.
        let title = self.title.clone().map(|title| {
            let scale = theme::text_scale();
            let font_size = px(BASE_SIZE * TITLE_SCALE * scale);
            let run = TextRun {
                len: title.len(),
                font: text_font().bold(),
                color: color(theme::HEADING),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(title, font_size, &[run], None);
            (shaped, font_size * 1.3, px(TITLE_GAP * scale))
        });
        let title_room = title.as_ref().map_or(px(0.), |(_, line_height, gap)| *line_height + *gap);
        let mut tops = Vec::with_capacity(row_count);
        let mut total = px(PADDING_Y) + title_room;
        for height in &heights {
            tops.push(total);
            total += *height;
        }
        let content_height = total + px(PADDING_Y);
        let viewport = bounds.size.height;

        if self.autoscroll {
            let margin = px(48.).min(viewport / 4.);
            let row_top = tops[head_row];
            let row_bottom = row_top + heights[head_row];
            if row_top - margin < self.scroll_y {
                self.scroll_y = row_top - margin;
            } else if row_bottom + margin > self.scroll_y + viewport {
                self.scroll_y = row_bottom + margin - viewport;
            }
            self.autoscroll = false;
        }
        let max_scroll = (content_height - viewport * 0.6).max(px(0.));
        self.scroll_y = self.scroll_y.clamp(px(0.), max_scroll);

        let first = (0..row_count)
            .find(|&row| !hidden[row] && tops[row] + heights[row] > self.scroll_y)
            .unwrap_or(row_count.saturating_sub(1));
        let mut lines = Vec::new();
        let mut y = bounds.top() + tops[first] - self.scroll_y;
        for row in first..row_count {
            if y > bounds.bottom() {
                break;
            }
            if hidden[row] {
                continue;
            }
            let active = active_rows.contains(&row);
            if !active && let Some(table) = self.analysis.lines[row].table {
                let style = row_style(&self.analysis.lines[row], false);
                self.measure_table(table, &style, window);
            }
            let mut line = self.layout_row(row, active, text_left, text_width, y, window);
            // Headings show their fold arrow, list items only on the cursor's row.
            let shows_arrow = matches!(self.analysis.lines[row].kind, LineKind::Heading(_)) || row == head_row;
            line.fold = if self.is_folded(row) {
                Some(true)
            } else if shows_arrow && self.foldable(row).is_some() {
                Some(false)
            } else {
                None
            };
            y = line.bottom;
            self.heights.insert(keys[row], line.bottom - line.top);
            lines.push(line);
        }
        if self.heights.len() > 20_000 {
            self.heights.clear();
        }

        let buffer = self.document.buffer();
        let mut selection_rects = Vec::new();
        let mut mark_rects = Vec::new();
        let mut cursor = None;
        for line in &lines {
            let row_start = buffer.line_start(line.row);
            let row_end = row_start + buffer.line(line.row).len();
            let width = line.width - line.style.indent;
            let first_mark = self.marks.partition_point(|mark| mark.end <= row_start);
            for mark in self.marks[first_mark..].iter().take_while(|mark| mark.start <= row_end) {
                if mark.is_empty() || mark.end <= row_start {
                    continue;
                }
                let start = line.display.display_offset(mark.start.max(row_start) - row_start);
                let end = line.display.display_offset(mark.end.min(row_end) - row_start);
                let rects = range_rects(&line.wrapped, start, end, line.line_height(), false, width);
                mark_rects.extend(rects.into_iter().map(|rect| rect + line.text_origin));
            }
            if !range.is_empty() && range.start <= row_end && range.end > row_start {
                let start = line.display.display_offset(range.start.max(row_start) - row_start);
                let end = line.display.display_offset(range.end.min(row_end) - row_start);
                let rects = range_rects(&line.wrapped, start, end, line.line_height(), range.end > row_end, width);
                selection_rects.extend(rects.into_iter().map(|rect| rect + line.text_origin));
            }
            if line.row == head_row && !self.reading {
                let relative = selection.head - row_start;
                let index = line.display.display_offset(relative);
                if let Some(position) = line.caret_position(index) {
                    let mut origin = line.text_origin + position;
                    // Among the tabs that indent the row, a step left for each tab after it.
                    let tabs = usize::from(self.analysis.lines[line.row].indent.tabs);
                    if relative < tabs {
                        origin.x = line.left - indent_step() * (tabs - relative) as f32;
                    }
                    cursor = Some(Bounds::new(origin, size(px(2.), line.line_height())));
                }
            }
        }

        let title = title.map(|(shaped, line_height, _)| (shaped, point(text_left, bounds.top() + px(PADDING_Y) - self.scroll_y), line_height));
        let version = self.document.version();
        Rc::new(Layout { version, bounds, lines, selection: selection_rects, marks: mark_rects, cursor, title })
    }

    fn layout_row(
        &self,
        row: usize,
        active: bool,
        text_left: Pixels,
        text_width: Pixels,
        top: Pixels,
        window: &mut Window,
    ) -> LineLayout {
        let info = &self.analysis.lines[row];
        // The tabs at the head of the row shift it, and all it draws, a step each.
        let block_left = text_left;
        let text_left = text_left + indent_step() * f32::from(info.indent.level);
        let text_width = (text_width - indent_step() * f32::from(info.indent.level)).max(px(120.));
        // A drawing shown as its picture puts the picture where its first row was.
        let drawing = self.drawing_at(row).filter(|_| !active);
        let pictured = drawing.filter(|state| matches!(state, ImageState::Ready { .. }));
        // The picture keeps the indent of the quote it is in.
        let plain = LineInfo { quote_depth: info.quote_depth, ..LineInfo::default() };
        let shown = if pictured.is_some() { &plain } else { info };
        let mut style = row_style(shown, active && pictured.is_none());
        // Inline math drawn as pictures stands in the line as spaces as wide as each
        // picture, and a tall one makes room above and below the line.
        let inline = if active || pictured.is_some() { Vec::new() } else { self.inline_pictures(row) };
        let mut spaced = None;
        let mut space = 1.;
        if !inline.is_empty() {
            let font = if style.bold { text_font().bold() } else { text_font() };
            let run = TextRun { len: MATH_SPACE.len_utf8(), font, color: color(theme::TEXT), background_color: None, underline: None, strikethrough: None };
            space = f32::from(window.text_system().shape_line(MATH_SPACE.to_string().into(), style.font_size, &[run], None).width()).max(1.);
            let mut copy = info.clone();
            let mut extra: f32 = 0.;
            for (range, _, width, height) in &inline {
                let count = ((width / space).ceil() as usize).clamp(1, MATH_SPACES_MAX);
                copy.replacements.push((range.clone(), &MATH_SPACES[..count * MATH_SPACE.len_utf8()]));
                extra = extra.max((height - f32::from(style.line_height)) / 2.);
            }
            style.pad_top += px(extra);
            style.pad_bottom += px(extra);
            spaced = Some(copy);
        }
        let display = match pictured {
            Some(_) => display_line("", &plain, false),
            None => display_line(self.document.buffer().line(row), spaced.as_ref().unwrap_or(info), active),
        };
        let runs = self.runs(row, &display, &style, active);
        // A list row puts its marker a step right of the list it is in, whatever
        // spaces or tabs it is indented with.
        let list = info.list.filter(|_| pictured.is_none() && info.code_block.is_none() && info.table.is_none());
        let step = style.font_size * LIST_STEP;
        let target = list.map_or(px(0.), |list| step * list.depth.saturating_sub(1) as f32);
        let wrap_width =
            (text_width - style.indent - target - if style.code_background { px(CODE_INSET) } else { px(0.) }).max(px(40.));
        let wrapped = window
            .text_system()
            .shape_text(SharedString::from(display.text.clone()), style.font_size, &runs, Some(wrap_width), None)
            .ok()
            .and_then(|lines| lines.into_iter().next())
            .unwrap_or_default();
        // A drawing's row shows its picture, or why it was not drawn, instead of the language.
        let label = (info.kind == LineKind::FenceOpen && !active && drawing.is_none()).then(|| {
            let language = info
                .code_block
                .and_then(|block| self.analysis.code_blocks[block].language.clone())
                .unwrap_or_else(|| "code".to_string());
            let run = TextRun {
                len: language.len(),
                font: mono_font(),
                color: color(theme::MUTED),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window.text_system().shape_line(language.into(), px(11.), &[run], None)
        });
        let mut text_origin = point(text_left + style.indent, top + style.pad_top);
        let mut bullet = None;
        if let Some(list) = list {
            let marker = display.display_offset(list.indent);
            let natural = wrapped.position_for_index(marker, style.line_height).map_or(px(0.), |position| position.x);
            text_origin.x += (target - natural).max(px(0.));
            if bullet_at(&display, list, active) == Some(marker)
                && let Some(left) = wrapped.position_for_index(marker, style.line_height)
                && let Some(right) = wrapped.position_for_index(marker + '\u{2022}'.len_utf8(), style.line_height)
            {
                bullet = Some(point((left.x + right.x) / 2., left.y + style.line_height / 2.));
            }
        }
        let base = px(BASE_SIZE * theme::text_scale());
        let mut guides: Vec<Pixels> =
            (0..info.indent.level).map(|level| block_left + indent_step() * f32::from(level) + base * LIST_GUIDE).collect();
        if let Some(list) = list {
            let left = text_left + style.indent;
            guides.extend((0..list.depth.saturating_sub(1)).map(|level| left + step * f32::from(level) + style.font_size * LIST_GUIDE));
        }
        let mut line = LineLayout {
            row,
            active,
            left: text_left,
            width: text_width,
            guides,
            top,
            bottom: top,
            text_origin,
            style,
            display,
            wrapped,
            kind: shown.kind.clone(),
            quote_depth: info.quote_depth,
            callout: info.callout,
            fold: None,
            table: None,
            bullet,
            label,
            images: Vec::new(),
            notes: Vec::new(),
            embeds: Vec::new(),
        };
        line.bottom = text_origin.y + line.text_height() + style.pad_bottom;
        if !active && info.table.is_some() {
            line.table = self.table_row(row, &style, text_width - style.indent, window);
            if line.table.is_some() {
                line.bottom = text_origin.y + style.line_height + style.pad_bottom;
                return line;
            }
        }
        for (range, image, width, height) in inline {
            let index = line.display.display_offset(range.start);
            if let Some(position) = line.wrapped.position_for_index(index, line.style.line_height) {
                let room = ((width / space).ceil()).max(1.) * space;
                let origin = point(
                    text_origin.x + position.x + px((room - width) / 2.),
                    text_origin.y + position.y + (line.style.line_height - px(height)) / 2.,
                );
                line.images.push((Bounds::new(origin, size(px(width), px(height))), image));
            }
        }
        let column = f32::from(text_width - style.indent);
        // The images the line embeds, or its drawing's picture or why it was not drawn.
        let states: Vec<(&ImageState, Option<ImageSize>, bool)> = match drawing {
            Some(state) => vec![(state, None, true)],
            None => info.images.iter().filter_map(|image| Some((self.images.get(&image.source)?, image.size, false))).collect(),
        };
        let states: Vec<_> = states.into_iter().filter(|(state, ..)| !matches!(state, ImageState::Loading)).collect();
        // A line that is only an embed (its syntax hidden) shows the image in its place.
        let mut y = if !active && !states.is_empty() && line.display.text.trim().is_empty() {
            text_origin.y
        } else {
            line.bottom
        };
        for (state, wanted, drawn) in states {
            match state {
                ImageState::Ready { image, width, height } => {
                    // A size the embed asks for wins over the image's own, within the column.
                    let (width, height) = match wanted {
                        Some(ImageSize { width: wide, height: Some(high) }) => (wide as f32, high as f32),
                        Some(ImageSize { width: wide, height: None }) => (wide as f32, height * wide as f32 / width),
                        None => (*width, *height),
                    };
                    let cap = if wanted.is_some() { f32::MAX } else { MAX_IMAGE_HEIGHT / height };
                    let scale = (column / width).min(cap).min(1.);
                    let size = size(px(width * scale), px(height * scale));
                    let origin = point(text_origin.x, y + px(IMAGE_GAP / 2.));
                    line.images.push((Bounds::new(origin, size), image.clone()));
                    y = origin.y + size.height + px(IMAGE_GAP / 2.);
                }
                ImageState::Failed(reason) => {
                    let text = if drawn {
                        // The first line of the reason, as much of it as fits in the column.
                        let reason = reason.lines().next().unwrap_or_default();
                        let fits = ((column - 40.) / (NOTE_SIZE * 0.56)).max(20.) as usize - "Not drawn: ".len();
                        let mut short: String = reason.chars().take(fits).collect();
                        if short.len() < reason.len() {
                            short.push('\u{2026}');
                        }
                        format!("Not drawn: {short}")
                    } else {
                        format!("Image not shown: {reason}")
                    };
                    let run = TextRun {
                        len: text.len(),
                        font: text_font(),
                        color: color(theme::MUTED),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(text.into(), px(NOTE_SIZE), &[run], None);
                    line.notes.push((point(text_origin.x, y), shaped));
                    y += px(NOTE_SIZE * LINE_SPACING);
                }
                ImageState::Note(text) => {
                    let origin = point(text_origin.x, y + px(IMAGE_GAP / 2.));
                    let embed = layout_embed(text, origin, px(column), window);
                    y = embed.frame.bottom() + px(IMAGE_GAP / 2.);
                    line.embeds.push(embed);
                }
                ImageState::Loading => {}
            }
        }
        line.bottom = y;
        line
    }

    /// The text runs of a row: the styles of its display line, split further by code
    /// tokens and by the text an input method is composing.
    pub(super) fn runs(&self, row: usize, display: &DisplayLine, style: &RowStyle, active: bool) -> Vec<TextRun> {
        let info = &self.analysis.lines[row];
        let buffer = self.document.buffer();
        let row_start = buffer.line_start(row);
        let row_len = buffer.line(row).len();
        let done = !active && info.task.as_ref().is_some_and(|task| task.checked);

        let mut tokens: Vec<(Range<usize>, Token)> = Vec::new();
        if info.kind == LineKind::Code
            && let Some(block) = info.code_block
            && let Some(block_tokens) = self.block_tokens.get(block)
        {
            let offset = row_start - self.analysis.code_blocks[block].content.start;
            for (range, token) in block_tokens.iter() {
                if range.end > offset && range.start < offset + row_len {
                    let start = range.start.max(offset) - offset;
                    let end = range.end.min(offset + row_len) - offset;
                    tokens.push((start..end, *token));
                }
            }
        }
        let marked = self
            .marked
            .as_ref()
            .filter(|_| display.is_identity())
            .filter(|marked| marked.start >= row_start && marked.end <= row_start + row_len)
            .map(|marked| marked.start - row_start..marked.end - row_start);

        // Links that lead to no file are drawn dimmed.
        let dimmed: Vec<Range<usize>> = info
            .links
            .iter()
            .filter(|link| self.unresolved.contains(link.target.split('#').next().unwrap_or_default()))
            .map(|link| display.display_offset(link.range.start)..display.display_offset(link.range.end))
            .collect();
        let mut boundaries = vec![0, display.text.len()];
        for range in &dimmed {
            boundaries.extend([range.start, range.end]);
        }
        let mut offset = 0;
        for (len, _) in &display.runs {
            offset += len;
            boundaries.push(offset);
        }
        for (range, _) in &tokens {
            boundaries.extend([range.start, range.end]);
        }
        if let Some(marked) = &marked {
            boundaries.extend([marked.start, marked.end]);
        }
        boundaries.retain(|&b| b <= display.text.len());
        boundaries.sort_unstable();
        boundaries.dedup();

        let bullet = info.list.and_then(|list| bullet_at(display, list, active));
        let style_at = |position: usize| {
            let mut offset = 0;
            for (len, style) in &display.runs {
                if position < offset + len {
                    return *style;
                }
                offset += len;
            }
            Style::PLAIN
        };
        let text = text_font();
        let mono = mono_font();
        boundaries
            .windows(2)
            .map(|window| {
                let (start, end) = (window[0], window[1]);
                let span = style_at(start);
                let token = tokens.iter().find(|(range, _)| range.start <= start && end <= range.end).map(|(_, t)| *t);
                let is_marked = marked.as_ref().is_some_and(|m| m.start <= start && end <= m.end);
                let mut font = if style.mono || span.contains(Style::CODE) || span.contains(Style::MATH) || span.contains(Style::HTML) {
                    mono.clone()
                } else {
                    text.clone()
                };
                if style.bold || span.contains(Style::BOLD) {
                    font = font.bold();
                }
                if span.contains(Style::ITALIC) {
                    font = font.italic();
                }
                let mut hex = style.color;
                // A callout's title keeps its colour over the quote's.
                if span.contains(Style::QUOTE) && style.color == theme::TEXT {
                    hex = theme::QUOTE_TEXT;
                }
                if span.contains(Style::CODE) && !style.code_background {
                    hex = theme::INLINE_CODE;
                }
                if span.contains(Style::LINK) {
                    let unresolved = dimmed.iter().any(|range| range.start <= start && end <= range.end);
                    hex = if unresolved { theme::MUTED } else { theme::LINK };
                }
                if span.contains(Style::TAG) {
                    hex = theme::TAG;
                }
                if span.contains(Style::PROPERTY) {
                    hex = theme::MUTED;
                }
                // Glyphs standing for syntax: bullets in the accent, a callout's
                // default title in the callout's colour.
                if span.contains(Style::LIST_MARKER) && style.color == theme::TEXT {
                    hex = theme::ACCENT;
                }
                if done && !span.contains(Style::LIST_MARKER) {
                    hex = theme::MUTED;
                }
                if span.contains(Style::MARKER) {
                    hex = theme::MUTED;
                }
                if let Some(token) = token {
                    hex = token_color(token);
                }
                // The bullet is painted as a shape over its glyph, which keeps its room.
                let foreground = if bullet.is_some_and(|at| at <= start && end <= at + BULLET.len()) {
                    gpui::transparent_black()
                } else {
                    color(hex)
                };
                let background_color = if span.contains(Style::CODE) && !style.code_background {
                    Some(color(theme::INLINE_CODE_BACKGROUND))
                } else if span.contains(Style::HIGHLIGHT) {
                    Some(color(theme::HIGHLIGHT_BACKGROUND))
                } else {
                    None
                };
                let underline = (is_marked || (span.contains(Style::LINK) && !span.contains(Style::MARKER))).then(|| {
                    UnderlineStyle { color: Some(foreground), thickness: px(1.), wavy: false }
                });
                let strikethrough = (span.contains(Style::STRIKE) || (done && !span.contains(Style::LIST_MARKER)))
                    .then(|| StrikethroughStyle { thickness: px(1.), color: Some(foreground) });
                TextRun { len: end - start, font, color: foreground, background_color, underline, strikethrough }
            })
            .collect()
    }

    /// The last layout, if it was made from the text as it is now. Between an edit
    /// and the next frame, which an input method asks where its text is in, the last
    /// layout holds rows and offsets of the old text.
    fn current_layout(&self) -> Option<&Rc<Layout>> {
        self.last_layout.as_ref().filter(|layout| layout.version == self.document.version())
    }

    /// The table drawn as a grid at `position`, when it is wider than its room, and
    /// how much wider.
    pub(super) fn wide_table_at(&self, position: Point<Pixels>) -> Option<(usize, Pixels)> {
        let layout = self.current_layout()?;
        // A table's last row reaches down over the bar that shows how far it is scrolled.
        let (line, table) = layout.lines.iter().find_map(|line| {
            let table = line.table.as_ref().filter(|table| table.overflow > px(0.))?;
            let reach = if table.last { BAR_GAP * 2. + px(theme::scroll_bar_size()) } else { px(0.) };
            (line.top <= position.y && position.y < line.bottom + reach).then_some((line, table))
        })?;
        Some((self.analysis.lines[line.row].table?, table.overflow))
    }

    /// The scroll bars under the wide tables of the last layout.
    fn table_bars(&self) -> Vec<TableBar> {
        let Some(layout) = self.current_layout() else {
            return Vec::new();
        };
        layout
            .lines
            .iter()
            .filter_map(|line| {
                let table = line.table.as_ref().filter(|table| table.last && table.overflow > px(0.))?;
                Some(TableBar::under(self.analysis.lines[line.row].table?, line, table))
            })
            .collect()
    }

    /// The scroll bar of a wide table at `position`, a little beyond its edges.
    pub(super) fn table_bar_at(&self, position: Point<Pixels>) -> Option<TableBar> {
        self.table_bars().into_iter().find(|bar| {
            let reach = point(px(BAR_REACH), px(BAR_REACH));
            Bounds::from_corners(bar.bounds.origin - reach, bar.bounds.bottom_right() + reach).contains(&position)
        })
    }

    /// The scroll bar of a table, when it is in the last layout.
    pub(super) fn table_bar(&self, table: usize) -> Option<TableBar> {
        self.table_bars().into_iter().find(|bar| bar.table == table)
    }

    /// The row whose fold arrow is at `position`.
    pub(super) fn fold_arrow_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.current_layout()?;
        let line = layout.lines.iter().find(|line| line.fold.is_some() && line.top <= position.y && position.y < line.bottom)?;
        (line.left - px(FOLD_ARROW_LEFT + 4.) <= position.x && position.x <= line.left - px(2.)).then_some(line.row)
    }

    /// What lies under a point, in window coordinates, according to the last layout.
    pub(super) fn hit(&self, position: Point<Pixels>) -> Option<Hit> {
        let layout = self.current_layout()?;
        let line = layout
            .lines
            .iter()
            .find(|line| position.y < line.bottom)
            .or(layout.lines.last())?;
        let height = line.text_height();
        let local = point(
            position.x - line.text_origin.x,
            (position.y - line.text_origin.y).clamp(px(0.), (height - px(1.)).max(px(0.))),
        );
        let index = match line.wrapped.closest_index_for_position(local, line.line_height()) {
            Ok(index) | Err(index) => index,
        };
        let buffer = self.document.buffer();
        let row_start = buffer.line_start(line.row);
        let source = line.display.source_offset(index).min(buffer.line(line.row).len());
        let info = &self.analysis.lines.get(line.row)?;

        let task = info.task.as_ref().filter(|_| !line.active).and_then(|task| {
            let start = line.display.display_offset(task.range.start);
            let left = line.wrapped.position_for_index(start, line.line_height())?;
            let right = line.wrapped.position_for_index(start + TASK_OPEN.len(), line.line_height())?;
            let inside = left.y == right.y
                && local.y >= left.y
                && local.y < left.y + line.line_height()
                && local.x >= left.x - px(2.)
                && local.x <= right.x + px(2.);
            inside.then(|| row_start + task.range.start..row_start + task.range.end)
        });
        let link = info
            .links
            .iter()
            .find(|link| link.range.start <= source && source < link.range.end)
            .map(|link| (link.target.clone(), link.wiki));
        Some(Hit { offset: buffer.clip(row_start + source), task, link })
    }

    /// Where a source range is drawn, in window coordinates, if its row is in view.
    pub(super) fn bounds_for_offsets(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        let layout = self.current_layout()?;
        let buffer = self.document.buffer();
        let row = buffer.row_for_offset(range.start);
        let line = layout.lines.iter().find(|line| line.row == row)?;
        let row_start = buffer.line_start(row);
        let row_end = row_start + buffer.line(row).len();
        let start = line.display.display_offset(range.start - row_start);
        let end = line.display.display_offset(range.end.clamp(range.start, row_end) - row_start);
        let left = line.caret_position(start)?;
        let right = line
            .wrapped
            .position_for_index(end, line.line_height())
            .filter(|right| right.y == left.y)
            .unwrap_or(left);
        Some(Bounds::from_corners(
            line.text_origin + left,
            line.text_origin + point(right.x.max(left.x + px(1.)), left.y + line.line_height()),
        ))
    }

    /// The offset `lines` visual lines above (negative) or below the cursor at `goal_x`,
    /// when that line is in the last layout. Rows have padding (headings) and images
    /// under them, so it steps through the visual lines themselves, not by pixels.
    pub(super) fn vertical_target(&self, offset: usize, lines: f32, goal_x: Pixels) -> Option<usize> {
        let layout = self.current_layout()?;
        let cursor = self.bounds_for_offsets(offset..offset)?;
        let row = self.document.buffer().row_for_offset(offset);
        // The visual lines in view, top to bottom, by the row and the middle of each.
        let middles: Vec<(usize, Pixels)> = layout
            .lines
            .iter()
            .flat_map(|line| {
                let height = line.line_height();
                let count = ((line.text_height() / height).round() as usize).max(1);
                (0..count).map(move |index| (line.row, line.text_origin.y + height * (index as f32 + 0.5)))
            })
            .collect();
        let current = middles
            .iter()
            .position(|&(line_row, middle)| line_row == row && (middle - cursor.center().y).abs() < cursor.size.height / 2.)?;
        let target = usize::try_from(current as isize + lines as isize).ok()?;
        let &(_, middle) = middles.get(target)?;
        self.hit(point(goal_x, middle)).map(|hit| hit.offset)
    }

    pub(super) fn viewport_height(&self) -> Pixels {
        self.last_layout.as_ref().map_or(px(400.), |layout| layout.bounds.size.height)
    }
}

/// The rectangles covering display offsets `start..end` of a wrapped line, relative to
/// its origin. `extend` adds the width of a line break at the end.
fn range_rects(wrapped: &WrappedLine, start: usize, end: usize, line_height: Pixels, extend: bool, width: Pixels) -> Vec<Bounds<Pixels>> {
    let Some(a) = wrapped.position_for_index(start, line_height) else {
        return Vec::new();
    };
    let b = wrapped.position_for_index(end, line_height).unwrap_or(a);
    let newline = if extend { px(NEWLINE_WIDTH) } else { px(0.) };
    let mut rects = Vec::new();
    if a.y == b.y {
        if b.x + newline > a.x {
            rects.push(Bounds::from_corners(a, point(b.x + newline, a.y + line_height)));
        }
        return rects;
    }
    rects.push(Bounds::from_corners(a, point(width.max(a.x), a.y + line_height)));
    let mut y = a.y + line_height;
    while y < b.y {
        rects.push(Bounds::from_corners(point(px(0.), y), point(width, y + line_height)));
        y += line_height;
    }
    if b.x + newline > px(0.) {
        rects.push(Bounds::from_corners(point(px(0.), b.y), point(b.x + newline, b.y + line_height)));
    }
    rects
}

pub(super) struct EditorElement {
    pub editor: Entity<Editor>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Rc<Layout>;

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
        let mut style = LayoutStyle::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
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
        self.editor.update(cx, |editor, cx| {
            let layout = editor.layout(bounds, window, cx);
            editor.last_layout = Some(layout.clone());
            editor.place_suggestions(cx);
            editor.place_input_method(window);
            layout
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        let focused = focus_handle.is_focused(window);
        window.with_content_mask(Some(ContentMask { bounds }), |window| paint_layout(layout, focused, window, cx));
    }
}

/// Where a row's fold arrow sits, left of the text.
const FOLD_ARROW_LEFT: f32 = 24.;

fn paint_fold_arrow(line: &LineLayout, folded: bool, text_left: Pixels, window: &mut Window) {
    let center = point(text_left - px(FOLD_ARROW_LEFT - 7.), line.text_origin.y + line.line_height() / 2.);
    let size = px(4.);
    let mut path = PathBuilder::stroke(px(1.5));
    if folded {
        path.move_to(point(center.x - size / 2., center.y - size));
        path.line_to(point(center.x + size / 2., center.y));
        path.line_to(point(center.x - size / 2., center.y + size));
    } else {
        path.move_to(point(center.x - size, center.y - size / 2.));
        path.line_to(point(center.x, center.y + size / 2.));
        path.line_to(point(center.x + size, center.y - size / 2.));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color(if folded { theme::ACCENT } else { theme::MUTED }));
    }
}

/// Where a list row's marker is shown as a bullet, in its display text.
fn bullet_at(display: &DisplayLine, list: ListLine, active: bool) -> Option<usize> {
    let marker = display.display_offset(list.indent);
    (list.item && !active && display.text[marker..].starts_with(BULLET)).then_some(marker)
}

/// How far each tab at the head of a line shifts it: the step of a list level in body
/// text, whatever the line's own size.
fn indent_step() -> Pixels {
    px(BASE_SIZE * theme::text_scale() * LIST_STEP)
}

/// A faint guide for each level the row is indented in, and its bullet, the same dot
/// at every level.
fn paint_marks(line: &LineLayout, window: &mut Window) {
    for &x in &line.guides {
        window.paint_quad(fill(Bounds::from_corners(point(x, line.top), point(x + px(1.), line.bottom)), color(theme::BORDER)));
    }
    let Some(center) = line.bullet.map(|center| line.text_origin + center) else {
        return;
    };
    let radius = line.style.font_size * 0.2;
    let dot = Bounds::centered_at(center, size(radius * 2., radius * 2.));
    window.paint_quad(fill(dot, color(theme::ACCENT)).corner_radii(radius));
}

fn paint_layout(layout: &Layout, focused: bool, window: &mut Window, cx: &mut App) {
    if let Some((title, origin, line_height)) = &layout.title {
        let _ = title.paint(*origin, *line_height, TextAlign::Left, None, window, cx);
    }
    for line in &layout.lines {
        if let Some(folded) = line.fold {
            paint_fold_arrow(line, folded, line.left, window);
        }
        let quote_left = line.left + px(line.quote_depth as f32 * QUOTE_INDENT);
        if line.style.code_background {
            let block = Bounds::from_corners(point(quote_left, line.top), point(line.left + line.width, line.bottom));
            window.paint_quad(fill(block, color(theme::CODE_BACKGROUND)));
        }
        if line.kind == LineKind::Frontmatter && !line.active {
            let block = Bounds::from_corners(point(line.left, line.top), point(line.left + line.width, line.bottom));
            window.paint_quad(fill(block, color(theme::CODE_BACKGROUND)));
        }
        if let Some(callout) = line.callout {
            let hex = callout_color(callout.kind);
            let block = Bounds::from_corners(point(line.left, line.top), point(line.left + line.width, line.bottom));
            window.paint_quad(fill(block, theme::faded(hex, 0x1c)));
        }
        for depth in 0..line.quote_depth {
            let x = line.left + px(depth as f32 * QUOTE_INDENT + 2.);
            let bar = match line.callout {
                Some(callout) if depth == 0 => color(callout_color(callout.kind)),
                _ => color(theme::QUOTE_BAR),
            };
            window.paint_quad(fill(Bounds::from_corners(point(x, line.top), point(x + px(3.), line.bottom)), bar));
        }
        paint_marks(line, window);
        for embed in &line.embeds {
            window.paint_quad(fill(embed.frame, color(theme::PANEL)));
            let bar = Bounds::new(embed.frame.origin, size(px(3.), embed.frame.size.height));
            window.paint_quad(fill(bar, color(theme::ACCENT)));
        }
        if let Some(table) = &line.table {
            paint_table_row(line, table, window);
            continue;
        }
        if line.kind == LineKind::Rule && !line.active {
            let y = (line.top + line.bottom) / 2.;
            let rule = Bounds::from_corners(point(line.left, y), point(line.left + line.width, y + px(1.)));
            window.paint_quad(fill(rule, color(theme::BORDER)));
        }
        let _ = line.wrapped.paint_background(line.text_origin, line.line_height(), TextAlign::Left, None, window, cx);
    }
    for rect in &layout.marks {
        window.paint_quad(fill(*rect, color(theme::FIND_MATCH)));
    }
    for rect in &layout.selection {
        window.paint_quad(fill(*rect, color(theme::SELECTION)));
    }
    for line in &layout.lines {
        if let Some(table) = &line.table {
            window.with_content_mask(Some(ContentMask { bounds: table_room(line, table) }), |window| {
                for (x, cell) in &table.cells {
                    let origin = point(line.text_origin.x + *x - table.scroll, line.text_origin.y);
                    let _ = cell.paint(origin, line.line_height(), TextAlign::Left, None, window, cx);
                }
            });
            continue;
        }
        let _ = line.wrapped.paint(line.text_origin, line.line_height(), TextAlign::Left, None, window, cx);
        for (origin, wrapped, height) in line.embeds.iter().flat_map(|embed| &embed.lines) {
            let _ = wrapped.paint(*origin, *height, TextAlign::Left, None, window, cx);
        }
        for (origin, note) in &line.notes {
            let _ = note.paint(*origin, px(NOTE_SIZE * LINE_SPACING), TextAlign::Left, None, window, cx);
        }
        if let Some(label) = &line.label {
            let x = line.left + line.width - label.width() - px(10.);
            let _ = label.paint(point(x, line.top + px(3.)), px(16.), TextAlign::Left, None, window, cx);
        }
    }
    for (bounds, image) in layout.lines.iter().flat_map(|line| &line.images) {
        // Decoded once by gpui's asset cache; the frame is drawn again when it is ready.
        if let Some(render) = image.clone().use_render_image(window, cx) {
            let _ = window.paint_image(*bounds, *bounds, Corners::all(px(4.)), render, 0, false);
        }
    }
    if focused && let Some(cursor) = layout.cursor {
        window.paint_quad(fill(cursor, color(theme::CURSOR)));
    }
}

/// Where a table row is shown: its row, as wide as the table's room.
fn table_room(line: &LineLayout, table: &TableRow) -> Bounds<Pixels> {
    Bounds::from_corners(point(line.text_origin.x, line.top), point(line.text_origin.x + table.room, line.bottom))
}

/// The space between a wide table and its scroll bar.
const BAR_GAP: Pixels = px(2.);
/// How far outside its scroll bar a press still takes it.
const BAR_REACH: f32 = 3.;

/// The scroll bar under a table wider than its room: the track as wide as the room,
/// and the thumb for the part of the table in view.
pub(super) struct TableBar {
    pub table: usize,
    pub bounds: Bounds<Pixels>,
    overflow: Pixels,
    scroll: Pixels,
}

impl TableBar {
    fn under(table: usize, line: &LineLayout, row: &TableRow) -> TableBar {
        let bounds = Bounds::new(point(line.text_origin.x, line.bottom + BAR_GAP), size(row.room, px(theme::scroll_bar_size())));
        TableBar { table, bounds, overflow: row.overflow, scroll: row.scroll }
    }

    /// The left edge and width of the thumb.
    pub fn thumb(&self) -> (Pixels, Pixels) {
        let room = self.bounds.size.width;
        let whole = room + self.overflow;
        (self.bounds.left() + room * (self.scroll / whole), room * (room / whole))
    }

    /// How far the table is scrolled with the thumb's left edge at `x`.
    pub fn scroll_for(&self, x: Pixels) -> Pixels {
        let room = self.bounds.size.width;
        ((room + self.overflow) * ((x - self.bounds.left()) / room)).max(px(0.)).min(self.overflow)
    }
}

/// The borders and header band of a table row drawn as a grid, cut off at the
/// table's room, and under a wide table's last row its scroll bar.
fn paint_table_row(line: &LineLayout, table: &TableRow, window: &mut Window) {
    if table.delimiter || table.edges.len() < 2 {
        return;
    }
    window.with_content_mask(Some(ContentMask { bounds: table_room(line, table) }), |window| paint_grid(line, table, window));
    if table.last && table.overflow > px(0.) {
        let bar = TableBar::under(0, line, table);
        let radius = bar.bounds.size.height / 2.;
        window.paint_quad(fill(bar.bounds, theme::faded(theme::BORDER, 0x50)).corner_radii(radius));
        let (left, width) = bar.thumb();
        let thumb = Bounds::new(point(left, bar.bounds.top()), size(width, bar.bounds.size.height));
        window.paint_quad(fill(thumb, color(theme::BORDER)).corner_radii(radius));
    }
}

fn paint_grid(line: &LineLayout, table: &TableRow, window: &mut Window) {
    let origin = line.text_origin.x - table.scroll;
    let left = origin + table.edges[0];
    let right = origin + table.edges[table.edges.len() - 1];
    if table.header {
        window.paint_quad(fill(Bounds::from_corners(point(left, line.top), point(right, line.bottom)), color(theme::SURFACE)));
        window.paint_quad(fill(Bounds::from_corners(point(left, line.top), point(right, line.top + px(1.))), color(theme::BORDER)));
    }
    window.paint_quad(fill(Bounds::from_corners(point(left, line.bottom - px(1.)), point(right, line.bottom)), color(theme::BORDER)));
    for edge in &table.edges {
        let x = origin + *edge;
        window.paint_quad(fill(Bounds::from_corners(point(x, line.top), point(x + px(1.), line.bottom)), color(theme::BORDER)));
    }
}
