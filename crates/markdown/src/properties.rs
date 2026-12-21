//! Front matter read as properties: the part of YAML that notes use, one line at a
//! time, so that the editor can style each line and the cache can read the values.

use std::ops::Range;

/// A property of the front matter: its key and its value or values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    pub key: String,
    pub values: Vec<String>,
    /// Whether the value is a list, written `[a, b]` or as `- a` lines under the key.
    pub list: bool,
}

/// What one line of front matter holds. Ranges are byte ranges within the line;
/// values leave out their quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyLine {
    /// `key: value`, `key: [a, b]`, or `key:` with its items on the lines below.
    Entry { key: Range<usize>, colon: usize, values: Vec<Range<usize>>, list: bool },
    /// `- value`, an item of the list of the key above.
    Item { dash: usize, value: Option<Range<usize>> },
    Other,
}

/// The range of `text[range]` without surrounding spaces and one pair of quotes.
fn unquote(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let piece = &text[range.clone()];
    let start = range.start + piece.len() - piece.trim_start().len();
    let end = range.end - (piece.len() - piece.trim_end().len());
    if start >= end {
        return None;
    }
    let trimmed = &text[start..end];
    let quoted = trimmed.len() >= 2 && (trimmed.starts_with('"') && trimmed.ends_with('"') || trimmed.starts_with('\'') && trimmed.ends_with('\''));
    Some(if quoted { start + 1..end - 1 } else { start..end })
}

pub fn property_line(line: &str) -> PropertyLine {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    if rest == "-" || rest.starts_with("- ") {
        return PropertyLine::Item { dash: indent, value: unquote(line, indent + 1..line.len()) };
    }
    if rest.starts_with('#') {
        return PropertyLine::Other;
    }
    let Some(colon) = line.find(": ").or_else(|| line.ends_with(':').then(|| line.len() - 1)) else {
        return PropertyLine::Other;
    };
    if colon == indent {
        return PropertyLine::Other;
    }
    let value = colon + 1..line.len();
    let trimmed = line[value.clone()].trim();
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|inner| inner.strip_suffix(']')) {
        let open = line[value.clone()].find('[').unwrap() + value.start + 1;
        let mut values = Vec::new();
        let mut start = open;
        for piece in inner.split(',') {
            values.extend(unquote(line, start..start + piece.len()));
            start += piece.len() + 1;
        }
        return PropertyLine::Entry { key: indent..colon, colon, values, list: true };
    }
    let values = unquote(line, value).into_iter().collect::<Vec<_>>();
    PropertyLine::Entry { key: indent..colon, colon, list: values.is_empty(), values }
}

/// The properties of a front matter's text, without its `---` lines.
pub fn parse_properties(yaml: &str) -> Vec<Property> {
    let mut properties: Vec<Property> = Vec::new();
    for line in yaml.lines() {
        match property_line(line) {
            PropertyLine::Entry { key, values, list, .. } => properties.push(Property {
                key: line[key].to_string(),
                values: values.into_iter().map(|range| line[range].to_string()).collect(),
                list,
            }),
            PropertyLine::Item { value, .. } => {
                if let Some(property) = properties.last_mut() {
                    property.list = true;
                    property.values.extend(value.map(|range| line[range].to_string()));
                }
            }
            PropertyLine::Other => {}
        }
    }
    properties
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(key: &str, values: &[&str], list: bool) -> Property {
        Property { key: key.into(), values: values.iter().map(|value| value.to_string()).collect(), list }
    }

    #[test]
    fn reads_scalars_and_both_kinds_of_list() {
        let yaml = "title: \"A plan\"\ntags: [one, 'two' , three]\naliases:\n  - First\n  - \"Second one\"\nempty:\n# a comment\ncount: 3";
        assert_eq!(
            parse_properties(yaml),
            vec![
                property("title", &["A plan"], false),
                property("tags", &["one", "two", "three"], true),
                property("aliases", &["First", "Second one"], true),
                property("empty", &[], true),
                property("count", &["3"], false),
            ]
        );
    }

    #[test]
    fn gives_each_part_of_a_line() {
        assert_eq!(property_line("tags: [a, b]"), PropertyLine::Entry { key: 0..4, colon: 4, values: vec![7..8, 10..11], list: true });
        assert_eq!(property_line("  - 'x'"), PropertyLine::Item { dash: 2, value: Some(5..6) });
        assert_eq!(property_line("url: https://a.b"), PropertyLine::Entry { key: 0..3, colon: 3, values: vec![5..16], list: false });
        assert_eq!(property_line("plain text"), PropertyLine::Other);
    }
}
