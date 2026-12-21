//! Fuzzy matching for pickers: a query matches a text when its characters appear in
//! it in order, ignoring case and the query's spaces.

/// How well `query` matches `text`, and the byte offsets of the characters it
/// matched; `None` if it does not. A higher score is a better match: characters
/// next to each other, at the start of words, and early in the text count most.
pub fn fuzzy_match(query: &str, text: &str) -> Option<(i64, Vec<usize>)> {
    let query: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let lower: Vec<char> = chars.iter().map(|&(_, c)| c.to_lowercase().next().unwrap_or(c)).collect();
    let word_start = |index: usize| {
        index == 0 || {
            let previous = chars[index - 1].1;
            let current = chars[index].1;
            !previous.is_alphanumeric() || (previous.is_lowercase() && current.is_uppercase())
        }
    };
    let mut best: Option<(i64, Vec<usize>)> = None;
    for start in (0..lower.len()).filter(|&index| lower[index] == query[0]) {
        let mut positions = vec![start];
        let mut at = start + 1;
        for &wanted in &query[1..] {
            // Prefer the next character that starts a word, then the next one at all.
            let rest = at..lower.len();
            let found = rest.clone().find(|&index| lower[index] == wanted && (index == at || word_start(index)));
            match found.or_else(|| rest.clone().find(|&index| lower[index] == wanted)) {
                Some(index) => {
                    positions.push(index);
                    at = index + 1;
                }
                None => break,
            }
        }
        if positions.len() < query.len() {
            break;
        }
        let mut score = 0i64;
        for (number, &index) in positions.iter().enumerate() {
            score += 10;
            if word_start(index) {
                score += 12;
            }
            if number > 0 && positions[number - 1] + 1 == index {
                score += 16;
            } else if number > 0 {
                score -= (index - positions[number - 1]) as i64;
            }
        }
        score -= start as i64;
        if best.as_ref().is_none_or(|(best, _)| score > *best) {
            best = Some((score, positions.iter().map(|&index| chars[index].0).collect()));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, text: &str) -> i64 {
        fuzzy_match(query, text).map_or(i64::MIN, |(score, _)| score)
    }

    #[test]
    fn matches_in_order_ignoring_case_and_spaces() {
        assert!(fuzzy_match("gls", "Goals").is_some());
        assert!(fuzzy_match("sl", "Goals").is_none());
        assert_eq!(fuzzy_match("my note", "My Note.md").unwrap().1, vec![0, 1, 3, 4, 5, 6]);
    }

    #[test]
    fn prefers_word_starts_and_runs() {
        assert!(score("pl", "plans") > score("pl", "apple"));
        assert!(score("dn", "daily notes") > score("dn", "garden"));
        assert!(score("note", "notes") > score("note", "n-o-t-e"));
    }

    #[test]
    fn matches_japanese_by_character() {
        let (_, positions) = fuzzy_match("\u{65e5}\u{8a18}", "\u{65e5}\u{3005}\u{306e}\u{8a18}\u{9332}").unwrap();
        assert_eq!(positions, vec![0, 9]);
    }
}
