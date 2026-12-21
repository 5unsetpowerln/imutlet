//! Colors and fonts. The colours below are the dark theme's (Catppuccin Mocha);
//! every colour is turned into one through `color` or `color_alpha`, which give the
//! light theme's counterpart (Catppuccin Latte) while the light theme is on, so the
//! whole app switches at once.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use gpui::{Font, FontFallbacks, Hsla, Rgba, font, rgb, rgba};
use imutlet_highlight::Token;

static LIGHT: AtomicBool = AtomicBool::new(false);
/// The size of a note's text relative to the default, as f32 bits.
static TEXT_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

pub fn set_light(light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
}

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

/// The size of a note's text; the default is 1.
pub fn text_scale() -> f32 {
    f32::from_bits(TEXT_SCALE.load(Ordering::Relaxed))
}

pub fn set_text_scale(scale: f32) {
    TEXT_SCALE.store(scale.clamp(0.5, 2.5).to_bits(), Ordering::Relaxed);
}

/// The light theme's colour for a dark theme's.
fn light(hex: u32) -> u32 {
    match hex {
        0x1e1e2e => 0xeff1f5,
        0x181825 => 0xe6e9ef,
        0x11111b => 0xdce0e8,
        0x313244 => 0xccd0da,
        0xcdd6f4 => 0x4c4f69,
        0xf2f4fd => 0x232634,
        0x7f849c => 0x8c8fa1,
        0x89b4fa => 0x1e66f5,
        0xcba6f7 => 0x8839ef,
        0xf5c2e7 => 0xea76cb,
        0x585b70 => 0xacb0be,
        0xbac2de => 0x5c5f77,
        0xf5e0dc => 0xdc8a78,
        0xf38ba8 => 0xd20f39,
        0xa6e3a1 => 0x40a02b,
        0x6c7086 => 0x9ca0b0,
        0xfab387 => 0xfe640b,
        0xf9e2af => 0xdf8e1d,
        0x89dceb => 0x04a5e5,
        0x94e2d5 => 0x179299,
        0x9399b2 => 0x7c7f93,
        0x74c7ec => 0x209fb5,
        other => other,
    }
}

pub fn color(hex: u32) -> Hsla {
    rgb(if is_light() { light(hex) } else { hex }).into()
}

pub fn color_alpha(hex_with_alpha: u32) -> Hsla {
    let hex = if is_light() { (light(hex_with_alpha >> 8) << 8) | (hex_with_alpha & 0xff) } else { hex_with_alpha };
    Rgba::from(rgba(hex)).into()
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
