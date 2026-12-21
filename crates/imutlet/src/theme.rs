//! Colors and fonts. One dark theme for now.

use gpui::{Font, FontFallbacks, Hsla, Rgba, font, rgb, rgba};
use imutlet_highlight::Token;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn color_alpha(hex_with_alpha: u32) -> Hsla {
    Rgba::from(rgba(hex_with_alpha)).into()
}

pub const BACKGROUND: u32 = 0x1e1e2e;
pub const SURFACE: u32 = 0x181825;
pub const PANEL: u32 = 0x11111b;
pub const BORDER: u32 = 0x313244;
pub const TEXT: u32 = 0xcdd6f4;
pub const HEADING: u32 = 0xf2f4fd;
pub const MUTED: u32 = 0x7f849c;
pub const LINK: u32 = 0x89b4fa;
pub const TAG: u32 = 0xcba6f7;
pub const ACCENT: u32 = 0xf5c2e7;
pub const INLINE_CODE: u32 = 0xf5c2e7;
pub const INLINE_CODE_BACKGROUND: u32 = 0x313244;
pub const CODE_BACKGROUND: u32 = 0x181825;
pub const HIGHLIGHT_BACKGROUND: u32 = 0xf9e2af55;
pub const QUOTE_BAR: u32 = 0x585b70;
pub const QUOTE_TEXT: u32 = 0xbac2de;
pub const SELECTION: u32 = 0x89b4fa44;
/// Matches of the find bar, behind the text.
pub const FIND_MATCH: u32 = 0xfab38740;
pub const CURSOR: u32 = 0xf5e0dc;
pub const ERROR: u32 = 0xf38ba8;

pub fn token_color(token: Token) -> u32 {
    match token {
        Token::Keyword => 0xcba6f7,
        Token::String => 0xa6e3a1,
        Token::Escape => 0xf5c2e7,
        Token::Comment => 0x6c7086,
        Token::Number | Token::Constant => 0xfab387,
        Token::Function => 0x89b4fa,
        Token::Type | Token::Attribute | Token::Module => 0xf9e2af,
        Token::Property => 0x89dceb,
        Token::Tag => 0x89b4fa,
        Token::Operator => 0x94e2d5,
        Token::Punctuation => 0x9399b2,
        Token::Variable => 0xf38ba8,
        Token::Label => 0x74c7ec,
    }
}

fn with_fallbacks(family: &str, fallbacks: &[&str]) -> Font {
    let mut font = font(family.to_string());
    font.fallbacks = Some(FontFallbacks::from_fonts(fallbacks.iter().map(|name| name.to_string()).collect()));
    font
}

/// The font for prose. It must cover Japanese, so each OS gets a family that does.
pub fn text_font() -> Font {
    if cfg!(target_os = "macos") {
        with_fallbacks("Hiragino Sans", &["Helvetica Neue"])
    } else if cfg!(target_os = "windows") {
        with_fallbacks("Yu Gothic UI", &["Meiryo UI", "Segoe UI"])
    } else {
        with_fallbacks("Noto Sans CJK JP", &["IPAexGothic", "Droid Sans Fallback", "DejaVu Sans"])
    }
}

/// The font for code, also covering Japanese in comments and strings.
pub fn mono_font() -> Font {
    if cfg!(target_os = "macos") {
        with_fallbacks("Menlo", &["Hiragino Sans"])
    } else if cfg!(target_os = "windows") {
        with_fallbacks("Consolas", &["Yu Gothic UI", "MS Gothic"])
    } else {
        with_fallbacks("Noto Sans Mono CJK JP", &["DejaVu Sans Mono", "IPAGothic"])
    }
}
