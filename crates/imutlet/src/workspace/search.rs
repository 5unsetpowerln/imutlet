//! Searching the notes in memory, with basic operators: every term must
//! appear (case ignored), "quoted phrases" match as written, -term excludes, and
//! path:, file: and tag: filter by where a note is and how it is tagged.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{ClickEvent, Context, Focusable, HighlightStyle, StyledText, Window, div, prelude::*, px};

use super::tabs::OpenIn;
use super::{SidebarMode, Workspace};
use crate::theme::{self, color};

/// How long typing in the search box must pause before it searches.
const SEARCH_DELAY: Duration = Duration::from_millis(120);
/// How many notes the results show.
const MAX_NOTES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Term {
    Text(String),
    Not(String),
    Path(String),
    File(String),
    Tag(String),
    /// `/pattern/`, case ignored.
    Regex(Pattern),
    /// `line:(a b)`: words that must all be on one line.
    Line(Vec<String>),
    /// `task:(a b)`, `task-todo:`, `task-done:`: words on one task line, which must
    /// be open or done when `done` says so.
    Task { words: Vec<String>, done: Option<bool> },
}

/// A regular expression, compared by how it is written.
#[derive(Clone, Debug)]
struct Pattern(regex::Regex);

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for Pattern {}

/// Whether a line is a task, and whether it is done.
fn task_state(line: &str) -> Option<bool> {
    let rest = line.trim_start();
    let rest = rest.strip_prefix(['-', '*', '+']).or_else(|| {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0).then(|| rest[digits..].strip_prefix(['.', ')'])).flatten()
    })?;
    let mark = rest.strip_prefix(" [")?.chars().next()?;
    rest[2 + mark.len_utf8()..].starts_with(']').then_some(mark != ' ')
}

/// The ranges of `words` on the first lines of `folded` holding all of them, as
/// ranges of the original text, on lines that `fits`.
fn on_one_line(folded: &str, map: &[usize], words: &[String], fits: impl Fn(&str) -> bool) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = 0;
    for line in folded.split_inclusive('\n') {
        let here = start;
        start += line.len();
        if !fits(line) || !words.iter().all(|word| line.contains(word.as_str())) {
            continue;
        }
        for word in words {
            found.extend(line.match_indices(word.as_str()).map(|(at, part)| map[here + at]..map[here + at + part.len()]));
        }
    }
    found
}

/// A note to search: its path, text and tags.
pub(super) type Searchable = (String, Arc<str>, Arc<Vec<String>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LineMatch {
    /// Where the shown text starts in the note.
    pub offset: usize,
    /// The line, cut around the first match when long.
    pub text: String,
    /// The matches within `text`.
    pub ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NoteMatch {
    pub path: String,
    pub lines: Vec<LineMatch>,
    /// How many times the terms occur in the note.
    pub count: usize,
}

/// How many lines a note shows at most, and how long a shown line is.
const LINES_PER_NOTE: usize = 5;
const LINE_CONTEXT: usize = 40;
const LINE_LENGTH: usize = 160;

fn parse(query: &str) -> Vec<Term> {
    let mut terms = Vec::new();
    let mut rest = query.trim();
    while !rest.is_empty() {
        // "/pattern/" up to the next "/" followed by a space or the end.
        if let Some(pattern) = rest.strip_prefix('/') {
            let end = pattern.match_indices('/').map(|(at, _)| at).find(|&at| pattern[at + 1..].is_empty() || pattern[at + 1..].starts_with(' '));
            if let Some(end) = end {
                if let Ok(regex) = regex::RegexBuilder::new(&pattern[..end]).case_insensitive(true).build() {
                    terms.push(Term::Regex(Pattern(regex)));
                }
                rest = pattern[end + 1..].trim_start();
                continue;
            }
        }
        let group = ["line:", "task:", "task-todo:", "task-done:"].iter().find_map(|prefix| rest.strip_prefix(prefix).map(|value| (*prefix, value)));
        if let Some((prefix, value)) = group {
            let (inside, remaining) = match value.strip_prefix('(') {
                Some(inside) => inside.split_once(')').unwrap_or((inside, "")),
                None => value.split_once(char::is_whitespace).unwrap_or((value, "")),
            };
            rest = remaining.trim_start();
            let words: Vec<String> = inside.split_whitespace().map(|word| fold(word.trim_matches('"')).0).collect();
            terms.push(match prefix {
                "line:" if !words.is_empty() => Term::Line(words),
                "line:" => continue,
                "task:" => Term::Task { words, done: None },
                "task-todo:" => Term::Task { words, done: Some(false) },
                _ => Term::Task { words, done: Some(true) },
            });
            continue;
        }
        let (negated, after) = match rest.strip_prefix('-') {
            Some(after) if !after.is_empty() && !after.starts_with(' ') => (true, after),
            _ => (false, rest),
        };
        let (prefix, after) = ["path:", "file:", "tag:"]
            .iter()
            .find_map(|prefix| after.strip_prefix(prefix).map(|value| (Some(*prefix), value)))
            .unwrap_or((None, after));
        let (value, remaining) = match after.strip_prefix('"') {
            Some(quoted) => match quoted.find('"') {
                Some(end) => (&quoted[..end], &quoted[end + 1..]),
                None => (quoted, ""),
            },
            None => {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                (&after[..end], &after[end..])
            }
        };
        rest = remaining.trim_start();
        if value.is_empty() {
            continue;
        }
        let value = fold(value).0;
        terms.push(match (prefix, negated) {
            (Some("path:"), _) => Term::Path(value),
            (Some("file:"), _) => Term::File(value),
            (Some("tag:"), _) => Term::Tag(value.trim_start_matches('#').to_string()),
            (_, true) => Term::Not(value),
            _ => Term::Text(value),
        });
    }
    terms
}

/// The text with its case folded, and for each byte of the folded text (and its
/// end) the offset in the original it came from.
pub(super) fn fold(text: &str) -> (String, Vec<usize>) {
    let mut folded = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    for (offset, c) in text.char_indices() {
        for lower in c.to_lowercase() {
            let before = folded.len();
            folded.push(lower);
            map.extend(std::iter::repeat_n(offset, folded.len() - before));
        }
    }
    map.push(text.len());
    (folded, map)
}

/// A line of a note around its matches, cut to a readable length.
pub(super) fn line_match(text: &str, line: Range<usize>, matches: &[Range<usize>]) -> LineMatch {
    let first = matches[0].start;
    let mut start = first.saturating_sub(LINE_CONTEXT).max(line.start);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (start + LINE_LENGTH).min(line.end);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let ranges = matches
        .iter()
        .filter(|range| range.start >= start && range.end <= end)
        .map(|range| range.start - start..range.end - start)
        .collect();
    LineMatch { offset: start, text: text[start..end].to_string(), ranges }
}

fn search_note(path: &str, text: &str, tags: &[String], terms: &[Term]) -> Option<NoteMatch> {
    let folded_path = fold(path).0;
    let name = folded_path.rsplit('/').next().unwrap_or(&folded_path);
    let (folded, map) = fold(text);
    let mut matches: Vec<Range<usize>> = Vec::new();
    for term in terms {
        let keep = match term {
            Term::Path(value) => folded_path.contains(value.as_str()),
            Term::File(value) => name.contains(value.as_str()),
            Term::Tag(value) => {
                let tagged = tags.iter().any(|tag| {
                    let tag = tag.to_lowercase();
                    tag == *value || tag.starts_with(&format!("{value}/"))
                });
                if tagged {
                    // Show where the text holds the tag, or a tag nested under it.
                    let written = format!("#{value}");
                    matches.extend(
                        folded
                            .match_indices(written.as_str())
                            .filter(|(at, _)| {
                                let next = folded[at + written.len()..].chars().next();
                                let before = folded[..*at].chars().next_back();
                                before.is_none_or(char::is_whitespace)
                                    && next.is_none_or(|c| c == '/' || !(c.is_alphanumeric() || matches!(c, '_' | '-')))
                            })
                            .map(|(at, part)| map[at]..map[at + part.len()]),
                    );
                }
                tagged
            }
            Term::Not(value) => !folded.contains(value.as_str()),
            Term::Regex(Pattern(regex)) => {
                let found: Vec<Range<usize>> = regex.find_iter(text).filter(|found| !found.is_empty()).map(|found| found.range()).collect();
                let any = !found.is_empty();
                matches.extend(found);
                any
            }
            Term::Line(words) => {
                let found = on_one_line(&folded, &map, words, |_| true);
                let any = !found.is_empty();
                matches.extend(found);
                any
            }
            Term::Task { words, done } => {
                let found = on_one_line(&folded, &map, words, |line| task_state(line).is_some_and(|state| done.is_none_or(|done| done == state)));
                // A task with no words asked for is marked as a whole line.
                let any = !found.is_empty() || words.is_empty() && folded.lines().any(|line| task_state(line).is_some_and(|state| done.is_none_or(|done| done == state)));
                if words.is_empty() {
                    let mut start = 0;
                    for line in folded.split_inclusive('\n') {
                        let here = start;
                        start += line.len();
                        if task_state(line).is_some_and(|state| done.is_none_or(|done| done == state)) {
                            let end = here + line.trim_end_matches('\n').len();
                            matches.push(map[here]..map[end]);
                        }
                    }
                }
                matches.extend(found);
                any
            }
            Term::Text(value) => {
                let found: Vec<Range<usize>> =
                    folded.match_indices(value.as_str()).map(|(at, part)| map[at]..map[at + part.len()]).collect();
                let any = !found.is_empty();
                matches.extend(found);
                any
            }
        };
        if !keep {
            return None;
        }
    }
    matches.sort_by_key(|range| range.start);
    let count = matches.len();
    let mut lines = Vec::new();
    let mut index = 0;
    while index < matches.len() && lines.len() < LINES_PER_NOTE {
        let at = matches[index].start;
        let line_start = text[..at].rfind('\n').map_or(0, |found| found + 1);
        let line_end = text[at..].find('\n').map_or(text.len(), |found| at + found);
        // The hits that start on the line; a pattern may match past its end (as "\s"
        // matches the line break), shown up to the end of the line.
        let same_line: Vec<Range<usize>> =
            matches[index..].iter().take_while(|range| range.start <= line_end).map(|range| range.start..range.end.min(line_end)).collect();
        index += same_line.len();
        lines.push(line_match(text, line_start..line_end, &same_line));
    }
    Some(NoteMatch { path: path.to_string(), lines, count })
}

/// The notes that match a query, the most matches first, then by path.
pub(super) fn search(notes: &[Searchable], query: &str) -> Vec<NoteMatch> {
    let terms = parse(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<NoteMatch> =
        notes.iter().filter_map(|(path, text, tags)| search_note(path, text, tags, &terms)).collect();
    found.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.path.cmp(&b.path)));
    found
}

impl Workspace {
    /// Searches again for what the search box holds, after typing pauses.
    pub(super) fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).text().to_string();
        if query.trim().is_empty() {
            self.search_results.clear();
            self.search_task = None;
            cx.notify();
            return;
        }
        let notes = self.cache.searchable();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let found = cx.background_executor().spawn(async move { search(&notes, &query) }).await;
            this.update(cx, |this, cx| {
                this.search_results = found;
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_mode = SidebarMode::Search;
        window.focus(&self.search_input.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn render_search(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total: usize = self.search_results.iter().map(|found| found.count).sum();
        let mut rows = Vec::new();
        for (note_index, found) in self.search_results.iter().take(MAX_NOTES).enumerate() {
            let name = found.path.rsplit('/').next().unwrap_or(&found.path).trim_end_matches(".md").to_string();
            let path = found.path.clone();
            rows.push(
                div()
                    .id(("search-note", note_index))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px(px(12.))
                    .pt(px(6.))
                    .pb(px(2.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(theme::SURFACE)))
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                    .child(div().text_color(color(theme::MUTED)).child(found.count.to_string()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let open_in = if event.modifiers().secondary(cx) { OpenIn::NewTab } else { OpenIn::Current };
                        this.open_at(path.clone(), None, open_in, window, cx);
                    }))
                    .into_any_element(),
            );
            for (line_index, line) in found.lines.iter().enumerate() {
                let highlight = HighlightStyle {
                    background_color: Some(color(theme::HIGHLIGHT_BACKGROUND)),
                    color: Some(color(theme::TEXT)),
                    ..Default::default()
                };
                let highlights: Vec<(Range<usize>, HighlightStyle)> =
                    line.ranges.iter().map(|range| (range.clone(), highlight)).collect();
                let path = found.path.clone();
                let target = line.ranges.first().map(|range| line.offset + range.start..line.offset + range.end);
                rows.push(
                    div()
                        .id(("search-line", note_index * 100 + line_index))
                        .mx(px(8.))
                        .ml(px(18.))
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
                        .into_any_element(),
                );
            }
        }
        let query_empty = self.search_input.read(cx).text().trim().is_empty();
        let summary = if query_empty {
            "Words must all appear; \"a phrase\", -word, path:, file: and tag: narrow it.".to_string()
        } else {
            format!("{} notes, {total} matches", self.search_results.len())
        };
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(div().px(px(10.)).pb(px(6.)).child(self.search_input.clone()))
            .child(div().px(px(12.)).pb(px(4.)).text_size(px(11.)).text_color(color(theme::MUTED)).child(summary))
            .child(div().id("search-results").flex_1().overflow_y_scroll().pb(px(20.)).children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(text: &str, query: &str) -> Option<Vec<String>> {
        let note = search_note("n.md", text, &[], &parse(query))?;
        Some(note.lines.iter().map(|line| line.text.clone()).collect())
    }

    #[test]
    fn finds_regular_expressions_lines_and_tasks() {
        assert_eq!(hits("Our Plans here\nnothing", "/pl[a-z]+s/"), Some(vec!["Our Plans here".to_string()]));
        // Matches that run past the end of their line are shown on the line they start.
        assert_eq!(hits("# Title\nSome text", "/\\w+\\s\\w+/"), Some(vec!["# Title".to_string()]));
        assert_eq!(hits("ab\ncd", "/\\s/"), Some(vec!["ab".to_string()]));
        assert_eq!(hits("alpha\nbeta", "line:(alpha beta)"), None);
        assert_eq!(hits("alpha and beta\nbeta", "line:(alpha beta)"), Some(vec!["alpha and beta".to_string()]));
        let tasks = "- [ ] buy milk\n- [x] buy bread\nmilk plain";
        assert_eq!(hits(tasks, "task-todo:milk"), Some(vec!["- [ ] buy milk".to_string()]));
        assert_eq!(hits(tasks, "task-done:milk"), None);
        assert_eq!(hits(tasks, "task-done:"), Some(vec!["- [x] buy bread".to_string()]));
    }

    fn notes() -> Vec<Searchable> {
        let note = |path: &str, text: &str, tags: &[&str]| {
            (path.to_string(), Arc::from(text), Arc::new(tags.iter().map(|tag| tag.to_string()).collect()))
        };
        vec![
            note("projects/Plan.md", "# Plan\nShip the Release soon.\nRelease notes follow.", &["work"]),
            note("daily/2026-12-21.md", "Met Anna about the release.\n#work/meeting", &["work/meeting"]),
            note("ideas.md", "\u{65e5}\u{672c}\u{8a9e}\u{306e}\u{30e1}\u{30e2}: release later", &[]),
        ]
    }

    fn paths(found: &[NoteMatch]) -> Vec<&str> {
        found.iter().map(|found| found.path.as_str()).collect()
    }

    #[test]
    fn parses_terms_phrases_and_filters() {
        assert_eq!(
            parse("Ship \"the release\" -draft path:proj file:\"my plan\" tag:#work"),
            vec![
                Term::Text("ship".into()),
                Term::Text("the release".into()),
                Term::Not("draft".into()),
                Term::Path("proj".into()),
                Term::File("my plan".into()),
                Term::Tag("work".into()),
            ]
        );
    }

    #[test]
    fn every_term_must_appear_and_case_is_ignored() {
        assert_eq!(paths(&search(&notes(), "release")), vec!["projects/Plan.md", "daily/2026-12-21.md", "ideas.md"]);
        assert_eq!(paths(&search(&notes(), "release anna")), vec!["daily/2026-12-21.md"]);
        assert_eq!(paths(&search(&notes(), "release -anna path:daily")), Vec::<&str>::new());
        assert_eq!(paths(&search(&notes(), "\"release notes\"")), vec!["projects/Plan.md"]);
    }

    #[test]
    fn filters_by_file_and_nested_tags() {
        assert_eq!(paths(&search(&notes(), "file:plan")), vec!["projects/Plan.md"]);
        assert_eq!(paths(&search(&notes(), "tag:work")), vec!["daily/2026-12-21.md", "projects/Plan.md"]);
        assert_eq!(paths(&search(&notes(), "tag:#work/meeting")), vec!["daily/2026-12-21.md"]);
        let found = search(&notes(), "tag:work");
        let line = &found[0].lines[0];
        assert_eq!(&line.text[line.ranges[0].clone()], "#work");
        assert_eq!(found[1].lines.len(), 0);
    }

    #[test]
    fn reports_lines_and_ranges_in_the_original_text() {
        let found = search(&notes(), "release");
        let plan = &found[0];
        assert_eq!(plan.count, 2);
        assert_eq!(plan.lines.len(), 2);
        let line = &plan.lines[0];
        assert_eq!(line.text, "Ship the Release soon.");
        assert_eq!(&line.text[line.ranges[0].clone()], "Release");
        let ideas = found.iter().find(|found| found.path == "ideas.md").unwrap();
        assert_eq!(&ideas.lines[0].text[ideas.lines[0].ranges[0].clone()], "release");
        assert_eq!(paths(&search(&notes(), "\u{30e1}\u{30e2}")), vec!["ideas.md"]);
    }

    #[test]
    fn folding_keeps_offsets_of_wider_characters() {
        // A dotted capital I folds to two characters.
        let (folded, map) = fold("\u{130}x");
        assert_eq!(folded, "i\u{307}x");
        assert_eq!(map[folded.find('x').unwrap()], "\u{130}".len());
    }
}
