//! Folding: a heading hides the rows up to the next heading of its level or higher,
//! and a list item hides the more indented rows under it. A fold is kept by its
//! row and the row's text, and found again near there after edits move it.

use gpui::{Context, Window};
use imutlet_markdown::LineKind;

use super::Editor;

/// How far from its row a fold's line is looked for after an edit moved it.
const SEARCH: usize = 200;

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn is_list_item(line: &str) -> bool {
    let rest = line.trim_start();
    if rest.starts_with(['-', '*', '+']) && rest[1..].starts_with(' ') {
        return true;
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && rest[digits..].starts_with(['.', ')']) && rest[digits + 1..].starts_with(' ')
}

/// The last row a fold at `row` hides, when it hides any.
pub(super) fn fold_end(lines: &[&str], kinds: &[LineKind], row: usize) -> Option<usize> {
    let last = match kinds.get(row)? {
        LineKind::Heading(level) => {
            let next = (row + 1..lines.len()).find(|&other| matches!(kinds[other], LineKind::Heading(found) if found <= *level));
            let mut last = next.map_or(lines.len() - 1, |next| next - 1);
            // Blank rows before the next heading stay, as the gap above it.
            while last > row && lines[last].trim().is_empty() && next.is_some() {
                last -= 1;
            }
            last
        }
        LineKind::Text if is_list_item(lines[row]) => {
            let own = indent(lines[row]);
            let mut last = row;
            for (other, line) in lines.iter().enumerate().skip(row + 1) {
                if line.trim().is_empty() {
                    continue;
                }
                if indent(line) <= own {
                    break;
                }
                last = other;
            }
            last
        }
        _ => return None,
    };
    (last > row).then_some(last)
}

impl Editor {
    fn fold_lines(&self) -> (Vec<&str>, Vec<LineKind>) {
        let buffer = self.document.buffer();
        let lines = (0..buffer.line_count()).map(|row| buffer.line(row)).collect();
        let kinds = self.analysis.lines.iter().map(|info| info.kind.clone()).collect();
        (lines, kinds)
    }

    /// The last row a fold at `row` would hide.
    pub(super) fn foldable(&self, row: usize) -> Option<usize> {
        let (lines, kinds) = self.fold_lines();
        fold_end(&lines, &kinds, row)
    }

    /// Which rows are hidden by folds. Folds whose line moved are found again near
    /// their row; those whose line is gone or no longer folds are dropped, and so
    /// are those hiding the cursor, so that it is always shown.
    pub(super) fn hidden_rows(&mut self) -> Vec<bool> {
        let (lines, kinds) = self.fold_lines();
        let head_row = self.document.buffer().row_for_offset(self.document.selection().head);
        let mut kept = Vec::new();
        let mut hidden = vec![false; lines.len()];
        for (row, text) in &self.folds {
            let found = (0..=SEARCH).find_map(|distance| {
                [row.checked_sub(distance), Some(row + distance)]
                    .into_iter()
                    .flatten()
                    .find(|&other| lines.get(other) == Some(&text.as_str()))
            });
            // A fold whose own line is being typed in stays on it.
            let found = found.or((*row == head_row).then_some(*row));
            let Some(row) = found else {
                continue;
            };
            let Some(last) = fold_end(&lines, &kinds, row) else {
                continue;
            };
            if (row + 1..=last).contains(&head_row) {
                continue;
            }
            hidden[row + 1..=last].iter_mut().for_each(|row| *row = true);
            kept.push((row, lines[row].to_string()));
        }
        self.folds = kept;
        hidden
    }

    pub(super) fn is_folded(&self, row: usize) -> bool {
        self.folds.iter().any(|(folded, _)| *folded == row)
    }

    pub(super) fn toggle_fold(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_folded(row) {
            self.folds.retain(|(folded, _)| *folded != row);
        } else if self.foldable(row).is_some() {
            let text = self.document.buffer().line(row).to_string();
            self.folds.push((row, text));
            // The cursor leaves what is hidden for the folded line.
            let head = self.document.selection().head;
            let buffer = self.document.buffer();
            let head_row = buffer.row_for_offset(head);
            if head_row > row && self.foldable(row).is_some_and(|last| head_row <= last) {
                let end = buffer.line_start(row) + buffer.line(row).len();
                self.move_to(end, false, window, cx);
            }
        }
        cx.notify();
    }

    /// Folds or unfolds the heading or list item the cursor is on, or the nearest
    /// heading above it.
    pub(super) fn toggle_fold_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let buffer = self.document.buffer();
        let head_row = buffer.row_for_offset(self.document.selection().head);
        let row = (0..=head_row).rev().find(|&row| self.is_folded(row) || self.foldable(row).is_some_and(|last| last >= head_row));
        if let Some(row) = row {
            self.toggle_fold(row, window, cx);
        }
    }

    pub(super) fn fold_all(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.folds.clear();
        if fold {
            let (lines, kinds) = self.fold_lines();
            let folds: Vec<(usize, String)> =
                (0..lines.len()).filter(|&row| fold_end(&lines, &kinds, row).is_some()).map(|row| (row, lines[row].to_string())).collect();
            let head = self.document.selection().head;
            let buffer = self.document.buffer();
            let head_row = buffer.row_for_offset(head);
            // Keep the cursor shown: move it to the first row, which no fold hides.
            if folds.iter().any(|(row, _)| *row < head_row) {
                self.document.set_selection(imutlet_text::Selection::new(0, 0));
            }
            self.folds = folds;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(text: &str, kinds: &[LineKind]) -> Vec<Option<usize>> {
        let lines: Vec<&str> = text.split('\n').collect();
        (0..lines.len()).map(|row| fold_end(&lines, kinds, row)).collect()
    }

    #[test]
    fn headings_fold_to_the_next_of_their_level() {
        use LineKind::{Heading, Text};
        let text = "# A\ntext\n## B\nmore\n\n# C\nlast";
        let kinds = [Heading(1), Text, Heading(2), Text, Text, Heading(1), Text];
        assert_eq!(ends(text, &kinds), vec![Some(3), None, Some(3), None, None, Some(6), None]);
    }

    #[test]
    fn list_items_fold_their_indented_rows() {
        let text = "- a\n  - b\n    c\n\n  - d\n- e\nplain";
        let kinds = vec![LineKind::Text; 7];
        assert_eq!(ends(text, &kinds), vec![Some(4), Some(2), None, None, None, None, None]);
    }
}
