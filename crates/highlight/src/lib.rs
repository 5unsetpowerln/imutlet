//! Syntax highlighting of the code in fenced code blocks, with tree-sitter.
//!
//! Each language's highlight query names captures such as `keyword` or
//! `function.method`; they are reduced to a small set of token kinds that a theme
//! gives colors to. Languages are configured the first time they are used.

use std::collections::HashMap;
use std::ops::Range;

use tree_sitter::Language;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter as TsHighlighter};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    Keyword,
    String,
    Escape,
    Comment,
    Number,
    Constant,
    Function,
    Type,
    Property,
    Attribute,
    Tag,
    Operator,
    Punctuation,
    /// Built-in variables such as `self` and `this`.
    Variable,
    Label,
    Module,
}

/// The capture names recognized, each with its token. tree-sitter-highlight matches a
/// capture to the longest listed name that prefixes it, so `function.method` falls
/// back to `function`. Plain `variable` is left out on purpose: coloring every
/// identifier makes code harder to read.
const CAPTURES: &[(&str, Token)] = &[
    ("attribute", Token::Attribute),
    ("boolean", Token::Constant),
    ("comment", Token::Comment),
    ("constant", Token::Constant),
    ("constructor", Token::Type),
    ("escape", Token::Escape),
    ("function", Token::Function),
    ("keyword", Token::Keyword),
    ("label", Token::Label),
    ("module", Token::Module),
    ("namespace", Token::Module),
    ("number", Token::Number),
    ("operator", Token::Operator),
    ("property", Token::Property),
    ("punctuation", Token::Punctuation),
    ("string", Token::String),
    ("string.escape", Token::Escape),
    ("tag", Token::Tag),
    ("type", Token::Type),
    ("variable.builtin", Token::Variable),
];

/// The canonical name of a language from what a fence's info string calls it.
pub fn language_name(alias: &str) -> Option<&'static str> {
    Some(match alias.to_ascii_lowercase().as_str() {
        "rust" | "rs" => "rust",
        "python" | "py" | "python3" => "python",
        "javascript" | "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "typescript" | "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "json" | "jsonc" => "json",
        "bash" | "sh" | "shell" | "zsh" => "bash",
        "c" | "h" => "c",
        "go" | "golang" => "go",
        "html" | "htm" => "html",
        "css" => "css",
        _ => return None,
    })
}

/// The grammar, highlight query and injection query of a canonical language name.
fn grammar(name: &str) -> Option<(Language, String, &'static str)> {
    let javascript = format!(
        "{}\n{}",
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
    );
    // The TypeScript queries cover only what TypeScript adds; the JavaScript ones
    // come after them, so the TypeScript patterns win where both match.
    let typescript = format!(
        "{}\n{}",
        tree_sitter_typescript::HIGHLIGHTS_QUERY,
        tree_sitter_javascript::HIGHLIGHT_QUERY
    );
    Some(match name {
        "rust" => (
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::HIGHLIGHTS_QUERY.to_string(),
            tree_sitter_rust::INJECTIONS_QUERY,
        ),
        "python" => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.to_string(), ""),
        "javascript" => (
            tree_sitter_javascript::LANGUAGE.into(),
            javascript,
            tree_sitter_javascript::INJECTIONS_QUERY,
        ),
        "typescript" => (tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), typescript, ""),
        "tsx" => (
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            format!("{typescript}\n{}", tree_sitter_javascript::JSX_HIGHLIGHT_QUERY),
            "",
        ),
        "json" => (tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY.to_string(), ""),
        "bash" => (tree_sitter_bash::LANGUAGE.into(), tree_sitter_bash::HIGHLIGHT_QUERY.to_string(), ""),
        "c" => (tree_sitter_c::LANGUAGE.into(), tree_sitter_c::HIGHLIGHT_QUERY.to_string(), ""),
        "go" => (tree_sitter_go::LANGUAGE.into(), tree_sitter_go::HIGHLIGHTS_QUERY.to_string(), ""),
        "html" => (
            tree_sitter_html::LANGUAGE.into(),
            tree_sitter_html::HIGHLIGHTS_QUERY.to_string(),
            tree_sitter_html::INJECTIONS_QUERY,
        ),
        "css" => (tree_sitter_css::LANGUAGE.into(), tree_sitter_css::HIGHLIGHTS_QUERY.to_string(), ""),
        _ => return None,
    })
}

/// Highlights code. It keeps a parser and the configured languages, so keep one
/// and reuse it; it is not shared between threads.
pub struct Highlighter {
    highlighter: TsHighlighter,
    configs: HashMap<&'static str, Option<HighlightConfiguration>>,
}

impl Default for Highlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl Highlighter {
    pub fn new() -> Self {
        Self {
            highlighter: TsHighlighter::new(),
            configs: HashMap::new(),
        }
    }

    fn ensure(&mut self, name: &'static str) -> bool {
        self.configs
            .entry(name)
            .or_insert_with(|| {
                let (language, highlights, injections) = grammar(name)?;
                let mut config = HighlightConfiguration::new(language, name, &highlights, injections, "")
                    .inspect_err(|error| eprintln!("the {name} highlight query does not compile: {error}"))
                    .ok()?;
                let names: Vec<&str> = CAPTURES.iter().map(|(name, _)| *name).collect();
                config.configure(&names);
                Some(config)
            })
            .is_some()
    }

    /// Tokens of `code` in `language` (any alias), as byte ranges that do not overlap,
    /// in order. Unknown languages and code that fails to parse give no tokens.
    pub fn highlight(&mut self, language: &str, code: &str) -> Vec<(Range<usize>, Token)> {
        let Some(name) = language_name(language) else {
            return Vec::new();
        };
        if !self.ensure(name) {
            return Vec::new();
        }
        // Languages that other languages embed, configured before the borrow below.
        if name == "html" {
            self.ensure("javascript");
            self.ensure("css");
        }
        let configs = &self.configs;
        let Some(Some(config)) = configs.get(name) else {
            return Vec::new();
        };
        // The two Nones are the text encoding (UTF-8 by default) and a cancellation flag.
        let Ok(events) = self.highlighter.highlight(config, code.as_bytes(), None, None, |injected| {
            configs.get(language_name(injected)?)?.as_ref()
        }) else {
            return Vec::new();
        };
        let mut stack: Vec<Token> = Vec::new();
        let mut tokens: Vec<(Range<usize>, Token)> = Vec::new();
        for event in events {
            match event {
                Ok(HighlightEvent::HighlightStart(highlight)) => stack.push(CAPTURES[highlight.0].1),
                Ok(HighlightEvent::HighlightEnd) => {
                    stack.pop();
                }
                Ok(HighlightEvent::Source { start, end }) => {
                    let Some(&token) = stack.last() else {
                        continue;
                    };
                    match tokens.last_mut() {
                        Some((range, last)) if *last == token && range.end == start => range.end = end,
                        _ => tokens.push((start..end, token)),
                    }
                }
                Err(_) => return Vec::new(),
            }
        }
        tokens
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(language: &str, code: &str, expected: &[(&str, Token)]) {
        let mut highlighter = Highlighter::new();
        let tokens = highlighter.highlight(language, code);
        let named: Vec<(&str, Token)> = tokens.iter().map(|(range, token)| (&code[range.clone()], *token)).collect();
        for want in expected {
            assert!(named.contains(want), "{language}: {want:?} not in {named:?}");
        }
    }

    #[test]
    fn rust() {
        check(
            "rs",
            "fn main() {\n    let s = \"hi\"; // note\n}",
            &[("fn", Token::Keyword), ("let", Token::Keyword), ("\"hi\"", Token::String), ("// note", Token::Comment), ("main", Token::Function)],
        );
    }

    #[test]
    fn python() {
        check(
            "py",
            "def f(x):\n    return 'a'  # c",
            &[("def", Token::Keyword), ("return", Token::Keyword), ("'a'", Token::String), ("# c", Token::Comment), ("f", Token::Function)],
        );
    }

    #[test]
    fn javascript_and_typescript() {
        check("js", "const x = 1; // c", &[("const", Token::Keyword), ("1", Token::Number), ("// c", Token::Comment)]);
        check(
            "ts",
            "let n: number = 1; // c",
            &[("let", Token::Keyword), ("number", Token::Type), ("1", Token::Number), ("// c", Token::Comment)],
        );
        check("tsx", "const e = <div />;", &[("const", Token::Keyword), ("div", Token::Tag)]);
    }

    #[test]
    fn json_bash_c_go() {
        check("json", "{\"a\": 1, \"b\": true}", &[("1", Token::Number), ("true", Token::Constant)]);
        check("sh", "echo \"hi\" # c", &[("\"hi\"", Token::String), ("# c", Token::Comment)]);
        check("c", "int main(void) { return 0; } // c", &[("int", Token::Type), ("return", Token::Keyword), ("0", Token::Number), ("// c", Token::Comment)]);
        check("golang", "func main() { x := \"s\" } // c", &[("func", Token::Keyword), ("\"s\"", Token::String), ("// c", Token::Comment)]);
    }

    #[test]
    fn html_and_css() {
        check("html", "<p class=\"a\">hi</p><!-- c -->", &[("p", Token::Tag), ("class", Token::Attribute), ("<!-- c -->", Token::Comment)]);
        check("css", "a { color: red; } /* c */", &[("a", Token::Tag), ("color", Token::Property), ("/* c */", Token::Comment)]);
        // Script inside HTML is highlighted as JavaScript.
        check("html", "<script>let x = 1;</script>", &[("let", Token::Keyword)]);
    }

    #[test]
    fn unknown_languages_give_nothing() {
        let mut highlighter = Highlighter::new();
        assert!(highlighter.highlight("brainfuck", "+++.").is_empty());
        assert!(highlighter.highlight("", "x").is_empty());
    }
}
