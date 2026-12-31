//! Where the links of a note name their targets, so they can be written again when a
//! file moves.

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag};

use crate::blocks::{blocks, options};

/// A link or embed, by the bytes that name its target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    /// The target as written, without a `#heading` or `|alias` part: `Note`,
    /// `folder/Note`, `../a%20b.md`.
    pub target: String,
    /// Where `target` is in the text.
    pub range: Range<usize>,
    pub wiki: bool,
    pub embed: bool,
    /// A markdown link whose target is in angle brackets, which may hold spaces.
    pub angle: bool,
}

/// The wikilinks, inline links and images of a note that name a file: links to the
/// web, to e-mail addresses and to a heading of the note itself are left out.
pub fn links(text: &str) -> Vec<LinkSpan> {
    let mut spans = Vec::new();
    for block in blocks(text) {
        for mut span in block_links(&block.text, block.first()) {
            span.range = block.source(span.range.start)..block.source(span.range.end);
            spans.push(span);
        }
    }
    spans
}

fn block_links(text: &str, front_matter: bool) -> Vec<LinkSpan> {
    let mut spans = Vec::new();
    for (event, range) in Parser::new_ext(text, options(front_matter)).into_offset_iter() {
        let link_type = match event {
            Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => link_type,
            _ => continue,
        };
        let span = match link_type {
            LinkType::WikiLink { .. } => wiki_target(text, range),
            LinkType::Inline => inline_target(text, range),
            _ => None,
        };
        if let Some(span) = span.filter(|span| names_a_file(&span.target)) {
            spans.push(span);
        }
    }
    spans
}

fn names_a_file(target: &str) -> bool {
    !target.is_empty() && !target.contains("://") && !target.starts_with("mailto:")
}

/// `[[target#heading|alias]]` or `![[target]]`.
fn wiki_target(text: &str, range: Range<usize>) -> Option<LinkSpan> {
    let source = &text[range.clone()];
    let embed = source.starts_with('!');
    let open = source.find("[[")? + 2;
    let close = source.rfind("]]")?;
    let inner = &source[open..close];
    let end = inner.find(['|', '#']).unwrap_or(inner.len());
    let target = &inner[..end];
    let start = range.start + open;
    Some(LinkSpan { target: target.to_string(), range: start..start + target.len(), wiki: true, embed, angle: false })
}

/// `[text](target#fragment "title")`, `[text](<target with spaces>)` or an image.
fn inline_target(text: &str, range: Range<usize>) -> Option<LinkSpan> {
    let source = &text[range.clone()];
    let embed = source.starts_with('!');
    let body_end = source.strip_suffix(')')?.len();
    let open = source[..body_end].rfind("](")? + 2;
    let destination = &source[open..body_end];
    let skipped = destination.len() - destination.trim_start().len();
    let destination = destination.trim_start();
    let (target, offset, angle) = match destination.strip_prefix('<') {
        Some(rest) => (&rest[..rest.find('>')?], 1, true),
        None => (&destination[..destination.find(char::is_whitespace).unwrap_or(destination.len())], 0, false),
    };
    let target = &target[..target.find('#').unwrap_or(target.len())];
    let start = range.start + open + skipped + offset;
    Some(LinkSpan { target: target.to_string(), range: start..start + target.len(), wiki: false, embed, angle })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(text: &str) -> Vec<(String, &str, bool, bool)> {
        links(text).into_iter().map(|span| (span.target.clone(), &text[span.range.clone()], span.wiki, span.embed)).collect()
    }

    #[test]
    fn finds_wikilink_targets_without_heading_or_alias() {
        let text = "See [[Plan]], [[Plan#Goals|the goals]] and ![[pics/a.png]].";
        assert_eq!(
            targets(text),
            vec![
                ("Plan".into(), "Plan", true, false),
                ("Plan".into(), "Plan", true, false),
                ("pics/a.png".into(), "pics/a.png", true, true),
            ]
        );
    }

    #[test]
    fn finds_inline_targets_with_fragments_titles_and_brackets() {
        let text = "[a](../My%20Note.md#part \"t\") ![b](<pics/a b.png>) [w](https://x.org) [h](#top)";
        let spans = links(text);
        assert_eq!(spans.len(), 2);
        assert_eq!(&text[spans[0].range.clone()], "../My%20Note.md");
        assert!(!spans[0].angle && !spans[0].embed);
        assert_eq!(&text[spans[1].range.clone()], "pics/a b.png");
        assert!(spans[1].angle && spans[1].embed);
    }

    #[test]
    fn skips_code() {
        assert!(links("`[[Plan]]`\n\n```\n[a](b.md)\n```\n").is_empty());
    }
}
