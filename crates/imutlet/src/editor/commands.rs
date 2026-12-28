//! Editing commands as changes of the text around the selection: each
//! gives the range it replaces, the text that replaces it and the selection after,
//! and is applied as one undo step.

use std::ops::Range;

use gpui::{Context, Window};
use imutlet_text::{EditKind, Selection};

use super::Editor;

/// A change a command makes: `range` of the text becomes `text`, then `selection`
/// (in the text after the change) is selected.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Range<usize>,
}

/// The whole lines a selection touches, without the last line break.
fn line_span(text: &str, selection: &Range<usize>) -> Range<usize> {
    let start = text[..selection.start].rfind('\n').map_or(0, |found| found + 1);
    // A selection that ends at the start of a line does not take that line.
    let end_at = if selection.end > selection.start && text[..selection.end].ends_with('\n') { selection.end - 1 } else { selection.end };
    let end = text[end_at..].find('\n').map_or(text.len(), |found| end_at + found);
    start..end.max(start)
}

/// Shifts a selection by the change in length of the lines it sits on.
fn shifted(selection: &Range<usize>, span: &Range<usize>, old: usize, new: usize) -> Range<usize> {
    let map = |offset: usize| {
        let relative = offset - span.start;
        span.start + (relative + new).saturating_sub(old).min(new)
    };
    map(selection.start)..map(selection.end)
}

/// A list item's parts: its indent and marker with the space after it, its task box
/// (with its space) if it has one, and the rest.
fn list_parts(line: &str) -> Option<(usize, Option<char>)> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    let marker = if rest.starts_with(['-', '*', '+']) && rest[1..].starts_with(' ') {
        2
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with(['.', ')']) && rest[digits + 1..].starts_with(' ') { digits + 2 } else { return None }
    };
    let after = &rest[marker..];
    // The mark is a character, not a byte: a link's text after "[" may be Japanese.
    let task = after
        .strip_prefix('[')
        .and_then(|rest| {
            let mut chars = rest.chars();
            let mark = chars.next()?;
            chars.as_str().starts_with(']').then_some(mark)
        })
        .filter(|mark| matches!(mark, ' ' | 'x' | 'X'));
    Some((indent + marker, task))
}

/// "Toggle checkbox status": a plain line becomes a task, a list item gains a box,
/// and a task is ticked or unticked.
pub(super) fn toggle_checkbox_line(line: &str) -> String {
    match list_parts(line) {
        Some((prefix, Some(mark))) => {
            let next = if mark == ' ' { 'x' } else { ' ' };
            format!("{}[{next}]{}", &line[..prefix], &line[prefix + 3..])
        }
        Some((prefix, None)) => format!("{}[ ] {}", &line[..prefix], &line[prefix..]),
        None => {
            let indent = line.len() - line.trim_start().len();
            format!("{}- [ ] {}", &line[..indent], &line[indent..])
        }
    }
}

pub(super) fn toggle_checkbox(text: &str, selection: Range<usize>) -> Change {
    let span = line_span(text, &selection);
    let lines: Vec<String> = text[span.clone()].split('\n').map(toggle_checkbox_line).collect();
    let new = lines.join("\n");
    let selection = if selection.is_empty() && !span.is_empty() || span.is_empty() {
        let at = shifted(&selection, &span, span.len(), new.len()).end;
        at..at
    } else {
        span.start..span.start + new.len()
    };
    Change { range: span, text: new, selection }
}

/// Wraps the selection in a marker, or unwraps it when the marker is already around
/// it; with nothing selected, the cursor goes between a new pair.
pub(super) fn toggle_marker(text: &str, selection: Range<usize>, marker: &str) -> Change {
    let length = marker.len();
    let before = selection.start.checked_sub(length).filter(|start| text.get(*start..selection.start) == Some(marker));
    let after = text.get(selection.end..selection.end + length).filter(|found| *found == marker);
    if let (Some(start), Some(_)) = (before, after) {
        let inner = text[selection.clone()].to_string();
        return Change { range: start..selection.end + length, text: inner.clone(), selection: start..start + inner.len() };
    }
    let selected = &text[selection.clone()];
    if let Some(inner) = selected.strip_prefix(marker).and_then(|rest| rest.strip_suffix(marker)).filter(|_| selected.len() >= 2 * length) {
        return Change { range: selection.clone(), text: inner.to_string(), selection: selection.start..selection.start + inner.len() };
    }
    let start = selection.start + length;
    Change { range: selection.clone(), text: format!("{marker}{selected}{marker}"), selection: start..start + selected.len() }
}

/// "Toggle comment": the selection, or the line, in `%%`.
pub(super) fn toggle_comment(text: &str, selection: Range<usize>) -> Change {
    if !selection.is_empty() {
        return toggle_marker(text, selection, "%%");
    }
    let span = line_span(text, &selection);
    let line = &text[span.clone()];
    let new = match line.strip_prefix("%%").and_then(|rest| rest.strip_suffix("%%")).filter(|_| line.len() >= 4) {
        Some(inner) => inner.to_string(),
        None => format!("%%{line}%%"),
    };
    // The cursor stays by the same character.
    let at = if new.len() > line.len() {
        selection.start + 2
    } else {
        selection.start.saturating_sub(2).clamp(span.start, span.start + new.len())
    };
    Change { range: span, text: new, selection: at..at }
}

/// "Insert Markdown link": the selection becomes the link's text, or its address
/// when it is one, with the cursor where the rest goes.
pub(super) fn insert_link(text: &str, selection: Range<usize>) -> Change {
    let selected = &text[selection.clone()];
    if selected.contains("://") && !selected.contains(char::is_whitespace) {
        let at = selection.start + 1;
        return Change { range: selection, text: format!("[]({selected})"), selection: at..at };
    }
    let at = if selected.is_empty() { selection.start + 1 } else { selection.start + selected.len() + 3 };
    Change { range: selection, text: format!("[{selected}]()"), selection: at..at }
}

/// "Move line up/down": the selected lines swap with the line before or after them.
pub(super) fn move_lines(text: &str, selection: Range<usize>, up: bool) -> Option<Change> {
    let span = line_span(text, &selection);
    let block = &text[span.clone()];
    if up {
        let previous_start = text[..span.start.checked_sub(1)?].rfind('\n').map_or(0, |found| found + 1);
        let previous = &text[previous_start..span.start - 1];
        let shift = previous.len() + 1;
        Some(Change {
            range: previous_start..span.end,
            text: format!("{block}\n{previous}"),
            selection: selection.start - shift..selection.end - shift,
        })
    } else {
        let next_start = span.end + 1;
        if next_start > text.len() {
            return None;
        }
        let next_end = text[next_start..].find('\n').map_or(text.len(), |found| next_start + found);
        let next = &text[next_start..next_end];
        let shift = next.len() + 1;
        Some(Change { range: span.start..next_end, text: format!("{next}\n{block}"), selection: selection.start + shift..selection.end + shift })
    }
}

impl Editor {
    /// Applies a command's change as one undo step.
    pub(super) fn apply_change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        self.edit(change.range, &change.text, EditKind::Other, window, cx);
        let length = self.document.text().len();
        let selection = change.selection.start.min(length)..change.selection.end.min(length);
        self.document.set_selection(Selection::new(selection.start, selection.end));
        cx.notify();
    }

    pub(super) fn run_command(&mut self, command: impl FnOnce(&str, Range<usize>) -> Option<Change>, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection().range();
        if let Some(change) = command(self.document.text(), selection) {
            self.apply_change(change, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies a change to a text, with the cursor shown as "|" (or a selection as
    /// "[" and "]") before and after.
    fn run(marked: &str, command: impl FnOnce(&str, Range<usize>) -> Option<Change>) -> String {
        let (text, selection) = if let Some(at) = marked.find('|') {
            (marked.replacen('|', "", 1), at..at)
        } else {
            let start = marked.find('[').unwrap();
            let end = marked.find(']').unwrap() - 1;
            (marked.replacen('[', "", 1).replacen(']', "", 1), start..end)
        };
        let Some(change) = command(&text, selection) else {
            return marked.to_string();
        };
        let mut result = text.clone();
        result.replace_range(change.range, &change.text);
        if change.selection.is_empty() {
            result.insert(change.selection.start, '|');
        } else {
            result.insert(change.selection.end, '}');
            result.insert(change.selection.start, '{');
        }
        result
    }

    #[test]
    fn toggles_checkboxes_through_their_states() {
        assert_eq!(run("buy| milk", |t, s| Some(toggle_checkbox(t, s))), "- [ ] buy| milk");
        assert_eq!(run("- [ ] buy| milk", |t, s| Some(toggle_checkbox(t, s))), "- [x] buy| milk");
        assert_eq!(run("- [x] buy| milk", |t, s| Some(toggle_checkbox(t, s))), "- [ ] buy| milk");
        assert_eq!(run("  1. item|", |t, s| Some(toggle_checkbox(t, s))), "  1. [ ] item|");
        assert_eq!(run("|", |t, s| Some(toggle_checkbox(t, s))), "- [ ] |");
        // Text after the marker that starts with "[" and a character of several bytes.
        assert_eq!(
            run("- [\u{30ea}\u{30f3}\u{30af}](https://example.com)|", |t, s| Some(toggle_checkbox(t, s))),
            "- [ ] [\u{30ea}\u{30f3}\u{30af}](https://example.com)|"
        );
        assert_eq!(run("1. [\u{8cc7}](url)|", |t, s| Some(toggle_checkbox(t, s))), "1. [ ] [\u{8cc7}](url)|");
    }

    #[test]
    fn wraps_and_unwraps_markers() {
        assert_eq!(run("a [word] b", |t, s| Some(toggle_marker(t, s, "=="))), "a =={word}== b");
        assert_eq!(run("a ==[word]== b", |t, s| Some(toggle_marker(t, s, "=="))), "a {word} b");
        assert_eq!(run("a [~~word~~] b", |t, s| Some(toggle_marker(t, s, "~~"))), "a {word} b");
        assert_eq!(run("a | b", |t, s| Some(toggle_marker(t, s, "`"))), "a `|` b");
    }

    #[test]
    fn comments_lines_and_selections() {
        assert_eq!(run("one\nsec|ond\nthree", |t, s| Some(toggle_comment(t, s))), "one\n%%sec|ond%%\nthree");
        assert_eq!(run("%%sec|ond%%", |t, s| Some(toggle_comment(t, s))), "sec|ond");
        assert_eq!(run("a [b] c", |t, s| Some(toggle_comment(t, s))), "a %%{b}%% c");
    }

    #[test]
    fn inserts_links_around_text_or_addresses() {
        assert_eq!(run("see [docs] now", |t, s| Some(insert_link(t, s))), "see [docs](|) now");
        assert_eq!(run("see | now", |t, s| Some(insert_link(t, s))), "see [|]() now");
        assert_eq!(run("[https://a.b/c]", |t, s| Some(insert_link(t, s))), "[|](https://a.b/c)");
    }

    #[test]
    fn moves_lines_past_their_neighbours() {
        assert_eq!(run("a\nb|\nc", |t, s| move_lines(t, s, true)), "b|\na\nc");
        assert_eq!(run("a\nb|\nc", |t, s| move_lines(t, s, false)), "a\nc\nb|");
        assert_eq!(run("a|\nb", |t, s| move_lines(t, s, true)), "a|\nb");
        assert_eq!(run("a\nb|", |t, s| move_lines(t, s, false)), "a\nb|");
        assert_eq!(run("x\n[a\nb]\ny", |t, s| move_lines(t, s, true)), "{a\nb}\nx\ny");
    }
}
