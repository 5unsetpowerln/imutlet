use std::ops::Range;

use crate::{LineInfo, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PieceKind {
    /// Source text shown as it is.
    Text,
    /// Source syntax not shown; it takes no display space.
    Hidden,
    /// Source syntax shown as a glyph, which the cursor treats as one unit.
    Replaced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Piece {
    display: Range<usize>,
    source: Range<usize>,
    kind: PieceKind,
}

/// A source line as it is shown: its display text, the styles over it as runs of
/// bytes, and a map between display offsets and source offsets (both relative to the
/// start of the line), used to place the cursor and to hit-test clicks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayLine {
    pub text: String,
    /// Byte lengths of the display text with their style, covering all of it.
    pub runs: Vec<(usize, Style)>,
    pieces: Vec<Piece>,
}

/// Builds what a line shows. An active line (one the cursor or selection is on)
/// shows its source with the syntax dimmed; an inactive one hides or replaces it. The
/// tabs that indent a line are not shown on either: the line is drawn shifted instead.
pub fn display_line(line: &str, info: &LineInfo, active: bool) -> DisplayLine {
    let tabs = usize::from(info.indent.tabs).min(line.len());
    let mut boundaries = vec![0, tabs, line.len()];
    for (range, _) in &info.spans {
        boundaries.extend([range.start, range.end]);
    }
    if !active {
        boundaries.extend(info.hidden.iter().flat_map(|range| [range.start, range.end]));
        boundaries.extend(info.replacements.iter().flat_map(|(range, _)| [range.start, range.end]));
    }
    boundaries.retain(|&offset| offset <= line.len());
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut text = String::with_capacity(line.len());
    let mut runs: Vec<(usize, Style)> = Vec::new();
    let mut pieces: Vec<Piece> = Vec::new();
    let push_run = |runs: &mut Vec<(usize, Style)>, len: usize, style: Style| {
        if len == 0 {
            return;
        }
        match runs.last_mut() {
            Some((last_len, last_style)) if *last_style == style => *last_len += len,
            _ => runs.push((len, style)),
        }
    };

    let mut skip_until = 0;
    for window in boundaries.windows(2) {
        let (start, end) = (window[0], window[1]);
        if start < skip_until {
            continue;
        }
        let style = info
            .spans
            .iter()
            .filter(|(range, _)| range.start <= start && end <= range.end)
            .fold(Style::PLAIN, |style, (_, span)| style | *span);
        let display_start = text.len();
        if end <= tabs {
            pieces.push(Piece { display: display_start..display_start, source: start..end, kind: PieceKind::Hidden });
            continue;
        }
        if !active
            && let Some((range, glyph)) = info
                .replacements
                .iter()
                .find(|(range, _)| range.start <= start && end <= range.end)
        {
            text.push_str(glyph);
            push_run(&mut runs, glyph.len(), Style::LIST_MARKER);
            pieces.push(Piece {
                display: display_start..text.len(),
                source: range.clone(),
                kind: PieceKind::Replaced,
            });
            skip_until = range.end;
            continue;
        }
        if !active && info.hidden.iter().any(|range| range.start <= start && end <= range.end) {
            pieces.push(Piece {
                display: display_start..display_start,
                source: start..end,
                kind: PieceKind::Hidden,
            });
            continue;
        }
        text.push_str(&line[start..end]);
        push_run(&mut runs, end - start, style);
        match pieces.last_mut() {
            Some(last) if last.kind == PieceKind::Text && last.source.end == start => {
                last.source.end = end;
                last.display.end = text.len();
            }
            _ => pieces.push(Piece {
                display: display_start..text.len(),
                source: start..end,
                kind: PieceKind::Text,
            }),
        }
    }
    if pieces.is_empty() {
        pieces.push(Piece { display: 0..0, source: 0..0, kind: PieceKind::Text });
    }
    DisplayLine { text, runs, pieces }
}

impl DisplayLine {
    /// The source offset for a display offset. Inside text it maps one to one; at the
    /// edge of hidden syntax it stays on the text side, so a click just after a bold
    /// word lands before the closing `**`.
    pub fn source_offset(&self, display: usize) -> usize {
        for piece in &self.pieces {
            match piece.kind {
                PieceKind::Text if piece.display.start <= display && display < piece.display.end => {
                    return piece.source.start + (display - piece.display.start);
                }
                PieceKind::Replaced if piece.display.start <= display && display < piece.display.end => {
                    return piece.source.start;
                }
                _ => {}
            }
        }
        self.pieces
            .iter()
            .rev()
            .find(|piece| piece.kind != PieceKind::Hidden && piece.display.end <= display)
            .map(|piece| piece.source.end)
            .or_else(|| self.pieces.iter().find(|piece| piece.kind == PieceKind::Hidden).map(|piece| piece.source.end))
            .unwrap_or(0)
    }

    /// The display offset for a source offset. Offsets inside hidden syntax collapse
    /// to where it would have been; offsets inside a glyph's syntax go before it.
    pub fn display_offset(&self, source: usize) -> usize {
        for piece in &self.pieces {
            match piece.kind {
                PieceKind::Text if piece.source.start <= source && source <= piece.source.end => {
                    return piece.display.start + (source - piece.source.start);
                }
                PieceKind::Hidden | PieceKind::Replaced if piece.source.start <= source && source < piece.source.end => {
                    return piece.display.start;
                }
                _ => {}
            }
        }
        self.text.len()
    }

    /// Whether this line shows exactly its source, so offsets map one to one.
    pub fn is_identity(&self) -> bool {
        self.pieces.len() == 1 && self.pieces[0].kind == PieceKind::Text
    }
}
