//! Notes embedded with `![[Note]]`, drawn in a frame under the line that embeds
//! them: the embedded text is laid out with its own analysis, its
//! syntax hidden, headings larger and bold, links and code in their colours.

use gpui::{Bounds, Context, Pixels, Point, SharedString, TextRun, Window, WrappedLine, point, px, size};
use imutlet_markdown::{LineKind, Style, analyze, display_line};

use super::{Editor, ImageState};
use crate::theme::{self, color, mono_font, text_font};

/// How many lines of an embedded note are shown.
const MAX_LINES: usize = 80;
/// Space inside the frame.
const INSET: f32 = 14.;
const SIZE: f32 = 15.;

/// An embedded note laid out: its frame and its lines.
pub(super) struct EmbedLayout {
    pub frame: Bounds<Pixels>,
    pub lines: Vec<(Point<Pixels>, WrappedLine, Pixels)>,
}

/// Lays out an embedded note's text in a frame of `width` whose top left is `origin`.
pub(super) fn layout_embed(text: &str, origin: Point<Pixels>, width: Pixels, window: &mut Window) -> EmbedLayout {
    let analysis = analyze(text);
    let wrap = (width - px(2. * INSET)).max(px(40.));
    let mut y = origin.y + px(INSET / 2.);
    let mut lines = Vec::new();
    for (row, line) in text.trim_end().split('\n').enumerate().take(MAX_LINES) {
        let Some(info) = analysis.lines.get(row) else {
            break;
        };
        if matches!(info.kind, LineKind::FenceOpen | LineKind::FenceClose | LineKind::Frontmatter | LineKind::TableDelimiter) {
            continue;
        }
        let display = display_line(line, info, false);
        let size = SIZE * theme::text_scale();
        let (font_size, bold) = match info.kind {
            LineKind::Heading(level) => (size * [1.5, 1.3, 1.15, 1.05, 1.0, 1.0][(level.clamp(1, 6) - 1) as usize], true),
            _ => (size, false),
        };
        let mono = matches!(info.kind, LineKind::Code | LineKind::Table);
        let mut runs = Vec::new();
        for (len, style) in &display.runs {
            let mut font = if mono || style.contains(Style::CODE) { mono_font() } else { text_font() };
            if bold || style.contains(Style::BOLD) {
                font = font.bold();
            }
            if style.contains(Style::ITALIC) {
                font = font.italic();
            }
            let hex = if style.contains(Style::LINK) {
                theme::LINK
            } else if style.contains(Style::TAG) {
                theme::TAG
            } else if style.contains(Style::CODE) {
                theme::INLINE_CODE
            } else if matches!(info.kind, LineKind::Heading(_)) {
                theme::HEADING
            } else {
                theme::TEXT
            };
            runs.push(TextRun { len: *len, font, color: color(hex), background_color: None, underline: None, strikethrough: None });
        }
        let line_height = px(font_size * 1.55);
        let indent = px(info.quote_depth as f32 * 14.);
        let wrapped = window
            .text_system()
            .shape_text(SharedString::from(display.text), px(font_size), &runs, Some(wrap - indent), None)
            .ok()
            .and_then(|lines| lines.into_iter().next())
            .unwrap_or_default();
        let height = wrapped.size(line_height).height;
        lines.push((point(origin.x + px(INSET) + indent, y), wrapped, line_height));
        y += height;
    }
    let frame = Bounds::new(origin, size(width, y - origin.y + px(INSET / 2.)));
    EmbedLayout { frame, lines }
}

impl Editor {
    /// Asks again for the notes this editor embeds, which may have changed.
    pub fn refresh_note_embeds(&mut self, cx: &mut Context<Self>) {
        // Whatever names a note, shown or not: it may have been missing or not read yet.
        let names_note = |source: &str| {
            let file = source.split('#').next().unwrap_or(source);
            !file.rsplit('/').next().unwrap_or(file).contains('.') || file.ends_with(".md")
        };
        let embeds: Vec<String> = self
            .images
            .iter()
            .filter(|(source, state)| matches!(state, ImageState::Note(_)) || names_note(source))
            .map(|(source, _)| source.clone())
            .collect();
        if embeds.is_empty() {
            return;
        }
        for line in &self.analysis.lines {
            for image in line.images.iter().filter(|image| embeds.contains(&image.source)) {
                if !self.wanted_images.iter().any(|(source, _)| *source == image.source) {
                    self.wanted_images.push((image.source.clone(), image.wiki));
                }
            }
        }
        cx.notify();
    }
}
