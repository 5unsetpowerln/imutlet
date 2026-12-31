use std::ops::Range;

/// What Enter does at the end of a list item or quote line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListContinuation {
    /// Start the next line with this prefix.
    Prefix(String),
    /// The item is empty: remove this range (its marker) instead of continuing.
    End(Range<usize>),
}

/// How a line continues on the next line, if it is a list item or a quote:
/// the same indentation and bullet, the next number, an open task box for a task.
/// The tabs at the head of the line indent it as a whole: they come before its quote
/// and stay on the next line, also when an empty item ends.
pub fn continue_line(line: &str) -> Option<ListContinuation> {
    let bytes = line.as_bytes();
    let tabs = bytes.iter().take_while(|&&b| b == b'\t').count();
    let mut index = tabs;
    // Quote prefixes, possibly nested
    while index < bytes.len() && bytes[index] == b'>' {
        index += 1;
        if bytes.get(index) == Some(&b' ') {
            index += 1;
        }
    }
    let quote = &line[tabs..index];
    let indent_len = bytes[index..].iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    let indent = &line[index..index + indent_len];
    index += indent_len;

    let rest = &line[index..];
    let marker = if let Some(bullet) = rest.chars().next().filter(|c| matches!(c, '-' | '*' | '+'))
        && rest[1..].starts_with(' ')
    {
        index += 2;
        Some(format!("{bullet} "))
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let delimiter = rest[digits..].chars().next();
        if digits > 0 && digits < 10 && matches!(delimiter, Some('.' | ')')) && rest[digits + 1..].starts_with(' ') {
            index += digits + 2;
            let number: u64 = rest[..digits].parse().ok()?;
            Some(format!("{}{} ", number + 1, delimiter?))
        } else {
            None
        }
    };

    let task = marker.is_some() && {
        let rest = &line[index..];
        let is_task = rest.len() >= 4
            && rest.as_bytes()[0] == b'['
            && matches!(rest.as_bytes()[1], b' ' | b'x' | b'X')
            && rest[2..].starts_with("] ");
        if is_task {
            index += 4;
        }
        is_task
    };

    if marker.is_none() && quote.is_empty() {
        return None;
    }
    if line[index..].trim().is_empty() {
        return Some(ListContinuation::End(tabs..line.len()));
    }
    let mut prefix = format!("{}{quote}{indent}", &line[..tabs]);
    if let Some(marker) = marker {
        prefix.push_str(&marker);
    }
    if task {
        prefix.push_str("[ ] ");
    }
    Some(ListContinuation::Prefix(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefix(line: &str) -> Option<String> {
        match continue_line(line)? {
            ListContinuation::Prefix(prefix) => Some(prefix),
            ListContinuation::End(_) => None,
        }
    }

    #[test]
    fn tabs_at_the_head_stay_on_the_next_line() {
        assert_eq!(prefix("\t> quoted").as_deref(), Some("\t> "));
        assert_eq!(prefix("\t\t- item").as_deref(), Some("\t\t- "));
        assert_eq!(prefix("\t1. one").as_deref(), Some("\t2. "));
        assert_eq!(continue_line("\t- "), Some(ListContinuation::End(1..3)));
        assert_eq!(continue_line("\t> "), Some(ListContinuation::End(1..3)));
        assert_eq!(continue_line("\tplain"), None);
    }

    #[test]
    fn continues_bullets_numbers_tasks_and_quotes() {
        assert_eq!(prefix("- item").as_deref(), Some("- "));
        assert_eq!(prefix("    * nested").as_deref(), Some("    * "));
        assert_eq!(prefix("9. ninth").as_deref(), Some("10. "));
        assert_eq!(prefix("3) third").as_deref(), Some("4) "));
        assert_eq!(prefix("- [x] done").as_deref(), Some("- [ ] "));
        assert_eq!(prefix("> quoted").as_deref(), Some("> "));
        assert_eq!(prefix("> - in a quote").as_deref(), Some("> - "));
        assert_eq!(continue_line("plain text"), None);
        assert_eq!(continue_line("-not a list"), None);
    }

    #[test]
    fn an_empty_item_ends_the_list() {
        assert_eq!(continue_line("- "), Some(ListContinuation::End(0..2)));
        assert_eq!(continue_line("  - [ ] "), Some(ListContinuation::End(0..8)));
        assert_eq!(continue_line("> "), Some(ListContinuation::End(0..2)));
    }
}
