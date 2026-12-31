use std::ops::{BitOr, Range, RangeInclusive};

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};

use crate::blocks::{Block, blocks, options};

use crate::properties::{PropertyLine, property_line};
use crate::{BULLET, TASK_DONE, TASK_OPEN};

/// Inline styles, combined as bit flags because they nest (a link in bold in a quote).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style(u16);

impl Style {
    pub const PLAIN: Style = Style(0);
    pub const BOLD: Style = Style(1 << 0);
    pub const ITALIC: Style = Style(1 << 1);
    pub const STRIKE: Style = Style(1 << 2);
    pub const CODE: Style = Style(1 << 3);
    pub const LINK: Style = Style(1 << 4);
    /// Markdown syntax, shown dimmed on the line that holds the cursor.
    pub const MARKER: Style = Style(1 << 5);
    pub const TAG: Style = Style(1 << 6);
    pub const HIGHLIGHT: Style = Style(1 << 7);
    pub const MATH: Style = Style(1 << 8);
    pub const HTML: Style = Style(1 << 9);
    /// A bullet glyph or the number of an ordered list item.
    pub const LIST_MARKER: Style = Style(1 << 10);
    pub const QUOTE: Style = Style(1 << 11);
    /// The key of a front matter property.
    pub const PROPERTY: Style = Style(1 << 12);

    pub fn contains(self, other: Style) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for Style {
    type Output = Style;

    fn bitor(self, other: Style) -> Style {
        Style(self.0 | other.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LineKind {
    /// Paragraphs, list items and blank lines.
    #[default]
    Text,
    Heading(u8),
    /// The ``` or ~~~ line that opens a fenced code block.
    FenceOpen,
    FenceClose,
    /// A line of code inside a code block.
    Code,
    Rule,
    Table,
    /// The `|---|:---:|` row under a table's header.
    TableDelimiter,
    /// The YAML front matter, with its --- lines.
    Frontmatter,
    /// The === or --- line under a setext heading.
    SetextUnderline,
}

/// An image in a line. `range` is relative to the start of the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    pub source: String,
    pub range: Range<usize>,
    /// `![[file.png]]` rather than `![alt](file.png)`.
    pub wiki: bool,
    /// The size written after `|`: `![[file.png|200]]`, `![alt|200x100](file.png)`.
    pub size: Option<ImageSize>,
}

/// An image's size as an embed asks for it, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageSize {
    pub width: u32,
    pub height: Option<u32>,
}

/// The size at the end of an embed's text: "200", "200x100", or "alt|200".
fn image_size(text: &str) -> Option<ImageSize> {
    let last = text.rsplit('|').next()?.trim();
    let (width, height) = match last.split_once('x') {
        Some((width, height)) => (width, Some(height.parse::<u32>().ok()?)),
        None => (last, None),
    };
    let width = width.parse::<u32>().ok().filter(|width| *width > 0)?;
    Some(ImageSize { width, height: height.filter(|height| *height > 0) })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRef {
    pub target: String,
    pub range: Range<usize>,
    pub wiki: bool,
}

/// How a table column's cells are aligned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableBlock {
    /// Every row of the table: the header, the delimiter row and the body.
    pub rows: RangeInclusive<usize>,
    pub alignments: Vec<Alignment>,
}

/// The kinds of callout drawn in their own colours; other names are
/// drawn as notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Abstract,
    Info,
    Todo,
    Tip,
    Success,
    Question,
    Warning,
    Failure,
    Danger,
    Bug,
    Example,
    Quote,
}

impl CalloutKind {
    pub fn from_name(name: &str) -> CalloutKind {
        match name.to_ascii_lowercase().as_str() {
            "abstract" | "summary" | "tldr" => CalloutKind::Abstract,
            "info" => CalloutKind::Info,
            "todo" => CalloutKind::Todo,
            "tip" | "hint" | "important" => CalloutKind::Tip,
            "success" | "check" | "done" => CalloutKind::Success,
            "question" | "help" | "faq" => CalloutKind::Question,
            "warning" | "caution" | "attention" => CalloutKind::Warning,
            "failure" | "fail" | "missing" => CalloutKind::Failure,
            "danger" | "error" => CalloutKind::Danger,
            "bug" => CalloutKind::Bug,
            "example" => CalloutKind::Example,
            "quote" | "cite" => CalloutKind::Quote,
            _ => CalloutKind::Note,
        }
    }

    /// The title shown when the callout gives none.
    pub fn label(self) -> &'static str {
        match self {
            CalloutKind::Note => "Note",
            CalloutKind::Abstract => "Abstract",
            CalloutKind::Info => "Info",
            CalloutKind::Todo => "Todo",
            CalloutKind::Tip => "Tip",
            CalloutKind::Success => "Success",
            CalloutKind::Question => "Question",
            CalloutKind::Warning => "Warning",
            CalloutKind::Failure => "Failure",
            CalloutKind::Danger => "Danger",
            CalloutKind::Bug => "Bug",
            CalloutKind::Example => "Example",
            CalloutKind::Quote => "Quote",
        }
    }
}

/// A line of a callout: its kind, and whether it is the title line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalloutLine {
    pub kind: CalloutKind,
    pub title: bool,
}

/// The `[ ]` or `[x]` of a task item, relative to the start of the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRef {
    pub range: Range<usize>,
    pub checked: bool,
}

/// A front matter line's place in the box of properties it is drawn as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PropertyRow {
    /// The opening `---`, shown as the box's label.
    Open,
    Body,
    /// The closing `---`, hidden.
    Close,
}

/// A line of a list item: the line that starts it, or one that continues it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListLine {
    /// How deep the item's list is nested: 1 for a list not in another one.
    pub depth: u8,
    /// The bytes of the line's list indentation: up to the item's marker, or as
    /// much of that as a continuing line has.
    pub indent: usize,
    /// Whether the line starts its item, and so holds its marker.
    pub item: bool,
}

/// How far a line is shifted by the tabs at its head: the block of lines it is read
/// in, without those tabs, as a note of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Indent {
    /// How many steps right its block is.
    pub level: u8,
    /// How many tabs at its head were taken off to read it. Fewer than `level` only on
    /// a blank line, or on a line of a code block or math whose own text starts with
    /// fewer tabs.
    pub tabs: u8,
}

/// What one source line looks like. Ranges are byte ranges relative to the line start.
#[derive(Clone, Debug, Default)]
pub struct LineInfo {
    pub kind: LineKind,
    /// How far the tabs at its head shift the line as a whole.
    pub indent: Indent,
    pub quote_depth: u8,
    /// The callout this line belongs to, when its quote opens with `[!kind]`.
    pub callout: Option<CalloutLine>,
    /// Where the line sits in the box of properties front matter is drawn as.
    pub property_row: Option<PropertyRow>,
    /// The table this line belongs to, as an index into `Analysis::tables`.
    pub table: Option<usize>,
    /// Where the line sits in a list, when it starts or continues an item.
    pub list: Option<ListLine>,
    /// The code block this line belongs to, as an index into `Analysis::code_blocks`.
    pub code_block: Option<usize>,
    /// The drawing this line belongs to, as an index into `Analysis::drawings`.
    pub drawing: Option<usize>,
    /// Styled ranges. They may overlap; overlapping styles combine.
    pub spans: Vec<(Range<usize>, Style)>,
    /// Syntax hidden while the cursor is not on the line.
    pub hidden: Vec<Range<usize>>,
    /// Syntax shown as a glyph while the cursor is not on the line.
    pub replacements: Vec<(Range<usize>, &'static str)>,
    pub images: Vec<ImageRef>,
    pub links: Vec<LinkRef>,
    pub task: Option<TaskRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeBlock {
    pub language: Option<String>,
    /// Every row of the block, its fences included.
    pub rows: RangeInclusive<usize>,
    /// The byte range of the code in the document, without the fences.
    pub content: Range<usize>,
}

/// What a drawing is drawn from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawingKind {
    Mermaid,
    Math,
}

/// A block shown as a picture while the cursor is outside it: a mermaid code block,
/// or display math on lines of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawing {
    pub kind: DrawingKind,
    pub rows: RangeInclusive<usize>,
    /// What is drawn: the code without its fences, the math without its `$$`.
    pub source: String,
}

#[derive(Clone, Debug, Default)]
pub struct Analysis {
    pub lines: Vec<LineInfo>,
    pub code_blocks: Vec<CodeBlock>,
    pub drawings: Vec<Drawing>,
    pub tables: Vec<TableBlock>,
    pub frontmatter: Option<RangeInclusive<usize>>,
}

impl Analysis {
    /// The rows shown as raw markdown when the selection covers `rows`: the rows
    /// themselves, widened to whole code blocks, tables and front matter, whose rows
    /// make sense only together.
    pub fn active_rows(&self, rows: RangeInclusive<usize>) -> RangeInclusive<usize> {
        let mut start = *rows.start();
        let mut end = *rows.end();
        let blocks = self.code_blocks.iter().map(|block| block.rows.clone()).chain(self.drawings.iter().map(|drawing| drawing.rows.clone()));
        let tables = self.tables.iter().map(|table| table.rows.clone());
        for block in blocks.chain(tables).chain(self.frontmatter.clone()) {
            if *block.start() <= end && start <= *block.end() {
                start = start.min(*block.start());
                end = end.max(*block.end());
            }
        }
        start..=end
    }
}

/// How a note is shown: each block of lines indented with tabs is read without them,
/// as a note of its own.
pub fn analyze(text: &str) -> Analysis {
    let blocks = blocks(text);
    if let [block] = blocks.as_slice()
        && block.level == 0
    {
        return analyze_block(text, true);
    }
    let mut analysis = Analysis::default();
    for block in &blocks {
        analysis.append(analyze_block(&block.text, block.first()), block);
    }
    analysis
}

impl Analysis {
    /// Adds what a block's text shows, its rows and ranges moved to where they are in
    /// the note.
    fn append(&mut self, part: Analysis, block: &Block) {
        let first = block.rows.start;
        let rows = |range: RangeInclusive<usize>| range.start() + first..=range.end() + first;
        let (code_blocks, drawings, tables) = (self.code_blocks.len(), self.drawings.len(), self.tables.len());
        for (index, mut line) in part.lines.into_iter().enumerate() {
            let tabs = block.tabs(index);
            line.shift(tabs);
            line.indent = Indent { level: block.level as u8, tabs: tabs as u8 };
            line.code_block = line.code_block.map(|block| block + code_blocks);
            line.drawing = line.drawing.map(|drawing| drawing + drawings);
            line.table = line.table.map(|table| table + tables);
            self.lines.push(line);
        }
        self.code_blocks.extend(part.code_blocks.into_iter().map(|code| CodeBlock {
            rows: rows(code.rows.clone()),
            content: block.source_edge(code.content.start)..block.source_edge(code.content.end),
            ..code
        }));
        self.drawings.extend(part.drawings.into_iter().map(|drawing| Drawing { rows: rows(drawing.rows.clone()), ..drawing }));
        self.tables.extend(part.tables.into_iter().map(|table| TableBlock { rows: rows(table.rows.clone()), ..table }));
        if let Some(frontmatter) = part.frontmatter {
            self.frontmatter = Some(rows(frontmatter));
        }
    }
}

impl LineInfo {
    /// Moves its ranges `by` bytes right, for a line read without the tabs at its head.
    fn shift(&mut self, by: usize) {
        if by == 0 {
            return;
        }
        let moved = |range: &Range<usize>| range.start + by..range.end + by;
        self.spans.iter_mut().for_each(|(range, _)| *range = moved(range));
        self.hidden.iter_mut().for_each(|range| *range = moved(range));
        self.replacements.iter_mut().for_each(|(range, _)| *range = moved(range));
        self.images.iter_mut().for_each(|image| image.range = moved(&image.range));
        self.links.iter_mut().for_each(|link| link.range = moved(&link.range));
        if let Some(task) = &mut self.task {
            task.range = moved(&task.range);
        }
        if let Some(list) = &mut self.list {
            list.indent += by;
        }
    }
}

fn analyze_block(text: &str, front_matter: bool) -> Analysis {
    let mut line_starts = vec![0];
    line_starts.extend(text.match_indices('\n').map(|(index, _)| index + 1));
    let mut analyzer = Analyzer {
        text,
        lines: vec![LineInfo::default(); line_starts.len()],
        line_starts,
        code_blocks: Vec::new(),
        drawings: Vec::new(),
        tables: Vec::new(),
        frontmatter: None,
        open: Vec::new(),
        in_code_block: false,
        list_depth: 0,
        items: Vec::new(),
    };
    for (event, range) in Parser::new_ext(text, options(front_matter)).into_offset_iter() {
        analyzer.event(event, range);
    }
    analyzer.broken_math();
    Analysis {
        lines: analyzer.lines,
        code_blocks: analyzer.code_blocks,
        drawings: analyzer.drawings,
        tables: analyzer.tables,
        frontmatter: analyzer.frontmatter,
    }
}

/// How deep a line is quoted, and how many bytes its quote markers take.
fn quote_prefix(line: &str) -> (u8, usize) {
    let bytes = line.as_bytes();
    let mut depth = 0;
    let mut prefix = 0;
    loop {
        let spaces = bytes[prefix..].iter().take(3).take_while(|&&b| b == b' ').count();
        if bytes.get(prefix + spaces) != Some(&b'>') {
            return (depth, prefix);
        }
        depth += 1;
        prefix += spaces + 1;
        if bytes.get(prefix) == Some(&b' ') {
            prefix += 1;
        }
    }
}

/// An open inline container and the extent of what it holds, from which its
/// opening and closing syntax is found: whatever lies outside the content.
struct Open {
    range: Range<usize>,
    inner: Option<Range<usize>>,
    link: Option<(String, bool)>,
}

struct Analyzer<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
    lines: Vec<LineInfo>,
    code_blocks: Vec<CodeBlock>,
    drawings: Vec<Drawing>,
    tables: Vec<TableBlock>,
    frontmatter: Option<RangeInclusive<usize>>,
    open: Vec<Open>,
    in_code_block: bool,
    /// How many lists the parser is in.
    list_depth: u8,
    /// The items the parser is in, innermost last: the row each starts on and its line.
    items: Vec<(usize, ListLine)>,
}

impl Analyzer<'_> {
    fn row(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&start| start <= offset) - 1
    }

    fn line_range(&self, row: usize) -> Range<usize> {
        let start = self.line_starts[row];
        let end = self
            .line_starts
            .get(row + 1)
            .map_or(self.text.len(), |next| next - 1);
        start..end
    }

    /// The last row a range touches: a range that ends just after a '\n' ends on the
    /// row of that '\n'.
    fn last_row(&self, range: &Range<usize>) -> usize {
        self.row(range.end.saturating_sub(1).max(range.start))
    }

    /// Splits a document range into the line-relative pieces it covers.
    fn per_line(&self, range: &Range<usize>) -> Vec<(usize, Range<usize>)> {
        if range.is_empty() {
            return Vec::new();
        }
        (self.row(range.start)..=self.last_row(range))
            .filter_map(|row| {
                let line = self.line_range(row);
                let start = range.start.max(line.start);
                let end = range.end.min(line.end);
                (start < end).then(|| (row, start - line.start..end - line.start))
            })
            .collect()
    }

    fn span(&mut self, range: Range<usize>, style: Style) {
        for (row, relative) in self.per_line(&range) {
            self.lines[row].spans.push((relative, style));
        }
    }

    /// Hides syntax while the line is inactive and dims it while it is active.
    fn marker(&mut self, range: Range<usize>) {
        for (row, relative) in self.per_line(&range) {
            self.lines[row].spans.push((relative.clone(), Style::MARKER));
            self.lines[row].hidden.push(relative);
        }
    }

    fn extend_inner(&mut self, range: &Range<usize>) {
        if let Some(open) = self.open.last_mut() {
            open.inner = Some(match &open.inner {
                Some(inner) => inner.start.min(range.start)..inner.end.max(range.end),
                None => range.clone(),
            });
        }
    }

    fn event(&mut self, event: Event, range: Range<usize>) {
        match event {
            Event::Start(tag) => {
                self.extend_inner(&range);
                if matches!(tag, Tag::List(_)) {
                    self.list_depth += 1;
                }
                self.start(tag, range.clone());
            }
            Event::End(TagEnd::List(_)) => self.list_depth = self.list_depth.saturating_sub(1),
            Event::End(TagEnd::Item) => self.end_item(range),
            Event::End(tag) => self.end(tag),
            Event::Text(_) => {
                self.extend_inner(&range);
                if !self.in_code_block && !self.open.iter().any(|open| open.link.is_some()) {
                    self.scan_text(range);
                }
            }
            Event::Code(_) => {
                self.extend_inner(&range);
                self.span(range.clone(), Style::CODE);
                let ticks = self.text[range.clone()].bytes().take_while(|&b| b == b'`').count();
                if ticks * 2 < range.len() {
                    self.marker(range.start..range.start + ticks);
                    self.marker(range.end - ticks..range.end);
                }
            }
            Event::InlineMath(_) => {
                self.extend_inner(&range);
                self.span(range, Style::MATH);
            }
            Event::DisplayMath(tex) => {
                self.extend_inner(&range);
                self.span(range.clone(), Style::MATH);
                self.display_math(&range, &tex);
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                self.extend_inner(&range);
                self.span(range, Style::HTML);
            }
            Event::FootnoteReference(label) => {
                self.extend_inner(&range);
                // "[^1]" shows as "[1]", and leads to its definition.
                self.span(range.clone(), Style::LINK);
                self.marker(range.start + 1..range.start + 2);
                self.link_on_line(format!("[^{label}]"), &range);
            }
            Event::Rule => {
                let row = self.row(range.start);
                self.lines[row].kind = LineKind::Rule;
                let line = self.line_range(row);
                self.marker(line);
            }
            Event::TaskListMarker(checked) => self.task(range, checked),
            Event::SoftBreak | Event::HardBreak => self.extend_inner(&range),
        }
    }

    fn start(&mut self, tag: Tag, range: Range<usize>) {
        match tag {
            Tag::Heading { level, .. } => self.heading(level as u8, &range),
            Tag::CodeBlock(kind) => self.code_block(kind, &range),
            Tag::BlockQuote(_) => self.block_quote(&range),
            Tag::Item => self.list_item(range.start),
            Tag::Table(alignments) => {
                let rows = self.row(range.start)..=self.last_row(&range);
                let index = self.tables.len();
                for row in rows.clone() {
                    self.lines[row].kind = LineKind::Table;
                    self.lines[row].table = Some(index);
                }
                if *rows.start() < *rows.end() {
                    self.lines[rows.start() + 1].kind = LineKind::TableDelimiter;
                }
                let alignments = alignments
                    .into_iter()
                    .map(|alignment| match alignment {
                        pulldown_cmark::Alignment::Center => Alignment::Center,
                        pulldown_cmark::Alignment::Right => Alignment::Right,
                        _ => Alignment::Left,
                    })
                    .collect();
                self.tables.push(TableBlock { rows, alignments });
            }
            Tag::MetadataBlock(_) => {
                let rows = self.row(range.start)..=self.last_row(&range);
                for row in rows.clone() {
                    self.lines[row].kind = LineKind::Frontmatter;
                }
                self.properties(rows.clone());
                self.frontmatter = Some(rows);
                self.in_code_block = true;
            }
            Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript => self.open.push(Open { range, inner: None, link: None }),
            Tag::FootnoteDefinition(label) => {
                // "[^1]: text" shows as "1. text"; the label leads back to the reference.
                let marker = range.start..range.start + label.len() + 4;
                if self.text.get(marker.clone()) == Some(&format!("[^{label}]:")) {
                    let row = self.row(range.start);
                    let start = self.line_starts[row];
                    self.marker(range.start..range.start + 2);
                    self.span(range.start + 2..range.start + 2 + label.len(), Style::LINK);
                    let colon = marker.end - 2 - start..marker.end - start;
                    self.lines[row].spans.push((colon.clone(), Style::MARKER));
                    self.lines[row].replacements.push((colon, "."));
                    self.link_on_line(format!("[^{label}]:"), &marker);
                }
            }
            Tag::Link { link_type, dest_url, .. } | Tag::Image { link_type, dest_url, .. } => {
                let wiki = matches!(link_type, LinkType::WikiLink { .. });
                self.open.push(Open {
                    range,
                    inner: None,
                    link: Some((dest_url.to_string(), wiki)),
                });
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        let style = match tag {
            TagEnd::Emphasis => Some(Style::ITALIC),
            TagEnd::Strong => Some(Style::BOLD),
            TagEnd::Strikethrough => Some(Style::STRIKE),
            TagEnd::Superscript | TagEnd::Subscript => Some(Style::PLAIN),
            TagEnd::Link => Some(Style::LINK),
            TagEnd::Image => None,
            TagEnd::CodeBlock | TagEnd::MetadataBlock(_) => {
                self.in_code_block = false;
                return;
            }
            _ => return,
        };
        let Some(open) = self.open.pop() else {
            return;
        };
        let range = open.range.clone();
        self.extend_inner(&range);
        let Some(style) = style else {
            // An image: hidden entirely while inactive; the view shows the picture.
            self.marker(range.clone());
            if let Some((source, wiki)) = open.link {
                let row = self.row(range.start);
                let start = self.line_starts[row];
                let end = range.end.min(self.line_range(row).end);
                let size = open.inner.as_ref().and_then(|inner| image_size(&self.text[inner.clone()]));
                self.lines[row].images.push(ImageRef { source, range: range.start - start..end - start, wiki, size });
            }
            return;
        };
        let Some(inner) = open.inner.filter(|inner| !inner.is_empty()) else {
            self.span(range, style);
            return;
        };
        self.span(inner.clone(), style);
        self.marker(range.start..inner.start);
        self.marker(inner.end..range.end);
        if let Some((target, wiki)) = open.link {
            let row = self.row(range.start);
            let start = self.line_starts[row];
            let end = range.end.min(self.line_range(row).end);
            self.lines[row].links.push(LinkRef { target, range: range.start - start..end - start, wiki });
        }
    }

    /// Records a link over `range` on the line it starts on.
    fn link_on_line(&mut self, target: String, range: &Range<usize>) {
        let row = self.row(range.start);
        let start = self.line_starts[row];
        let end = range.end.min(self.line_range(row).end);
        self.lines[row].links.push(LinkRef { target, range: range.start - start..end - start, wiki: false });
    }

    fn heading(&mut self, level: u8, range: &Range<usize>) {
        let first = self.row(range.start);
        let last = self.last_row(range);
        let line = self.line_range(first);
        let text = &self.text[line.clone()];
        let indent = text.len() - text.trim_start_matches(' ').len();
        if text[indent..].starts_with('#') {
            self.lines[first].kind = LineKind::Heading(level);
            let hashes = text[indent..].bytes().take_while(|&b| b == b'#').count();
            let spaces = text[indent + hashes..].bytes().take_while(|&b| b == b' ' || b == b'\t').count();
            self.marker(line.start..line.start + indent + hashes + spaces);
            // An optional closing sequence: " ##" at the end of the line
            let trimmed = text.trim_end();
            let closing = trimmed.bytes().rev().take_while(|&b| b == b'#').count();
            let before = trimmed.len() - closing;
            if closing > 0 && before > indent + hashes && text[..before].ends_with([' ', '\t']) {
                let space_start = text[..before].trim_end().len();
                self.marker(line.start + space_start..line.end);
            }
        } else {
            for row in first..last {
                self.lines[row].kind = LineKind::Heading(level);
            }
            self.lines[last].kind = LineKind::SetextUnderline;
            let underline = self.line_range(last);
            self.marker(underline);
        }
    }

    fn code_block(&mut self, kind: CodeBlockKind, range: &Range<usize>) {
        self.in_code_block = true;
        let first = self.row(range.start);
        let last = self.last_row(range);
        let index = self.code_blocks.len();
        let (language, content_rows) = match kind {
            CodeBlockKind::Fenced(info) => {
                let language = info.split_whitespace().next().map(str::to_string);
                self.lines[first].kind = LineKind::FenceOpen;
                // The block is closed when its last line is a run of at least three of the
                // opening fence's character (` or ~); an unclosed block runs to the end.
                let fence = self.text[self.line_range(first)].trim_start().chars().next().unwrap_or('`');
                let closing = self.text[self.line_range(last)].trim_start();
                let closed = last > first && closing.chars().take_while(|&c| c == fence).count() >= 3;
                if closed {
                    self.lines[last].kind = LineKind::FenceClose;
                }
                let end = if closed { last } else { last + 1 };
                (language, first + 1..end)
            }
            CodeBlockKind::Indented => (None, first..last + 1),
        };
        for row in first..=last {
            self.lines[row].code_block = Some(index);
            let line = self.line_range(row);
            if content_rows.contains(&row) {
                self.lines[row].kind = LineKind::Code;
                self.span(line, Style::CODE);
            } else {
                self.marker(line);
            }
        }
        let content = if content_rows.is_empty() {
            let start = self.line_range(first).end;
            start..start
        } else {
            self.line_starts[content_rows.start]..self.line_range(content_rows.end - 1).end
        };
        if language.as_deref().is_some_and(|language| language.eq_ignore_ascii_case("mermaid")) {
            let source = self.text[content.clone()].to_string();
            self.drawing(DrawingKind::Mermaid, first..=last, source);
        }
        self.code_blocks.push(CodeBlock { language, rows: first..=last, content });
    }

    fn drawing(&mut self, kind: DrawingKind, rows: RangeInclusive<usize>, source: String) {
        if rows.clone().any(|row| self.lines[row].drawing.is_some()) {
            return;
        }
        for row in rows.clone() {
            self.lines[row].drawing = Some(self.drawings.len());
        }
        self.drawings.push(Drawing { kind, rows, source });
    }

    /// Display math is drawn when nothing but space, and the markers of its quote,
    /// shares its lines.
    fn display_math(&mut self, range: &Range<usize>, tex: &str) {
        let (first, last) = (self.row(range.start), self.last_row(range));
        let line_start = self.line_starts[first];
        let prefix = quote_prefix(&self.text[self.line_range(first)]).1;
        let before = self.text.get(line_start + prefix..range.start).unwrap_or("-");
        let after = &self.text[range.end..self.line_range(last).end];
        if !before.trim().is_empty() || !after.trim().is_empty() || tex.trim().is_empty() {
            return;
        }
        // In a quote, the math's lines after the first still hold the quote's markers.
        let source = if self.lines[first].quote_depth > 0 {
            let inner = &self.text[range.clone()];
            let inner = inner.strip_prefix("$$").and_then(|inner| inner.strip_suffix("$$")).unwrap_or(inner);
            inner
                .split('\n')
                .enumerate()
                .map(|(index, line)| if index == 0 { line } else { &line[quote_prefix(line).1..] }.trim_end_matches('\r'))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            tex.to_string()
        };
        self.drawing(DrawingKind::Math, first..=last, source.trim().to_string());
    }

    /// Draws the `$$` blocks the markdown parser leaves broken, as at a blank line: a
    /// line holding only `$$` (after its quote markers) opens a block that the next
    /// such line in the same quote closes. Lines of code, tables, front matter and
    /// math the parser found stay out of it.
    fn broken_math(&mut self) {
        let mut open: Option<(usize, u8)> = None;
        for row in 0..self.lines.len() {
            let info = &self.lines[row];
            let taken = info.code_block.is_some()
                || info.drawing.is_some()
                || info.table.is_some()
                || info.spans.iter().any(|(_, style)| style.contains(Style::MATH))
                || self.frontmatter.as_ref().is_some_and(|rows| rows.contains(&row));
            let line = &self.text[self.line_range(row)];
            let (depth, prefix) = quote_prefix(line);
            let fence = !taken && line[prefix..].trim() == "$$";
            match open {
                Some((first, open_depth)) if depth == open_depth && !taken => {
                    if fence {
                        let source: Vec<&str> = (first + 1..row)
                            .map(|row| {
                                let line = &self.text[self.line_range(row)];
                                line[quote_prefix(line).1..].trim_end_matches('\r')
                            })
                            .collect();
                        let source = source.join("\n");
                        if !source.trim().is_empty() {
                            self.drawing(DrawingKind::Math, first..=row, source.trim().to_string());
                        }
                        open = None;
                    }
                }
                _ => open = fence.then_some((row, depth)),
            }
        }
    }

    fn block_quote(&mut self, range: &Range<usize>) {
        for row in self.row(range.start)..=self.last_row(range) {
            if self.lines[row].quote_depth > 0 {
                continue; // already measured for an outer quote
            }
            let line = self.line_range(row);
            let (depth, prefix) = quote_prefix(&self.text[line.clone()]);
            if depth == 0 {
                continue; // a lazy continuation line
            }
            self.lines[row].quote_depth = depth;
            self.marker(line.start..line.start + prefix);
            self.span(line.start + prefix..line.end, Style::QUOTE);
        }
        self.callout(range);
    }

    /// Front matter is drawn as a box of properties while the cursor is outside it:
    /// the opening `---` is the box's label and the closing one is hidden, keys are
    /// muted, the colon gives way to a wider space, a list's items are joined by
    /// commas, quotes, brackets and dashes are hidden, and tags look like tags.
    fn properties(&mut self, rows: RangeInclusive<usize>) {
        let (first, last) = (*rows.start(), *rows.end());
        let mut tags = false;
        for row in rows {
            let line = self.line_range(row);
            let text = &self.text[line];
            let info = &mut self.lines[row];
            if row == first {
                info.property_row = Some(PropertyRow::Open);
                info.replacements.push((0..text.len(), "Properties"));
                continue;
            }
            if row == last && matches!(text.trim_end(), "---" | "...") {
                info.property_row = Some(PropertyRow::Close);
                info.hidden.push(0..text.len());
                continue;
            }
            info.property_row = Some(PropertyRow::Body);
            match property_line(text) {
                PropertyLine::Entry { key, colon, values, .. } => {
                    tags = matches!(&text[key.clone()], "tags" | "tag");
                    info.spans.push((key, Style::PROPERTY));
                    info.replacements.push((colon..colon + 1, "\u{2002}"));
                    let mut at = colon + 1;
                    for (index, value) in values.into_iter().enumerate() {
                        if value.start > at {
                            if index == 0 {
                                info.hidden.push(at..value.start);
                            } else {
                                info.replacements.push((at..value.start, ", "));
                            }
                        }
                        at = value.end;
                        if tags {
                            info.spans.push((value, Style::TAG));
                        }
                    }
                    if at < text.len() {
                        info.hidden.push(at..text.len());
                    }
                }
                PropertyLine::Item { dash, value } => {
                    let start = value.as_ref().map_or(text.len(), |value| value.start);
                    info.hidden.push(dash..start);
                    if let Some(value) = value {
                        if value.end < text.len() {
                            info.hidden.push(value.end..text.len());
                        }
                        if tags {
                            info.spans.push((value, Style::TAG));
                        }
                    }
                }
                PropertyLine::Other => {}
            }
        }
    }

    /// A quote whose first line opens with `[!kind]` is a callout: the marker is
    /// hidden, and the rest of the line, or the kind's name, is its title.
    fn callout(&mut self, range: &Range<usize>) {
        let first = self.row(range.start);
        if self.lines[first].callout.is_some() || self.lines[first].quote_depth != 1 {
            return;
        }
        let line = self.line_range(first);
        let text = &self.text[line.clone()];
        let content = text.trim_start_matches([' ', '>']);
        let start = line.start + text.len() - content.len();
        let Some(name) = content.strip_prefix("[!").and_then(|rest| rest.split_once(']')).map(|(name, _)| name) else {
            return;
        };
        if name.is_empty() || name.contains(char::is_whitespace) {
            return;
        }
        let kind = CalloutKind::from_name(name);
        let mut marker_end = start + 2 + name.len() + 1;
        if self.text[marker_end..line.end].starts_with(['+', '-']) {
            marker_end += 1;
        }
        let title_start = marker_end + (self.text[marker_end..line.end].len() - self.text[marker_end..line.end].trim_start().len());
        if title_start < line.end {
            self.marker(start..title_start);
            self.span(title_start..line.end, Style::BOLD);
        } else {
            // Not a marker: the kind's name stands in its place in the title's colour.
            let relative = start - line.start..line.end - line.start;
            self.lines[first].replacements.push((relative, kind.label()));
        }
        let last = self.last_row(range);
        for row in first..=last {
            if self.lines[row].quote_depth == 0 && row != first {
                break;
            }
            self.lines[row].callout = Some(CalloutLine { kind, title: row == first });
        }
    }

    fn list_item(&mut self, start: usize) {
        // An item indented with tabs starts at (part of) its indentation, and with a
        // single tab at the line break before it.
        let after = self.text[start..].trim_start_matches([' ', '\t']);
        let after = after.strip_prefix("\r\n").or_else(|| after.strip_prefix('\n')).unwrap_or(after);
        let after = after.trim_start_matches([' ', '\t']);
        let start = self.text.len() - after.len();
        let row = self.row(start);
        let line = self.line_range(row);
        let rest = &self.text[start..line.end];
        let bytes = rest.as_bytes();
        let relative = start - line.start;
        let list = ListLine { depth: self.list_depth.max(1), indent: relative, item: true };
        self.lines[row].list = Some(list);
        self.items.push((row, list));
        if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) {
            let marker = relative..relative + 1;
            self.lines[row].spans.push((marker.clone(), Style::LIST_MARKER));
            self.lines[row].replacements.push((marker, BULLET));
        } else {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && matches!(bytes.get(digits), Some(b'.' | b')')) {
                self.lines[row].spans.push((relative..relative + digits + 1, Style::LIST_MARKER));
            }
        }
    }

    /// The lines an item continues on, which no deeper item took, belong to it, with
    /// as much of its indentation as each has.
    fn end_item(&mut self, range: Range<usize>) {
        let Some((first, list)) = self.items.pop() else {
            return;
        };
        // Blank lines after its text are between lists, not in the item.
        let mut last = self.row(range.end.saturating_sub(1).max(range.start));
        while last > first && self.text[self.line_range(last)].trim().is_empty() {
            last -= 1;
        }
        for row in first + 1..=last {
            if self.lines[row].list.is_some() {
                continue;
            }
            let line = &self.text[self.line_range(row)];
            let blank = line.len() - line.trim_start_matches([' ', '\t']).len();
            self.lines[row].list = Some(ListLine { indent: list.indent.min(blank), item: false, ..list });
        }
    }

    /// A task box replaces the item's bullet: the bullet and the space after it are
    /// hidden, and the box is drawn as a glyph.
    fn task(&mut self, range: Range<usize>, checked: bool) {
        let row = self.row(range.start);
        let line_start = self.line_starts[row];
        let relative = range.start - line_start..range.end - line_start;
        let info = &mut self.lines[row];
        if let Some(index) = info
            .replacements
            .iter()
            .rposition(|(marker, glyph)| *glyph == BULLET && marker.end <= relative.start)
        {
            let (marker, _) = info.replacements.remove(index);
            info.hidden.push(marker.start..relative.start);
        }
        info.spans.push((relative.clone(), Style::LIST_MARKER));
        info.replacements.push((relative.clone(), if checked { TASK_DONE } else { TASK_OPEN }));
        info.task = Some(TaskRef { range: relative, checked });
    }

    /// Syntax that CommonMark does not know: `==highlight==` and `#tags`.
    fn scan_text(&mut self, range: Range<usize>) {
        let text = &self.text[range.clone()];
        let mut search = 0;
        while let Some(open) = text[search..].find("==").map(|i| search + i) {
            let Some(close) = text[open + 2..].find("==").map(|i| open + 2 + i) else {
                break;
            };
            if close > open + 2 {
                self.span(range.start + open + 2..range.start + close, Style::HIGHLIGHT);
                self.marker(range.start + open..range.start + open + 2);
                self.marker(range.start + close..range.start + close + 2);
            }
            search = close + 2;
        }
        for (index, _) in text.match_indices('#') {
            let absolute = range.start + index;
            if let Some(length) = crate::meta::tag_length(self.text, absolute) {
                self.span(absolute..absolute + 1 + length, Style::TAG);
            }
        }
    }
}
