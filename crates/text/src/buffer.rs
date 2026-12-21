use std::ops::Range;

/// The text of a document, with a table of where each line starts in bytes and in
/// UTF-16 code units, so rows, byte offsets and the UTF-16 offsets that input methods
/// use convert without scanning the whole text. Lines are separated by '\n' only.
#[derive(Clone, Debug)]
pub struct Buffer {
    text: String,
    /// Byte offset of the start of each line. The first is always 0.
    line_starts: Vec<usize>,
    /// UTF-16 offset of the start of each line.
    line_starts_utf16: Vec<usize>,
    len_utf16: usize,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl Buffer {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        let mut line_starts_utf16 = vec![0];
        let mut utf16 = 0;
        for (index, ch) in text.char_indices() {
            utf16 += ch.len_utf16();
            if ch == '\n' {
                line_starts.push(index + 1);
                line_starts_utf16.push(utf16);
            }
        }
        Self {
            text,
            line_starts,
            line_starts_utf16,
            len_utf16: utf16,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn len_utf16(&self) -> usize {
        self.len_utf16
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// The byte range of a line, without its '\n'.
    pub fn line_range(&self, row: usize) -> Range<usize> {
        let start = self.line_starts[row];
        let end = self
            .line_starts
            .get(row + 1)
            .map_or(self.text.len(), |next| next - 1);
        start..end
    }

    pub fn line(&self, row: usize) -> &str {
        &self.text[self.line_range(row)]
    }

    pub fn line_start(&self, row: usize) -> usize {
        self.line_starts[row]
    }

    /// The row holding a byte offset. An offset just after a '\n' belongs to the next row.
    pub fn row_for_offset(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&start| start <= offset) - 1
    }

    /// Clamps an offset into the text and moves it back to a char boundary.
    pub fn clip(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        let offset = self.clip(offset);
        let row = self.row_for_offset(offset);
        self.line_starts_utf16[row] + utf16_len(&self.text[self.line_starts[row]..offset])
    }

    /// The byte offset of a UTF-16 offset. One that falls inside a surrogate pair
    /// moves back to the start of its char.
    pub fn offset_from_utf16(&self, offset_utf16: usize) -> usize {
        if offset_utf16 >= self.len_utf16 {
            return self.text.len();
        }
        let row = self.line_starts_utf16.partition_point(|&start| start <= offset_utf16) - 1;
        let mut utf16 = self.line_starts_utf16[row];
        let start = self.line_starts[row];
        for (index, ch) in self.text[start..].char_indices() {
            let next = utf16 + ch.len_utf16();
            if next > offset_utf16 {
                return start + index;
            }
            utf16 = next;
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    /// Replaces a byte range with new text. Only the line table entries from the
    /// edited row on are touched: those after the edit are shifted, not rescanned.
    pub fn replace(&mut self, range: Range<usize>, new_text: &str) {
        assert!(
            range.start <= range.end && range.end <= self.text.len(),
            "replace range {range:?} is outside a text of {} bytes",
            self.text.len()
        );
        assert!(
            self.text.is_char_boundary(range.start) && self.text.is_char_boundary(range.end),
            "replace range {range:?} splits a char"
        );
        let start_row = self.row_for_offset(range.start);
        let end_row = self.row_for_offset(range.end);
        let start_utf16 = self.offset_to_utf16(range.start);
        let byte_delta = new_text.len() as isize - range.len() as isize;
        let utf16_delta = utf16_len(new_text) as isize - utf16_len(&self.text[range.clone()]) as isize;

        let tail: Vec<(usize, usize)> = (end_row + 1..self.line_starts.len())
            .map(|row| {
                (
                    shift(self.line_starts[row], byte_delta),
                    shift(self.line_starts_utf16[row], utf16_delta),
                )
            })
            .collect();
        self.line_starts.truncate(start_row + 1);
        self.line_starts_utf16.truncate(start_row + 1);
        let mut utf16 = start_utf16;
        for (index, ch) in new_text.char_indices() {
            utf16 += ch.len_utf16();
            if ch == '\n' {
                self.line_starts.push(range.start + index + 1);
                self.line_starts_utf16.push(utf16);
            }
        }
        for (start, start_utf16) in tail {
            self.line_starts.push(start);
            self.line_starts_utf16.push(start_utf16);
        }
        self.text.replace_range(range, new_text);
        self.len_utf16 = shift(self.len_utf16, utf16_delta);
    }
}

pub(crate) fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

fn shift(value: usize, delta: isize) -> usize {
    (value as isize + delta) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_tables_match_fresh(buffer: &Buffer) {
        let fresh = Buffer::new(buffer.text());
        assert_eq!(buffer.line_starts, fresh.line_starts, "byte starts of {:?}", buffer.text());
        assert_eq!(buffer.line_starts_utf16, fresh.line_starts_utf16, "utf16 starts of {:?}", buffer.text());
        assert_eq!(buffer.len_utf16, fresh.len_utf16);
    }

    #[test]
    fn rows_and_line_ranges() {
        let buffer = Buffer::new("# \u{898b}\u{51fa}\u{3057}\n\nbody\n");
        assert_eq!(buffer.line_count(), 4);
        assert_eq!(buffer.line(0), "# \u{898b}\u{51fa}\u{3057}");
        assert_eq!(buffer.line(1), "");
        assert_eq!(buffer.line(2), "body");
        assert_eq!(buffer.line(3), "");
        assert_eq!(buffer.row_for_offset(0), 0);
        assert_eq!(buffer.row_for_offset(buffer.line_start(2)), 2);
        assert_eq!(buffer.row_for_offset(buffer.len()), 3);
    }

    #[test]
    fn edits_keep_line_tables_equal_to_a_fresh_scan() {
        let mut buffer = Buffer::new("alpha\n\u{3b2}eta\n\u{1f642}gamma\ndelta");
        // Ranges are clipped to char boundaries, so some of them land inside multi-byte chars on purpose.
        let edits: [(Range<usize>, &str); 6] = [
            (0..0, "start\n"),
            (6..6, "x"),
            (4..14, ""),
            (2..3, "\n\n\u{6f22}\u{5b57}\n"),
            (0..0, ""),
            (5..9, "\u{1f600}\n"),
        ];
        for (range, text) in edits {
            let range = buffer.clip(range.start)..buffer.clip(range.end);
            buffer.replace(range, text);
            assert_tables_match_fresh(&buffer);
        }
        buffer.replace(0..buffer.len(), "");
        assert_tables_match_fresh(&buffer);
        assert_eq!(buffer.line_count(), 1);
    }

    #[test]
    fn utf16_round_trips_with_emoji_and_kanji() {
        let buffer = Buffer::new("e\u{1f642}\u{6f22}\n\u{5b57}z");
        // UTF-16 units: e 1, the emoji 2 (a surrogate pair), each kanji 1, newline 1, z 1
        assert_eq!(buffer.len_utf16(), 7);
        let offsets: Vec<usize> = (0..=buffer.len()).filter(|&o| buffer.text().is_char_boundary(o)).collect();
        for offset in offsets {
            assert_eq!(buffer.offset_from_utf16(buffer.offset_to_utf16(offset)), offset);
        }
        assert_eq!(buffer.offset_to_utf16(5), 3); // after the emoji
        // Inside the surrogate pair of the emoji moves back to its start.
        assert_eq!(buffer.offset_from_utf16(2), 1);
        assert_eq!(buffer.offset_from_utf16(99), buffer.len());
        assert_eq!(buffer.range_from_utf16(&(4..6)), 8..12);
    }
}
