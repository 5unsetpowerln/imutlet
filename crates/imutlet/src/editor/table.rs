//! Tables and callouts in Live Preview. A table the cursor is not in is drawn as a
//! grid: every cell is shaped on its own and placed at column positions shared by
//! the whole table. Callouts are quotes drawn in their kind's colour.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use gpui::{Pixels, ShapedLine, SharedString, TextRun, Window, px};
use imutlet_markdown::{Alignment, CalloutKind, LineKind, display_line};

use super::Editor;
use super::element::RowStyle;
use crate::theme;

/// Space between a cell's text and its borders.
pub(super) const CELL_PAD: f32 = 10.;

/// The column widths of a table, kept until its text or the width changes.
pub(super) struct TableColumns {
    key: u64,
    pub widths: Rc<Vec<Pixels>>,
}

/// How one row of a table that shows as a grid is drawn.
pub(super) struct TableRow {
    /// The x of every column border, from the text's left edge.
    pub edges: Vec<Pixels>,
    /// Each cell's text and its x from the text's left edge.
    pub cells: Vec<(Pixels, ShapedLine)>,
    pub header: bool,
    pub delimiter: bool,
    /// The width the table is shown in; it is drawn cut off at its right.
    pub room: Pixels,
    /// How much wider than `room` the table is, and how far it is scrolled sideways.
    pub overflow: Pixels,
    pub scroll: Pixels,
    /// Whether it is the table's last row, under which a wide table shows how far it
    /// is scrolled.
    pub last: bool,
}

/// The cells of a table row: the text between unescaped pipes, without the outer
/// pipes and the spaces around each cell.
pub(super) fn cell_ranges(text: &str) -> Vec<Range<usize>> {
    let mut pipes = Vec::new();
    let mut escaped = false;
    for (index, c) in text.char_indices() {
        if c == '|' && !escaped {
            pipes.push(index);
        }
        escaped = c == '\\' && !escaped;
    }
    let mut bounds = vec![0];
    for pipe in &pipes {
        bounds.extend([*pipe, pipe + 1]);
    }
    bounds.push(text.len());
    let mut cells: Vec<Range<usize>> = bounds.chunks(2).map(|pair| pair[0]..pair[1]).collect();
    let trimmed = text.trim();
    if trimmed.starts_with('|') && !cells.is_empty() {
        cells.remove(0);
    }
    if trimmed.ends_with('|') && trimmed.len() > 1 && !cells.is_empty() {
        cells.pop();
    }
    cells
        .into_iter()
        .map(|range| {
            let piece = &text[range.clone()];
            let start = range.start + (piece.len() - piece.trim_start().len());
            let end = range.end - (piece.len() - piece.trim_end().len());
            start..end.max(start)
        })
        .collect()
}

/// The runs covering a part of a text, from runs covering all of it.
fn slice_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut sliced = Vec::new();
    let mut offset = 0;
    for run in runs {
        let (start, end) = (offset.max(range.start), (offset + run.len).min(range.end));
        if start < end {
            sliced.push(TextRun { len: end - start, ..run.clone() });
        }
        offset += run.len;
    }
    sliced
}

/// The colour a callout of a kind is drawn in.
pub(super) fn callout_color(kind: CalloutKind) -> theme::Slot {
    match kind {
        CalloutKind::Note | CalloutKind::Info | CalloutKind::Todo => theme::CALLOUT_NOTE,
        CalloutKind::Abstract | CalloutKind::Tip => theme::CALLOUT_TIP,
        CalloutKind::Success => theme::CALLOUT_SUCCESS,
        CalloutKind::Question | CalloutKind::Warning => theme::CALLOUT_WARNING,
        CalloutKind::Failure | CalloutKind::Danger | CalloutKind::Bug => theme::CALLOUT_DANGER,
        CalloutKind::Example => theme::CALLOUT_EXAMPLE,
        CalloutKind::Quote => theme::CALLOUT_QUOTE,
    }
}

impl Editor {
    /// The cells of a table row, shaped, with the header's in bold.
    fn shaped_cells(&self, row: usize, style: &RowStyle, window: &mut Window) -> Vec<ShapedLine> {
        let info = &self.analysis.lines[row];
        let display = display_line(self.document.buffer().line(row), info, false);
        let header = info.table.is_some_and(|table| *self.analysis.tables[table].rows.start() == row);
        let mut runs = self.runs(row, &display, style, false);
        if header {
            for run in &mut runs {
                run.font = run.font.clone().bold();
            }
        }
        cell_ranges(&display.text)
            .into_iter()
            .map(|range| {
                let text = SharedString::from(display.text[range.clone()].to_string());
                window.text_system().shape_line(text, style.font_size, &slice_runs(&runs, range), None)
            })
            .collect()
    }

    /// Works out the column widths of a table, unless they are known for its text.
    pub(super) fn measure_table(&mut self, table: usize, style: &RowStyle, window: &mut Window) {
        let rows = self.analysis.tables[table].rows.clone();
        let mut hasher = DefaultHasher::new();
        for row in rows.clone() {
            self.document.buffer().line(row).hash(&mut hasher);
        }
        f32::from(style.font_size).to_bits().hash(&mut hasher);
        let key = hasher.finish();
        if self.table_columns.get(&table).is_some_and(|known| known.key == key) {
            return;
        }
        let mut widths: Vec<Pixels> = Vec::new();
        for row in rows {
            if self.analysis.lines[row].kind == LineKind::TableDelimiter {
                continue;
            }
            for (column, cell) in self.shaped_cells(row, style, window).iter().enumerate() {
                if widths.len() <= column {
                    widths.push(px(0.));
                }
                widths[column] = widths[column].max(cell.width + px(2. * CELL_PAD));
            }
        }
        self.table_columns.insert(table, TableColumns { key, widths: Rc::new(widths) });
    }

    /// How a row of a table that shows as a grid in `room` is drawn, once the table is
    /// measured.
    pub(super) fn table_row(&self, row: usize, style: &RowStyle, room: Pixels, window: &mut Window) -> Option<TableRow> {
        let info = &self.analysis.lines[row];
        let table = info.table?;
        let block = &self.analysis.tables[table];
        let widths = self.table_columns.get(&table)?.widths.clone();
        let mut edges = vec![px(0.)];
        for width in widths.iter() {
            edges.push(*edges.last().unwrap_or(&px(0.)) + *width);
        }
        let delimiter = info.kind == LineKind::TableDelimiter;
        let cells = if delimiter {
            Vec::new()
        } else {
            self.shaped_cells(row, style, window)
                .into_iter()
                .zip(widths.iter().enumerate())
                .map(|(cell, (column, width))| {
                    let room = *width - px(2. * CELL_PAD) - cell.width;
                    let shift = match block.alignments.get(column).copied().unwrap_or_default() {
                        Alignment::Left => px(0.),
                        Alignment::Center => room / 2.,
                        Alignment::Right => room,
                    };
                    (edges[column] + px(CELL_PAD) + shift, cell)
                })
                .collect()
        };
        // The last border is a pixel wide.
        let overflow = (*edges.last().unwrap_or(&px(0.)) + px(1.) - room).max(px(0.));
        let scroll = self.table_scroll.get(&table).copied().unwrap_or_default().max(px(0.)).min(overflow);
        Some(TableRow { edges, cells, header: *block.rows.start() == row, delimiter, room, overflow, scroll, last: *block.rows.end() == row })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(text: &str) -> Vec<&str> {
        cell_ranges(text).into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn splits_rows_into_trimmed_cells() {
        assert_eq!(cells("| a | b  |c|"), ["a", "b", "c"]);
        assert_eq!(cells("a | b"), ["a", "b"]);
        assert_eq!(cells("| x \\| y | z |"), ["x \\| y", "z"]);
        assert_eq!(cells("|  | z |"), ["", "z"]);
        assert_eq!(cells("| \u{8868} |"), ["\u{8868}"]);
    }
}
