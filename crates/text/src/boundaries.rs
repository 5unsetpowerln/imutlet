//! Where the cursor stops when it moves by character or by word.
//!
//! Word movement groups characters by class rather than by Unicode word rules, so
//! that Japanese text, which has no spaces, still stops where hiragana, katakana and
//! kanji runs meet.

use unicode_segmentation::GraphemeCursor;

/// The previous grapheme boundary before `offset`, or 0.
pub fn prev_grapheme(text: &str, offset: usize) -> usize {
    let mut cursor = GraphemeCursor::new(offset, text.len(), true);
    cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

/// The next grapheme boundary after `offset`, or the end of the text.
pub fn next_grapheme(text: &str, offset: usize) -> usize {
    let mut cursor = GraphemeCursor::new(offset, text.len(), true);
    cursor.next_boundary(text, 0).ok().flatten().unwrap_or(text.len())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    Whitespace,
    Punctuation,
    /// Letters, digits and '_' of alphabetic scripts.
    Word,
    Hiragana,
    Katakana,
    Han,
}

pub fn char_class(ch: char) -> CharClass {
    match ch {
        c if c.is_whitespace() => CharClass::Whitespace,
        '\u{3041}'..='\u{309F}' => CharClass::Hiragana,
        // Katakana, the prolonged sound mark and half-width katakana
        '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => CharClass::Katakana,
        // CJK unified ideographs (with extension A and the rest of the BMP block),
        // compatibility ideographs, and the iteration mark
        '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{3005}' => CharClass::Han,
        '\u{20000}'..='\u{3134F}' => CharClass::Han,
        c if c.is_alphanumeric() || c == '_' => CharClass::Word,
        _ => CharClass::Punctuation,
    }
}

/// Where a move to the end of the next word stops: whitespace is skipped, then one
/// run of characters of the same class is passed.
pub fn next_word_end(text: &str, offset: usize) -> usize {
    let mut chars = text[offset..].char_indices().peekable();
    while let Some(&(_, ch)) = chars.peek() {
        if char_class(ch) != CharClass::Whitespace {
            break;
        }
        chars.next();
    }
    let Some(&(_, first)) = chars.peek() else {
        return text.len();
    };
    let class = char_class(first);
    for (index, ch) in chars {
        if char_class(ch) != class {
            return offset + index;
        }
    }
    text.len()
}

/// Where a move to the start of the previous word stops, mirroring `next_word_end`.
pub fn prev_word_start(text: &str, offset: usize) -> usize {
    let mut chars = text[..offset].char_indices().rev().peekable();
    while let Some(&(_, ch)) = chars.peek() {
        if char_class(ch) != CharClass::Whitespace {
            break;
        }
        chars.next();
    }
    let Some(&(_, first)) = chars.peek() else {
        return 0;
    };
    let class = char_class(first);
    let mut start = 0;
    for (index, ch) in chars {
        if char_class(ch) != class {
            return start;
        }
        start = index;
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grapheme_steps_over_combined_emoji() {
        // A family emoji joined with zero-width joiners is one grapheme.
        let text = "a\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}b";
        let family_end = text.len() - 1;
        assert_eq!(next_grapheme(text, 1), family_end);
        assert_eq!(prev_grapheme(text, family_end), 1);
        assert_eq!(next_grapheme(text, text.len()), text.len());
        assert_eq!(prev_grapheme(text, 0), 0);
    }

    #[test]
    fn word_steps_stop_between_japanese_scripts() {
        // "nihongo no tekisuto wo henshuu suru": kanji, hiragana, katakana, hiragana, kanji, hiragana
        let text = "\u{65e5}\u{672c}\u{8a9e}\u{306e}\u{30c6}\u{30ad}\u{30b9}\u{30c8}\u{3092}\u{7de8}\u{96c6}\u{3059}\u{308b}";
        let stops: Vec<&str> = {
            let mut stops = Vec::new();
            let mut offset = 0;
            while offset < text.len() {
                let next = next_word_end(text, offset);
                stops.push(&text[offset..next]);
                offset = next;
            }
            stops
        };
        assert_eq!(stops, ["\u{65e5}\u{672c}\u{8a9e}", "\u{306e}", "\u{30c6}\u{30ad}\u{30b9}\u{30c8}", "\u{3092}", "\u{7de8}\u{96c6}", "\u{3059}\u{308b}"]);
        assert_eq!(prev_word_start(text, text.len()), text.len() - "\u{3059}\u{308b}".len());
    }

    #[test]
    fn word_steps_skip_whitespace_and_group_punctuation() {
        let text = "hello,  world!! foo_bar";
        assert_eq!(next_word_end(text, 0), 5);
        assert_eq!(next_word_end(text, 5), 6);
        assert_eq!(next_word_end(text, 6), 13);
        assert_eq!(prev_word_start(text, text.len()), 16);
        assert_eq!(prev_word_start(text, 16), 13);
        assert_eq!(prev_word_start(text, 8), 5);
        assert_eq!(prev_word_start(text, 0), 0);
        assert_eq!(next_word_end(text, text.len()), text.len());
    }

    #[test]
    fn prolonged_sound_mark_stays_in_katakana_run() {
        // "koohii wo": katakana with two prolonged sound marks, then hiragana
        let text = "\u{30b3}\u{30fc}\u{30d2}\u{30fc}\u{3092}";
        assert_eq!(next_word_end(text, 0), "\u{30b3}\u{30fc}\u{30d2}\u{30fc}".len());
    }
}
