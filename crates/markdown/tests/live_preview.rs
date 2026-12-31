use imutlet_markdown::{
    Alignment, Analysis, BULLET, CalloutKind, CalloutLine, DisplayLine, DrawingKind, ImageSize, Indent, LineKind, ListLine, Style, TASK_DONE, TASK_OPEN, analyze,
    display_line, headings, links, tags,
};

fn line(text: &str, row: usize) -> &str {
    text.split('\n').nth(row).unwrap()
}

fn shown(text: &str, analysis: &Analysis, row: usize) -> DisplayLine {
    display_line(line(text, row), &analysis.lines[row], false)
}

fn raw(text: &str, analysis: &Analysis, row: usize) -> DisplayLine {
    display_line(line(text, row), &analysis.lines[row], true)
}

/// The pieces of the display text whose style holds `style`.
fn styled(display: &DisplayLine, style: Style) -> Vec<&str> {
    let mut offset = 0;
    let mut pieces = Vec::new();
    for &(len, run_style) in &display.runs {
        if run_style.contains(style) {
            pieces.push(&display.text[offset..offset + len]);
        }
        offset += len;
    }
    pieces
}

#[test]
fn headings_hide_their_hashes_until_edited() {
    let text = "## Title ##\nbody";
    let analysis = analyze(text);
    assert_eq!(analysis.lines[0].kind, LineKind::Heading(2));
    assert_eq!(shown(text, &analysis, 0).text, "Title");
    let raw = raw(text, &analysis, 0);
    assert_eq!(raw.text, "## Title ##");
    assert!(raw.is_identity());
    assert_eq!(styled(&raw, Style::MARKER), ["## ", " ##"]);
}

#[test]
fn nested_emphasis_code_and_links_show_without_markers() {
    let text = "a ***b*** c `x` [text](http://e.com) [[Note|alias]] [[Plain]]";
    let analysis = analyze(text);
    let shown = shown(text, &analysis, 0);
    assert_eq!(shown.text, "a b c x text alias Plain");
    assert_eq!(styled(&shown, Style::BOLD | Style::ITALIC), ["b"]);
    assert_eq!(styled(&shown, Style::CODE), ["x"]);
    assert_eq!(styled(&shown, Style::LINK), ["text", "alias", "Plain"]);
    let targets: Vec<(&str, bool)> = analysis.lines[0]
        .links
        .iter()
        .map(|link| (link.target.as_str(), link.wiki))
        .collect();
    assert_eq!(targets, [("http://e.com", false), ("Note", true), ("Plain", true)]);
}

#[test]
fn list_markers_and_task_boxes_become_glyphs() {
    let text = "- [ ] todo\n- [x] done\n- item\n1. first";
    let analysis = analyze(text);
    assert_eq!(shown(text, &analysis, 0).text, format!("{TASK_OPEN} todo"));
    assert_eq!(shown(text, &analysis, 1).text, format!("{TASK_DONE} done"));
    assert_eq!(analysis.lines[1].task.as_ref().map(|task| task.checked), Some(true));
    assert_eq!(analysis.lines[1].task.as_ref().map(|task| task.range.clone()), Some(2..5));
    assert_eq!(shown(text, &analysis, 2).text, format!("{BULLET} item"));
    assert_eq!(shown(text, &analysis, 3).text, "1. first");
    assert_eq!(raw(text, &analysis, 0).text, "- [ ] todo");
}

#[test]
fn list_items_indented_with_tabs_get_their_markers() {
    let text = "- top\n\t- nested\n\t\t1. third\n\t- [ ] task";
    let analysis = analyze(text);
    assert_eq!(shown(text, &analysis, 1).text, format!("{BULLET} nested"));
    assert_eq!(shown(text, &analysis, 2).text, "1. third");
    assert!(analysis.lines[2].spans.iter().any(|(range, style)| *range == (2..4) && *style == Style::LIST_MARKER));
    assert_eq!(shown(text, &analysis, 3).text, format!("{TASK_OPEN} task"));
}

#[test]
fn list_lines_know_their_depth_and_indentation() {
    let item = |depth, indent| Some(ListLine { depth, indent, item: true });
    let text = "- top\n  - two\n    - three\n      more of three\n\t- tab\n1. one\n\n   loose\n\nafter";
    let analysis = analyze(text);
    let lists: Vec<_> = analysis.lines.iter().map(|line| line.list).collect();
    assert_eq!(lists[0], item(1, 0));
    assert_eq!(lists[1], item(2, 2));
    assert_eq!(lists[2], item(3, 4));
    assert_eq!(lists[3], Some(ListLine { depth: 3, indent: 4, item: false }));
    // A line indented with a tab is read in a block of its own: a list of its own,
    // its marker after the tab.
    assert_eq!(lists[4], item(1, 1));
    assert_eq!(lists[5], item(1, 0));
    assert_eq!(lists[7], Some(ListLine { depth: 1, indent: 0, item: false }));
    // A blank line ends the item; without it, the line would continue "loose".
    assert_eq!(lists[9], None);
    // Nor do blank lines after an item's text belong to it.
    assert_eq!(analysis.lines[8].list, None);
}

#[test]
fn quotes_hide_their_prefix_and_keep_their_depth() {
    let text = "> quoted\n> > deeper";
    let analysis = analyze(text);
    assert_eq!(shown(text, &analysis, 0).text, "quoted");
    assert_eq!(analysis.lines[0].quote_depth, 1);
    assert_eq!(shown(text, &analysis, 1).text, "deeper");
    assert_eq!(analysis.lines[1].quote_depth, 2);
}

#[test]
fn code_blocks_know_their_language_rows_and_content() {
    let text = "```rust\nfn main() {}\n```\nafter";
    let analysis = analyze(text);
    let kinds: Vec<&LineKind> = analysis.lines.iter().map(|line| &line.kind).collect();
    assert_eq!(kinds, [&LineKind::FenceOpen, &LineKind::Code, &LineKind::FenceClose, &LineKind::Text]);
    let block = &analysis.code_blocks[0];
    assert_eq!(block.language.as_deref(), Some("rust"));
    assert_eq!(block.rows, 0..=2);
    assert_eq!(&text[block.content.clone()], "fn main() {}");
    assert_eq!(shown(text, &analysis, 0).text, "");
    assert_eq!(shown(text, &analysis, 1).text, "fn main() {}");
    assert_eq!(analysis.active_rows(1..=1), 0..=2);
    assert_eq!(analysis.active_rows(3..=3), 3..=3);
}

#[test]
fn images_are_hidden_and_reported() {
    let text = "![alt](img.png)\n![[pic.png]]";
    let analysis = analyze(text);
    assert_eq!(shown(text, &analysis, 0).text, "");
    let image = &analysis.lines[0].images[0];
    assert_eq!((image.source.as_str(), image.wiki, image.range.clone()), ("img.png", false, 0..15));
    assert_eq!(shown(text, &analysis, 1).text, "");
    let image = &analysis.lines[1].images[0];
    assert_eq!((image.source.as_str(), image.wiki), ("pic.png", true));
}

#[test]
fn offsets_map_between_display_and_source() {
    let text = "x **bold** y";
    let analysis = analyze(text);
    let shown = shown(text, &analysis, 0);
    assert_eq!(shown.text, "x bold y");
    assert_eq!(shown.source_offset(2), 4); // the start of "bold", after the opening **
    assert_eq!(shown.source_offset(5), 7);
    assert_eq!(shown.source_offset(6), 10);
    assert_eq!(shown.source_offset(8), 12);
    assert_eq!(shown.display_offset(3), 2); // inside the opening ** collapses to its place
    assert_eq!(shown.display_offset(9), 6);
    assert_eq!(shown.display_offset(11), 7);
    assert!(!shown.is_identity());
}

#[test]
fn tags_and_highlights_beyond_commonmark() {
    let text = "see #tag/sub and ==mark== #123";
    let analysis = analyze(text);
    let shown = shown(text, &analysis, 0);
    assert_eq!(shown.text, "see #tag/sub and mark #123");
    assert_eq!(styled(&shown, Style::TAG), ["#tag/sub"]);
    assert_eq!(styled(&shown, Style::HIGHLIGHT), ["mark"]);
}

#[test]
fn front_matter_rules_and_setext_headings() {
    let text = "---\ntitle: x\n---\n# H\n\n---\n\nTitle\n===";
    let analysis = analyze(text);
    assert_eq!(analysis.lines[0].kind, LineKind::Frontmatter);
    assert_eq!(analysis.lines[2].kind, LineKind::Frontmatter);
    assert_eq!(analysis.active_rows(1..=1), 0..=2);
    assert_eq!(analysis.lines[3].kind, LineKind::Heading(1));
    assert_eq!(analysis.lines[5].kind, LineKind::Rule);
    assert_eq!(shown(text, &analysis, 5).text, "");
    assert_eq!(analysis.lines[7].kind, LineKind::Heading(1));
    assert_eq!(analysis.lines[8].kind, LineKind::SetextUnderline);
    assert_eq!(shown(text, &analysis, 8).text, "");
}

#[test]
fn japanese_emphasis() {
    // "**nihon**go": bold kanji followed by a kanji without spaces
    let text = "**\u{65e5}\u{672c}**\u{8a9e}";
    let analysis = analyze(text);
    let shown = shown(text, &analysis, 0);
    assert_eq!(shown.text, "\u{65e5}\u{672c}\u{8a9e}");
    assert_eq!(styled(&shown, Style::BOLD), ["\u{65e5}\u{672c}"]);
}

#[test]
fn tables_know_their_rows_and_alignments() {
    let text = "intro\n\n| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |\n\nafter";
    let analysis = analyze(text);
    assert_eq!(analysis.tables.len(), 1);
    let table = &analysis.tables[0];
    assert_eq!(table.rows, 2..=4);
    assert_eq!(table.alignments, [Alignment::Left, Alignment::Center, Alignment::Right]);
    assert_eq!(analysis.lines[3].kind, LineKind::TableDelimiter);
    assert_eq!(analysis.lines[4].table, Some(0));
    // The cursor on any row shows the whole table as source.
    assert_eq!(analysis.active_rows(4..=4), 2..=4);
}

#[test]
fn callouts_hide_their_marker_and_title_the_quote() {
    let text = "> [!warning]- Mind the gap\n> body line\n\n> [!tip]\n> more\n\n> plain quote";
    let analysis = analyze(text);
    let warning = Some(CalloutLine { kind: CalloutKind::Warning, title: true });
    assert_eq!(analysis.lines[0].callout, warning);
    assert_eq!(analysis.lines[1].callout, Some(CalloutLine { kind: CalloutKind::Warning, title: false }));
    assert_eq!(shown(text, &analysis, 0).text, "Mind the gap");
    assert_eq!(styled(&shown(text, &analysis, 0), Style::BOLD), ["Mind the gap"]);
    assert_eq!(shown(text, &analysis, 3).text, "Tip");
    assert_eq!(analysis.lines[6].callout, None);
}

#[test]
fn front_matter_shows_as_properties_until_edited() {
    let text = "---\ntitle: \"A plan\"\ntags: [work, idea]\naliases:\n  - P1\n---\n# Plan";
    let analysis = analyze(text);
    assert_eq!(shown(text, &analysis, 0).text, "Properties");
    assert_eq!(shown(text, &analysis, 1).text, "title\u{2002}A plan");
    let tags = shown(text, &analysis, 2);
    assert_eq!(tags.text, "tags\u{2002}work, idea");
    assert_eq!(styled(&tags, Style::TAG), vec!["work", "idea"]);
    assert_eq!(styled(&tags, Style::PROPERTY), vec!["tags"]);
    assert_eq!(shown(text, &analysis, 4).text, "  P1");
    assert_eq!(shown(text, &analysis, 5).text, "");
    assert_eq!(raw(text, &analysis, 2).text, "tags: [work, idea]");
    assert_eq!(analysis.lines[6].kind, LineKind::Heading(1));
}

#[test]
fn footnotes_show_as_numbers_that_link_both_ways() {
    let text = "Claim[^1] here.\n\n[^1]: The source.";
    let analysis = analyze(text);
    let reference = shown(text, &analysis, 0);
    assert_eq!(reference.text, "Claim[1] here.");
    assert_eq!(analysis.lines[0].links[0].target, "[^1]");
    let definition = shown(text, &analysis, 2);
    assert_eq!(definition.text, "1. The source.");
    assert_eq!(styled(&definition, Style::LINK), vec!["1"]);
    assert_eq!(analysis.lines[2].links[0].target, "[^1]:");
}

#[test]
fn embeds_can_ask_for_an_image_size() {
    let size = |text: &str| analyze(text).lines[0].images[0].size;
    assert_eq!(size("![[a.png|200]]"), Some(ImageSize { width: 200, height: None }));
    assert_eq!(size("![x|100x50](a.png)"), Some(ImageSize { width: 100, height: Some(50) }));
    assert_eq!(size("![[a.png]]"), None);
    assert_eq!(size("![a photo](a.png)"), None);
}

#[test]
fn display_math_is_drawn_in_quotes_and_across_blank_lines() {
    let maths = |text: &str| -> Vec<(std::ops::RangeInclusive<usize>, String)> {
        analyze(text)
            .drawings
            .into_iter()
            .filter(|drawing| drawing.kind == DrawingKind::Math)
            .map(|drawing| (drawing.rows, drawing.source))
            .collect()
    };
    assert_eq!(maths("Text\n\n$$\nE = mc^2\n$$\n"), [(2..=4, "E = mc^2".to_string())]);
    assert_eq!(maths("$$\na = b\n\nc = d\n$$\nafter\n"), [(0..=4, "a = b\n\nc = d".to_string())]);
    assert_eq!(maths("> $$\n> E = mc^2\n> $$\n"), [(0..=2, "E = mc^2".to_string())]);
    assert_eq!(maths("> $$\n> a\n>\n> b\n> $$\n"), [(0..=4, "a\n\nb".to_string())]);
    assert_eq!(maths("> [!note] Title\n> $$\n> x^2\n> $$\n"), [(1..=3, "x^2".to_string())]);
    assert_eq!(maths("> $$x^2$$\n"), [(0..=0, "x^2".to_string())]);
    // Not math: $$ lines in code, a lone $$, and the end of math that began in a sentence.
    assert!(maths("```\n$$\nx\n$$\n```\n").is_empty());
    assert!(maths("$$\nno end\n").is_empty());
    assert_eq!(maths("Text $$\nx\n$$\n\n$$\ny\n$$\n"), [(4..=6, "y".to_string())]);
}

#[test]
fn lines_indented_with_tabs_read_as_notes_of_their_own() {
    let one = Indent { level: 1, tabs: 1 };
    // After a blank line a tab would make indented code; after a paragraph, more of it.
    let text = "Top\n\n\t![[a.png]]\n\t## Sub\nPara\n\t---";
    let analysis = analyze(text);
    assert_eq!(analysis.lines[0].indent, Indent::default());
    assert_eq!(analysis.lines[2].indent, one);
    assert!(analysis.code_blocks.is_empty());
    let image = &analysis.lines[2].images[0];
    assert_eq!((image.source.as_str(), &line(text, 2)[image.range.clone()]), ("a.png", "![[a.png]]"));
    assert_eq!(analysis.lines[3].kind, LineKind::Heading(2));
    // The tabs are not shown, with the cursor on the line or not: it is drawn shifted.
    assert_eq!(shown(text, &analysis, 3).text, "Sub");
    let raw = raw(text, &analysis, 3);
    assert_eq!(raw.text, "## Sub");
    assert_eq!((raw.source_offset(0), raw.display_offset(0), raw.display_offset(1)), (1, 0, 0));
    // A rule under a paragraph one step left does not make the paragraph a heading.
    assert_eq!(analysis.lines[4].kind, LineKind::Text);
    assert_eq!(analysis.lines[5].kind, LineKind::Rule);
}

#[test]
fn code_blocks_keep_their_rows_at_the_level_they_open_at() {
    let text = "```\n\tcode\n```\nPara\n\t```rust\n\tlet x = 1;\n\n\t```";
    let analysis = analyze(text);
    let [top, inner] = analysis.code_blocks.as_slice() else { panic!("{:?}", analysis.code_blocks) };
    assert_eq!((top.rows.clone(), &text[top.content.clone()]), (0..=2, "\tcode"));
    assert_eq!(analysis.lines[1].indent, Indent::default());
    assert_eq!((inner.rows.clone(), inner.language.as_deref()), (4..=7, Some("rust")));
    assert_eq!(&text[inner.content.clone()], "\tlet x = 1;\n");
    assert_eq!(analysis.lines[5].code_block, Some(1));
    assert_eq!(analysis.lines[5].indent, Indent { level: 1, tabs: 1 });
    // A blank line in the block is in it, at its level, with no tab to take off.
    assert_eq!(analysis.lines[6].indent, Indent { level: 1, tabs: 0 });
    assert_eq!(analysis.lines[6].code_block, Some(1));
}

#[test]
fn front_matter_is_read_only_at_the_start_of_the_note() {
    assert_eq!(analyze("---\ntitle: x\n---\n\tA").frontmatter, Some(0..=2));
    assert_eq!(analyze("\tA\n---\nx: 1\n---").frontmatter, None);
}

#[test]
fn links_headings_and_tags_under_tabs_are_found_where_they_are() {
    let text = "x\n\t# Head\n\n\tSee [[Note]] #idea";
    let found = links(text);
    assert_eq!(found.len(), 1);
    assert_eq!(&text[found[0].range.clone()], "Note");
    let heading = &headings(text)[0];
    assert_eq!((heading.level, heading.text.as_str(), heading.offset), (1, "Head", 3));
    assert_eq!(tags(text), vec!["idea"]);
}
