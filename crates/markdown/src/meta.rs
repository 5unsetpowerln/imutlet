//! What a note says about itself, for the panes that list it: its headings, for the
//! outline, and its tags, for the tag pane and search.

use pulldown_cmark::{Event, MetadataBlockKind, Parser, Tag, TagEnd};

use crate::blocks::{blocks, options};

use crate::properties::{Property, parse_properties};

/// A heading of a note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    /// Its text without markup.
    pub text: String,
    /// Where its line starts in the note, after the tabs that indent it.
    pub offset: usize,
}

/// The length of the tag name after a `#` at `index` of `text`, if it starts one: the
/// `#` comes at the start of a line or after a space, and the name is letters,
/// digits, `_`, `-` and `/` (for nested tags), not only digits.
pub fn tag_length(text: &str, index: usize) -> Option<usize> {
    if !text[index..].starts_with('#') || !text[..index].chars().next_back().is_none_or(char::is_whitespace) {
        return None;
    }
    let name: usize = text[index + 1..]
        .chars()
        .take_while(|&c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
        .map(char::len_utf8)
        .sum();
    let name_text = &text[index + 1..index + 1 + name];
    (name > 0 && !name_text.bytes().all(|b| b.is_ascii_digit())).then_some(name)
}

pub fn headings(text: &str) -> Vec<Heading> {
    let mut headings = Vec::new();
    for block in blocks(text) {
        for mut heading in block_headings(&block.text, block.first()) {
            heading.offset = block.source(heading.offset);
            headings.push(heading);
        }
    }
    headings
}

fn block_headings(text: &str, front_matter: bool) -> Vec<Heading> {
    let mut headings = Vec::new();
    let mut open: Option<Heading> = None;
    for (event, range) in Parser::new_ext(text, options(front_matter)).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let offset = text[..range.start].rfind('\n').map_or(0, |index| index + 1);
                open = Some(Heading { level: level as u8, text: String::new(), offset });
            }
            Event::End(TagEnd::Heading(_)) => headings.extend(open.take()),
            Event::Text(part) | Event::Code(part) => {
                if let Some(heading) = open.as_mut() {
                    heading.text.push_str(&part);
                }
            }
            _ => {}
        }
    }
    for heading in &mut headings {
        heading.text = heading.text.trim().to_string();
    }
    headings
}

/// The note's tags without their `#`, each once, in the order they first appear,
/// front matter first.
pub fn tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for block in blocks(text) {
        block_tags(&block.text, block.first(), &mut tags);
    }
    tags
}

fn block_tags(text: &str, front_matter: bool, tags: &mut Vec<String>) {
    let mut add = |tag: &str| {
        let tag = tag.trim().trim_start_matches('#');
        if !tag.is_empty() && !tags.iter().any(|known| known == tag) {
            tags.push(tag.to_string());
        }
    };
    let mut in_front_matter = false;
    let mut in_code = false;
    for (event, range) in Parser::new_ext(text, options(front_matter)).into_offset_iter() {
        match event {
            Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)) => in_front_matter = true,
            Event::End(TagEnd::MetadataBlock(_)) => in_front_matter = false,
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => in_code = false,
            Event::Text(yaml) if in_front_matter => front_matter_tags(&yaml).iter().for_each(|tag| add(tag)),
            Event::Text(_) if !in_code => {
                for (index, _) in text[range.clone()].match_indices('#') {
                    let at = range.start + index;
                    if let Some(length) = tag_length(text, at) {
                        add(&text[at + 1..at + 1 + length]);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Splits a property's values, a list's as they are and a single value at `separators`.
fn property_values(properties: &[Property], keys: &[&str], separators: &[char]) -> Vec<String> {
    let mut values = Vec::new();
    for property in properties.iter().filter(|property| keys.contains(&property.key.as_str())) {
        for value in &property.values {
            if property.list {
                values.push(value.trim_start_matches('#').to_string());
            } else {
                values.extend(value.split(separators).map(|piece| piece.trim().trim_start_matches('#')).filter(|piece| !piece.is_empty()).map(str::to_string));
            }
        }
    }
    values
}

/// The `tags` of YAML front matter: `tags: [a, b]`, `tags: a b`, or a list of
/// `- a` lines under `tags:`.
fn front_matter_tags(yaml: &str) -> Vec<String> {
    property_values(&parse_properties(yaml), &["tags", "tag"], &[',', ' '])
}

/// The note's front matter as properties, or none when it has no front matter.
pub fn properties(text: &str) -> Vec<Property> {
    let mut parser = Parser::new_ext(text, options(true));
    if !matches!(parser.next(), Some(Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)))) {
        return Vec::new();
    }
    match parser.next() {
        Some(Event::Text(yaml)) => parse_properties(&yaml),
        _ => Vec::new(),
    }
}

/// The other names the note goes by, from `aliases` (or `alias`) in its front matter.
pub fn aliases(text: &str) -> Vec<String> {
    property_values(&properties(text), &["aliases", "alias"], &[','])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_headings_without_markup() {
        let text = "# Title\n\nText\n\n## A **bold** `code` part\n\n### Third\n";
        let found: Vec<(u8, String, usize)> = headings(text).into_iter().map(|h| (h.level, h.text, h.offset)).collect();
        assert_eq!(found, vec![(1, "Title".into(), 0), (2, "A bold code part".into(), 15), (3, "Third".into(), 42)]);
    }

    #[test]
    fn finds_tags_outside_code() {
        let text = "#start of line and #project/alpha, #\u{65e5}\u{672c}\n\n`#incode` #123 x#no\n\n```\n#fenced\n```\n#start again\n";
        assert_eq!(tags(text), vec!["start", "project/alpha", "\u{65e5}\u{672c}"]);
    }

    #[test]
    fn reads_aliases_from_front_matter() {
        assert_eq!(aliases("---\naliases:\n  - First name\n  - Other\n---\nText"), vec!["First name", "Other"]);
        assert_eq!(aliases("---\nalias: One, Two words\n---\n"), vec!["One", "Two words"]);
        assert_eq!(aliases("No front matter\naliases: x"), Vec::<String>::new());
    }

    #[test]
    fn reads_front_matter_tags() {
        assert_eq!(tags("---\ntags: [a, \"b\"]\n---\n#c\n"), vec!["a", "b", "c"]);
        assert_eq!(tags("---\ntitle: x\ntags:\n  - one\n  - two\n---\nbody\n"), vec!["one", "two"]);
    }
}
