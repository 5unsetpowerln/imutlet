//! Tabs at the head of a line indent it as a whole. A run of lines that start with
//! the same number of tabs is read as a note of its own, shifted right by that many
//! steps, so whatever follows the tabs (a heading, an image, a list, a code block, a
//! table) means what it would at the left edge. Spaces keep their markdown meaning.

use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::Options;

/// The most steps a line is indented; tabs past them stay in its text.
const MAX_LEVEL: usize = 16;

/// The parser options of every reading of a note. Front matter is read only at the
/// start of the note, not at the start of a block after it.
pub(crate) fn options(front_matter: bool) -> Options {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
        | Options::ENABLE_WIKILINKS;
    if front_matter { options | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS } else { options }
}

/// A run of rows of a note read as a note of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Block<'a> {
    /// The rows of the note it covers.
    pub rows: Range<usize>,
    /// How many steps its rows are indented.
    pub level: usize,
    /// Its rows without the tabs that indent them, joined by line breaks.
    pub text: Cow<'a, str>,
    /// For each row: where it starts in `text`, where it starts in the note, and how
    /// many tabs were taken off its head.
    lines: Vec<(usize, usize, usize)>,
}

impl Block<'_> {
    /// Whether it starts the note, where front matter may be.
    pub fn first(&self) -> bool {
        self.rows.start == 0
    }

    /// How many tabs were taken off the head of its `index`th row.
    pub fn tabs(&self, index: usize) -> usize {
        self.lines[index].2
    }

    /// The offset in the note of an offset in its text.
    pub fn source(&self, offset: usize) -> usize {
        let index = self.lines.partition_point(|line| line.0 <= offset) - 1;
        let (start, source, tabs) = self.lines[index];
        source + tabs + (offset - start)
    }

    /// Like `source`, but the start of a row stays before the tabs taken off it, so
    /// that a range of whole rows covers them.
    pub fn source_edge(&self, offset: usize) -> usize {
        let index = self.lines.partition_point(|line| line.0 <= offset) - 1;
        let (start, source, _) = self.lines[index];
        if offset == start { source } else { self.source(offset) }
    }
}

fn leading_tabs(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b'\t').count().min(MAX_LEVEL)
}

fn strip_tabs(line: &str, most: usize) -> &str {
    &line[leading_tabs(line).min(most)..]
}

/// The character and length of the fence a line opens, after up to three spaces.
fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let mark = *rest.as_bytes().first().filter(|b| matches!(b, b'`' | b'~'))?;
    let count = rest.bytes().take_while(|&b| b == mark).count();
    (count >= 3 && !(mark == b'`' && rest[count..].contains('`'))).then_some((mark, count))
}

fn closes_fence(line: &str, (mark, count): (u8, usize)) -> bool {
    let rest = line.trim_start_matches(' ');
    let length = rest.bytes().take_while(|&b| b == mark).count();
    line.len() - rest.len() <= 3 && length >= count && rest[length..].trim().is_empty()
}

/// Display math opened on a line of its own and not closed on it.
fn opens_math(line: &str) -> bool {
    line.trim_start().strip_prefix("$$").is_some_and(|rest| !rest.contains("$$"))
}

/// The level of each row. A row is at the level of its tabs; a code block, display
/// math and front matter keep all their rows at the level they open at, whatever their
/// lines start with; and a blank row takes the lower level of the rows around it, so
/// it stays inside a block only between rows of that block.
fn levels(lines: &[&str]) -> Vec<usize> {
    let mut levels: Vec<Option<usize>> = vec![None; lines.len()];
    let mut row = 0;
    if lines.first().is_some_and(|line| line.trim_end() == "---")
        && let Some(close) = lines.iter().skip(1).position(|line| matches!(line.trim_end(), "---" | "..."))
    {
        levels[..close + 2].fill(Some(0));
        row = close + 2;
    }
    while row < lines.len() {
        let line = lines[row];
        if line.trim().is_empty() {
            row += 1;
            continue;
        }
        let level = leading_tabs(line);
        let content = &line[level..];
        let end = if let Some(fence) = opening_fence(content) {
            let close = (row + 1..lines.len()).find(|&next| closes_fence(strip_tabs(lines[next], level), fence));
            close.unwrap_or(lines.len() - 1)
        } else if opens_math(content) {
            // Display math is inline: a blank line ends its paragraph, and it with it.
            let close = (row + 1..lines.len()).find(|&next| lines[next].contains("$$") || lines[next].trim().is_empty());
            close.filter(|&next| !lines[next].trim().is_empty()).unwrap_or(row)
        } else {
            row
        };
        levels[row..=end].fill(Some(level));
        row = end + 1;
    }
    let mut before = 0;
    let mut result = vec![0; lines.len()];
    for row in 0..lines.len() {
        match levels[row] {
            Some(level) => before = level,
            None => {
                let after = levels[row..].iter().flatten().next().copied().unwrap_or(0);
                result[row] = before.min(after);
                continue;
            }
        }
        result[row] = before;
    }
    result
}

/// The note's blocks, in order, covering all its rows. A note without tabs at the
/// head of its lines is one block of its own text.
pub(crate) fn blocks(text: &str) -> Vec<Block<'_>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let levels = levels(&lines);
    let mut blocks = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    while start < lines.len() {
        let level = levels[start];
        let end = (start..lines.len()).find(|&row| levels[row] != level).unwrap_or(lines.len());
        let begin = offset;
        let mut owned = String::new();
        let mut rows = Vec::with_capacity(end - start);
        for line in &lines[start..end] {
            let tabs = leading_tabs(line).min(level);
            if !rows.is_empty() {
                owned.push('\n');
            }
            rows.push((owned.len(), offset, tabs));
            owned.push_str(&line[tabs..]);
            offset += line.len() + 1;
        }
        let stripped = rows.iter().any(|row| row.2 > 0);
        let text = if stripped { Cow::Owned(owned) } else { Cow::Borrowed(&text[begin..(offset - 1).min(text.len())]) };
        blocks.push(Block { rows: start..end, level, text, lines: rows });
        start = end;
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(text: &str) -> Vec<(Range<usize>, usize, String)> {
        blocks(text).into_iter().map(|block| (block.rows, block.level, block.text.into_owned())).collect()
    }

    #[test]
    fn a_note_without_tabs_is_one_block_of_its_text() {
        let text = "# Title\n\n    code\n- item\n";
        let blocks = blocks(text);
        assert_eq!(blocks.len(), 1);
        assert!(matches!(blocks[0].text, Cow::Borrowed(t) if t == text));
    }

    #[test]
    fn rows_with_the_same_tabs_make_a_block_without_them() {
        let text = "Top\n\t![[a.png]]\n\t## Sub\n\n\tmore\n\t\tdeep\nback\n";
        assert_eq!(
            shape(text),
            vec![
                (0..1, 0, "Top".to_string()),
                (1..5, 1, "![[a.png]]\n## Sub\n\nmore".to_string()),
                (5..6, 2, "deep".to_string()),
                (6..8, 0, "back\n".to_string()),
            ]
        );
    }

    #[test]
    fn a_blank_row_takes_the_lower_level_around_it() {
        assert_eq!(shape("\tA\n\nB"), vec![(0..1, 1, "A".to_string()), (1..3, 0, "\nB".to_string())]);
        assert_eq!(shape("A\n\n\tB"), vec![(0..2, 0, "A\n".to_string()), (2..3, 1, "B".to_string())]);
    }

    #[test]
    fn code_blocks_math_and_front_matter_stay_whole() {
        let text = "---\ntitle: x\n---\n```\n\tcode\n```\n\t~~~\n\t\tinner\n\n\t~~~\n$$\n\tx^2\n$$";
        assert_eq!(
            shape(text),
            vec![
                (0..6, 0, "---\ntitle: x\n---\n```\n\tcode\n```".to_string()),
                (6..10, 1, "~~~\n\tinner\n\n~~~".to_string()),
                (10..13, 0, "$$\n\tx^2\n$$".to_string()),
            ]
        );
    }

    #[test]
    fn offsets_map_back_to_the_note() {
        let text = "a\n\t\tbc\n\t\td";
        let blocks = blocks(text);
        let block = &blocks[1];
        assert_eq!(block.text, "bc\nd");
        assert_eq!(block.tabs(0), 2);
        assert_eq!(block.source(0), 4);
        assert_eq!(block.source(1), 5);
        assert_eq!(block.source(3), 9);
        assert_eq!(block.source_edge(3), 7);
        assert_eq!(block.source_edge(1), 5);
    }
}
