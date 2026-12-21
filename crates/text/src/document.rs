use std::ops::Range;
use std::time::{Duration, Instant};

use crate::Buffer;

/// A selection between an anchor, where it started, and a head, where the cursor is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn cursor(offset: usize) -> Self {
        Self { anchor: offset, head: offset }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }
}

/// What an edit was, so that consecutive edits of the same kind are undone together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Inserting typed or composed text.
    Typing,
    /// Deleting with backspace or delete.
    Deleting,
    /// Anything else (paste, cut, commands): always its own undo step.
    Other,
}

/// Typing that pauses for longer than this starts a new undo step.
const GROUP_INTERVAL: Duration = Duration::from_millis(1000);
const MAX_UNDO_STEPS: usize = 1000;

#[derive(Clone, Debug)]
struct EditRecord {
    start: usize,
    old_text: String,
    new_text: String,
}

#[derive(Clone, Debug)]
struct Transaction {
    edits: Vec<EditRecord>,
    before: Selection,
    after: Selection,
    kind: EditKind,
    last_at: Instant,
}

/// A buffer with its selection and undo history. `version` changes whenever the text
/// does, so views can tell when what they derived from the text is stale.
#[derive(Clone, Debug)]
pub struct Document {
    buffer: Buffer,
    selection: Selection,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    /// Whether the next edit may join the last undo step.
    group_open: bool,
    version: u64,
}

impl Document {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            buffer: Buffer::new(text),
            selection: Selection::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            group_open: false,
            version: 0,
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// Moves the selection. A move made by the user ends the current undo group.
    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = Selection::new(self.buffer.clip(selection.anchor), self.buffer.clip(selection.head));
        self.group_open = false;
    }

    /// Sets the selection without ending the undo group, for input methods that move
    /// the selection inside text they are composing.
    pub fn set_selection_in_group(&mut self, selection: Selection) {
        self.selection = Selection::new(self.buffer.clip(selection.anchor), self.buffer.clip(selection.head));
        // The group's edits now end with this selection, so the next edit of the
        // composition, which starts from it, still joins the group.
        if self.group_open
            && let Some(last) = self.undo.last_mut()
        {
            last.after = self.selection;
        }
    }

    pub fn break_undo_group(&mut self) {
        self.group_open = false;
    }

    /// Replaces a range and leaves the cursor after the new text.
    pub fn edit(&mut self, range: Range<usize>, text: &str, kind: EditKind) {
        self.edit_at(range, text, kind, Instant::now());
    }

    pub fn edit_at(&mut self, range: Range<usize>, text: &str, kind: EditKind, now: Instant) {
        let range = self.buffer.clip(range.start)..self.buffer.clip(range.end);
        if range.is_empty() && text.is_empty() {
            return;
        }
        let before = self.selection;
        let record = EditRecord {
            start: range.start,
            old_text: self.buffer.text()[range.clone()].to_string(),
            new_text: text.to_string(),
        };
        self.buffer.replace(range.clone(), text);
        self.version += 1;
        self.selection = Selection::cursor(range.start + text.len());
        self.record(record, before, kind, now);
    }

    /// Applies several replacements at once, given in the coordinates of the text
    /// before any of them, and maps the selection through them. One undo step.
    pub fn edit_many(&mut self, mut edits: Vec<(Range<usize>, String)>) {
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        let before = self.selection;
        let mut anchor = self.selection.anchor;
        let mut head = self.selection.head;
        let mut records = Vec::new();
        for (range, text) in edits {
            let range = self.buffer.clip(range.start)..self.buffer.clip(range.end);
            if range.is_empty() && text.is_empty() {
                continue;
            }
            anchor = map_offset(anchor, &range, text.len());
            head = map_offset(head, &range, text.len());
            records.push(EditRecord {
                start: range.start,
                old_text: self.buffer.text()[range.clone()].to_string(),
                new_text: text.clone(),
            });
            self.buffer.replace(range, &text);
        }
        if records.is_empty() {
            return;
        }
        self.version += 1;
        self.selection = Selection::new(anchor, head);
        self.push(Transaction {
            edits: records,
            before,
            after: self.selection,
            kind: EditKind::Other,
            last_at: Instant::now(),
        });
        self.group_open = false;
    }

    fn record(&mut self, record: EditRecord, before: Selection, kind: EditKind, now: Instant) {
        let after = self.selection;
        if kind != EditKind::Other
            && self.group_open
            && let Some(last) = self.undo.last_mut()
            && last.kind == kind
            && now.duration_since(last.last_at) < GROUP_INTERVAL
            && last.after == before
        {
            last.edits.push(record);
            last.after = after;
            last.last_at = now;
            return;
        }
        self.push(Transaction {
            edits: vec![record],
            before,
            after,
            kind,
            last_at: now,
        });
        self.group_open = kind != EditKind::Other;
    }

    fn push(&mut self, transaction: Transaction) {
        self.redo.clear();
        self.undo.push(transaction);
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(transaction) = self.undo.pop() else {
            return false;
        };
        for edit in transaction.edits.iter().rev() {
            self.buffer
                .replace(edit.start..edit.start + edit.new_text.len(), &edit.old_text);
        }
        self.version += 1;
        self.selection = transaction.before;
        self.redo.push(transaction);
        self.group_open = false;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(transaction) = self.redo.pop() else {
            return false;
        };
        for edit in &transaction.edits {
            self.buffer
                .replace(edit.start..edit.start + edit.old_text.len(), &edit.new_text);
        }
        self.version += 1;
        self.selection = transaction.after;
        self.undo.push(transaction);
        self.group_open = false;
        true
    }
}

/// Where an offset ends up after a range is replaced by text of `new_len` bytes.
fn map_offset(offset: usize, range: &Range<usize>, new_len: usize) -> usize {
    if offset <= range.start {
        offset
    } else if offset >= range.end {
        offset - range.len() + new_len
    } else {
        range.start + new_len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text(document: &mut Document, text: &str, at: Instant) {
        for ch in text.chars() {
            let cursor = document.selection().head;
            document.edit_at(cursor..cursor, &ch.to_string(), EditKind::Typing, at);
        }
    }

    #[test]
    fn typing_is_grouped_into_one_undo_step() {
        let start = Instant::now();
        let mut document = Document::new("");
        type_text(&mut document, "\u{65e5}\u{672c}\u{8a9e} text", start);
        assert_eq!(document.text(), "\u{65e5}\u{672c}\u{8a9e} text");
        assert!(document.undo());
        assert_eq!(document.text(), "");
        assert_eq!(document.selection(), Selection::cursor(0));
        assert!(document.redo());
        assert_eq!(document.text(), "\u{65e5}\u{672c}\u{8a9e} text");
        assert_eq!(document.selection(), Selection::cursor("\u{65e5}\u{672c}\u{8a9e} text".len()));
    }

    #[test]
    fn a_composition_that_selects_its_candidate_is_one_step() {
        let start = Instant::now();
        let mut document = Document::new("x");
        document.set_selection(Selection::cursor(1));
        // An input method shows "nihongo" in hiragana, replaces it with the kanji and
        // selects them as the candidate, then commits them.
        let kana = "\u{306b}\u{307b}\u{3093}\u{3054}";
        let kanji = "\u{65e5}\u{672c}\u{8a9e}";
        document.edit_at(1..1, kana, EditKind::Typing, start);
        document.edit_at(1..1 + kana.len(), kanji, EditKind::Typing, start);
        document.set_selection_in_group(Selection::new(1, 1 + kanji.len()));
        document.edit_at(1..1 + kanji.len(), kanji, EditKind::Typing, start);
        assert_eq!(document.text(), format!("x{kanji}"));
        assert!(document.undo());
        assert_eq!(document.text(), "x");
        assert!(!document.can_undo());
    }

    #[test]
    fn a_pause_or_a_cursor_move_starts_a_new_step() {
        let start = Instant::now();
        let mut document = Document::new("");
        type_text(&mut document, "ab", start);
        type_text(&mut document, "cd", start + Duration::from_secs(5));
        assert!(document.undo());
        assert_eq!(document.text(), "ab");

        document.set_selection(Selection::cursor(0));
        type_text(&mut document, "x", start + Duration::from_secs(5));
        type_text(&mut document, "y", start + Duration::from_secs(5));
        assert_eq!(document.text(), "xyab");
        assert!(document.undo());
        assert_eq!(document.text(), "ab");
    }

    #[test]
    fn deleting_and_typing_are_separate_steps() {
        let start = Instant::now();
        let mut document = Document::new("");
        type_text(&mut document, "abc", start);
        document.edit_at(2..3, "", EditKind::Deleting, start);
        document.edit_at(1..2, "", EditKind::Deleting, start);
        assert_eq!(document.text(), "a");
        assert!(document.undo());
        assert_eq!(document.text(), "abc");
        assert_eq!(document.selection(), Selection::cursor(3));
        assert!(document.undo());
        assert_eq!(document.text(), "");
        assert!(!document.undo());
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut document = Document::new("one");
        document.edit(3..3, " two", EditKind::Other);
        assert!(document.undo());
        document.edit(0..0, "zero ", EditKind::Other);
        assert!(!document.redo());
        assert_eq!(document.text(), "zero one");
    }

    #[test]
    fn edit_many_maps_the_selection_and_undoes_at_once() {
        let mut document = Document::new("- a\n- b\n- c");
        document.set_selection(Selection::new(2, 10));
        let edits = (0..3).map(|row| {
            let start = document.buffer().line_start(row);
            (start..start, "  ".to_string())
        });
        document.edit_many(edits.collect());
        assert_eq!(document.text(), "  - a\n  - b\n  - c");
        assert_eq!(document.selection(), Selection::new(4, 16));
        assert!(document.undo());
        assert_eq!(document.text(), "- a\n- b\n- c");
        assert_eq!(document.selection(), Selection::new(2, 10));
    }

    #[test]
    fn version_changes_with_the_text_only() {
        let mut document = Document::new("x");
        let version = document.version();
        document.set_selection(Selection::cursor(1));
        assert_eq!(document.version(), version);
        document.edit(1..1, "y", EditKind::Typing);
        assert_ne!(document.version(), version);
    }
}
