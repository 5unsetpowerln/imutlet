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

/// Every canonical language name, as `grammar` knows them.
pub const LANGUAGES: &[&str] = &[
    "asm", "bash", "c", "cmake", "cpp", "csharp", "css", "dart", "diff", "elixir", "elm", "erlang", "fish", "gleam", "go",
    "haskell", "html", "ini", "java", "javascript", "json", "lua", "make", "markdown", "markdown_inline", "nix", "objc",
    "php", "php_only", "powershell", "proto", "python", "r", "racket", "regex", "ruby", "rust", "scala", "scheme", "sql",
    "svelte", "swift", "toml", "tsx", "typescript", "typst", "vim", "xml", "yaml", "zig",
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
        "bash" | "sh" | "shell" | "zsh" | "console" => "bash",
        "c" | "h" => "c",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hxx" | "hh" | "h++" | "cu" | "cuda" | "arduino" | "ino" => "cpp",
        "csharp" | "cs" | "c#" => "csharp",
        "go" | "golang" => "go",
        "html" | "htm" | "xhtml" => "html",
        "css" => "css",
        "java" => "java",
        "swift" => "swift",
        "ruby" | "rb" => "ruby",
        "php" => "php",
        "lua" => "lua",
        "haskell" | "hs" => "haskell",
        "scala" | "sc" => "scala",
        "zig" => "zig",
        "elixir" | "ex" | "exs" => "elixir",
        "erlang" | "erl" => "erlang",
        "r" => "r",
        "sql" | "mysql" | "postgresql" | "postgres" | "psql" | "sqlite" | "plsql" => "sql",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "xml" | "svg" | "plist" | "xsl" | "xslt" | "rss" | "atom" => "xml",
        "markdown" | "md" => "markdown",
        "markdown_inline" => "markdown_inline",
        "make" | "makefile" | "mk" | "mak" => "make",
        "diff" | "patch" => "diff",
        "nix" => "nix",
        "regex" | "regexp" => "regex",
        "powershell" | "ps1" | "pwsh" | "ps" => "powershell",
        "dart" => "dart",
        "objc" | "objective-c" | "objectivec" | "obj-c" => "objc",
        "fish" => "fish",
        "cmake" => "cmake",
        "proto" | "protobuf" => "proto",
        "vim" | "viml" | "vimscript" => "vim",
        "svelte" => "svelte",
        "elm" => "elm",
        "gleam" => "gleam",
        "asm" | "assembly" | "nasm" | "x86asm" | "s" => "asm",
        "racket" | "rkt" => "racket",
        "scheme" | "scm" => "scheme",
        "typst" | "typ" => "typst",
        "ini" | "cfg" | "dosini" | "editorconfig" | "gitconfig" => "ini",
        _ => return None,
    })
}

/// The languages a language may embed, configured before it is highlighted so that
/// its injections find them.
fn embedded(name: &str) -> &'static [&'static str] {
    match name {
        "html" => &["javascript", "css"],
        "svelte" => &["javascript", "typescript", "css"],
        "markdown" => &["markdown_inline", "yaml", "toml", "html"],
        _ => &[],
    }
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
        // The C++ and Objective-C queries cover only what they add to C, and Svelte's
        // what it adds to HTML; the base query comes after, as for TypeScript.
        "cpp" => (
            tree_sitter_cpp::LANGUAGE.into(),
            format!("{}\n{}", tree_sitter_cpp::HIGHLIGHT_QUERY, tree_sitter_c::HIGHLIGHT_QUERY),
            "",
        ),
        "objc" => (
            tree_sitter_objc::LANGUAGE.into(),
            format!("{}\n{}", tree_sitter_objc::HIGHLIGHTS_QUERY, tree_sitter_c::HIGHLIGHT_QUERY),
            tree_sitter_objc::INJECTIONS_QUERY,
        ),
        "svelte" => (
            tree_sitter_svelte_ng::LANGUAGE.into(),
            format!("{}\n{}", tree_sitter_svelte_ng::HIGHLIGHTS_QUERY, tree_sitter_html::HIGHLIGHTS_QUERY),
            tree_sitter_svelte_ng::INJECTIONS_QUERY,
        ),
        "csharp" => plain(tree_sitter_c_sharp::LANGUAGE.into(), tree_sitter_c_sharp::HIGHLIGHTS_QUERY),
        "java" => plain(tree_sitter_java::LANGUAGE.into(), tree_sitter_java::HIGHLIGHTS_QUERY),
        "swift" => plain(tree_sitter_swift::LANGUAGE.into(), tree_sitter_swift::HIGHLIGHTS_QUERY),
        "ruby" => plain(tree_sitter_ruby::LANGUAGE.into(), tree_sitter_ruby::HIGHLIGHTS_QUERY),
        // PHP in a page of HTML, opened with "<?php", or PHP alone.
        "php" => plain(tree_sitter_php::LANGUAGE_PHP.into(), tree_sitter_php::HIGHLIGHTS_QUERY),
        "php_only" => plain(tree_sitter_php::LANGUAGE_PHP_ONLY.into(), tree_sitter_php::HIGHLIGHTS_QUERY),
        "lua" => plain(tree_sitter_lua::LANGUAGE.into(), tree_sitter_lua::HIGHLIGHTS_QUERY),
        "haskell" => plain(tree_sitter_haskell::LANGUAGE.into(), tree_sitter_haskell::HIGHLIGHTS_QUERY),
        "scala" => plain(tree_sitter_scala::LANGUAGE.into(), tree_sitter_scala::HIGHLIGHTS_QUERY),
        "zig" => plain(tree_sitter_zig::LANGUAGE.into(), tree_sitter_zig::HIGHLIGHTS_QUERY),
        "elixir" => plain(tree_sitter_elixir::LANGUAGE.into(), tree_sitter_elixir::HIGHLIGHTS_QUERY),
        "erlang" => plain(tree_sitter_erlang::LANGUAGE.into(), tree_sitter_erlang::HIGHLIGHTS_QUERY),
        "r" => plain(tree_sitter_r::LANGUAGE.into(), tree_sitter_r::HIGHLIGHTS_QUERY),
        "sql" => plain(tree_sitter_sequel::LANGUAGE.into(), tree_sitter_sequel::HIGHLIGHTS_QUERY),
        "yaml" => plain(tree_sitter_yaml::LANGUAGE.into(), tree_sitter_yaml::HIGHLIGHTS_QUERY),
        "toml" => plain(tree_sitter_toml_ng::LANGUAGE.into(), tree_sitter_toml_ng::HIGHLIGHTS_QUERY),
        "xml" => plain(tree_sitter_xml::LANGUAGE_XML.into(), tree_sitter_xml::XML_HIGHLIGHT_QUERY),
        "markdown" => (
            tree_sitter_md::LANGUAGE.into(),
            tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.to_string(),
            tree_sitter_md::INJECTION_QUERY_BLOCK,
        ),
        "markdown_inline" => (
            tree_sitter_md::INLINE_LANGUAGE.into(),
            tree_sitter_md::HIGHLIGHT_QUERY_INLINE.to_string(),
            tree_sitter_md::INJECTION_QUERY_INLINE,
        ),
        "make" => plain(tree_sitter_make::LANGUAGE.into(), tree_sitter_make::HIGHLIGHTS_QUERY),
        "diff" => plain(tree_sitter_diff::LANGUAGE.into(), tree_sitter_diff::HIGHLIGHTS_QUERY),
        "nix" => plain(tree_sitter_nix::LANGUAGE.into(), tree_sitter_nix::HIGHLIGHTS_QUERY),
        "regex" => plain(tree_sitter_regex::LANGUAGE.into(), tree_sitter_regex::HIGHLIGHTS_QUERY),
        "powershell" => plain(tree_sitter_powershell::LANGUAGE.into(), tree_sitter_powershell::HIGHLIGHTS_QUERY),
        "dart" => plain(tree_sitter_dart::LANGUAGE.into(), tree_sitter_dart::HIGHLIGHTS_QUERY),
        "fish" => plain(tree_sitter_fish::language(), tree_sitter_fish::HIGHLIGHTS_QUERY),
        "cmake" => plain(tree_sitter_cmake::LANGUAGE.into(), tree_sitter_cmake::HIGHLIGHTS_QUERY),
        "proto" => plain(tree_sitter_proto::LANGUAGE.into(), tree_sitter_proto::HIGHLIGHTS_QUERY),
        "vim" => plain(tree_sitter_vim::language(), tree_sitter_vim::HIGHLIGHTS_QUERY),
        "elm" => plain(tree_sitter_elm::LANGUAGE.into(), tree_sitter_elm::HIGHLIGHTS_QUERY),
        "gleam" => plain(tree_sitter_gleam::LANGUAGE.into(), tree_sitter_gleam::HIGHLIGHT_QUERY),
        "asm" => plain(tree_sitter_asm::LANGUAGE.into(), tree_sitter_asm::HIGHLIGHTS_QUERY),
        "racket" => plain(tree_sitter_racket::LANGUAGE.into(), tree_sitter_racket::HIGHLIGHTS_QUERY),
        "scheme" => plain(tree_sitter_scheme::LANGUAGE.into(), tree_sitter_scheme::HIGHLIGHTS_QUERY),
        "typst" => plain(tree_sitter_typst::LANGUAGE.into(), tree_sitter_typst::HIGHLIGHTS_QUERY),
        "ini" => plain(tree_sitter_ini::LANGUAGE.into(), tree_sitter_ini::HIGHLIGHTS_QUERY),
        _ => return None,
    })
}

/// A query without the captures that only mark text for a spell checker. Some
/// queries put one after the capture that names a node's highlight, as in
/// `@comment @spell`, and tree-sitter-highlight takes the last capture of a node,
/// which would leave such nodes uncolored.
fn without_markers(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut rest = query;
    while let Some(at) = rest.find('@') {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let end = after[1..].find(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_' || c == '-')).map_or(after.len(), |end| end + 1);
        let capture = &after[..end];
        if capture != "@spell" && capture != "@nospell" {
            out.push_str(capture);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// A language highlighted by its own query alone, with nothing embedded.
fn plain(language: Language, highlights: &str) -> (Language, String, &'static str) {
    (language, highlights.to_string(), "")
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
                let highlights = without_markers(&highlights);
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
        let Some(mut name) = language_name(language) else {
            return Vec::new();
        };
        if name == "php" && !code.trim_start().starts_with("<?") {
            name = "php_only";
        }
        if !self.ensure(name) {
            return Vec::new();
        }
        // Languages that this one embeds, configured before the borrow below.
        for embedded in embedded(name) {
            self.ensure(embedded);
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
    fn spell_markers_leave_the_highlight_in_place() {
        assert_eq!(without_markers("(comment) @comment @spell\n(x) @nospell @string"), "(comment) @comment \n(x)  @string");
    }

    #[test]
    fn every_language_has_a_query_that_compiles() {
        let mut highlighter = Highlighter::new();
        for name in LANGUAGES {
            assert!(highlighter.ensure(name), "{name}");
        }
    }

    #[test]
    fn cpp() {
        check(
            "cpp",
            "#include <vector>\nclass A { public: int f() const { return 1; } };\nauto s = \"hi\"; // c\nnamespace n {}",
            &[
                ("class", Token::Keyword),
                ("public", Token::Keyword),
                ("int", Token::Type),
                ("return", Token::Keyword),
                ("1", Token::Number),
                ("\"hi\"", Token::String),
                ("// c", Token::Comment),
            ],
        );
        check("c++", "template <typename T> T x;", &[("template", Token::Keyword), ("typename", Token::Keyword)]);
    }

    #[test]
    fn more_languages() {
        check("java", "class A { int f() { return 1; } } // c", &[("class", Token::Keyword), ("return", Token::Keyword), ("// c", Token::Comment)]);
        check("cs", "class A { int F() => 1; } // c", &[("class", Token::Keyword), ("// c", Token::Comment)]);
        check("swift", "let x = \"s\" // c\n", &[("let", Token::Keyword), ("\"s\"", Token::String), ("// c", Token::Comment)]);
        check("rb", "def f\n  'a' # c\nend", &[("def", Token::Keyword), ("'a'", Token::String), ("# c", Token::Comment)]);
        check("php", "function f() { return 'a'; } // c", &[("function", Token::Keyword), ("'a'", Token::String)]);
        check("php", "<?php echo 'a';", &[("echo", Token::Keyword), ("'a'", Token::String)]);
        check("lua", "local x = 'a' -- c", &[("local", Token::Keyword), ("'a'", Token::String), ("-- c", Token::Comment)]);
        check("sql", "SELECT a FROM t WHERE b = 'x'; -- c", &[("SELECT", Token::Keyword), ("FROM", Token::Keyword), ("'x'", Token::String)]);
        check("yml", "a: 'x' # c", &[("'x'", Token::String), ("# c", Token::Comment)]);
        check("toml", "[a]\nb = \"x\" # c", &[("\"x\"", Token::String), ("# c", Token::Comment)]);
        check("hs", "f x = x + 1 -- c", &[("1", Token::Number), ("-- c", Token::Comment)]);
        check("zig", "const x: u8 = 1; // c", &[("const", Token::Keyword), ("// c", Token::Comment)]);
        check("xml", "<a b=\"c\">d</a>", &[("a", Token::Tag)]);
        check("diff", "-old\n+new", &[]);
        check("objc", "@interface A : NSObject\n@end\nint x = 1; // c", &[("int", Token::Type), ("// c", Token::Comment)]);
        // Script inside Svelte is highlighted as JavaScript.
        check("svelte", "<script>let x = 1;</script><p>{x}</p>", &[("let", Token::Keyword)]);
    }

    #[test]
    fn unknown_languages_give_nothing() {
        let mut highlighter = Highlighter::new();
        assert!(highlighter.highlight("brainfuck", "+++.").is_empty());
        assert!(highlighter.highlight("", "x").is_empty());
    }
}
