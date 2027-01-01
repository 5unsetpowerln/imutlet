//! Colours and fonts. Every colour of the app is a slot, such as `TEXT` or `LINK`,
//! that `color` looks up in the current theme, so choosing a theme changes the whole
//! app at once.
//!
//! A theme is a JSON file: its name, whether it is dark or light, and colours by slot
//! name, as `#rrggbb` or `#rrggbbaa`. A slot the file leaves out takes the colour of
//! the built-in theme of the same appearance, Tomorrow Night or Tomorrow. Themes are
//! built in (the files in `themes/`), and read from the `themes` folder of the app's
//! settings folder, where a file may also replace a built-in theme of its name.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use gpui::{Font, FontFallbacks, Hsla, Rgba, font, rgba};
use imutlet_highlight::Token;
use serde::Deserialize;

macro_rules! slots {
    ($($(#[$doc:meta])* $variant:ident $constant:ident $key:literal,)*) => {
        /// A colour of the app, which each theme gives a value.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Slot {
            $($variant),*
        }

        $($(#[$doc])* pub const $constant: Slot = Slot::$variant;)*

        impl Slot {
            pub const ALL: &[Slot] = &[$(Slot::$variant),*];

            /// The slot's name in theme files.
            pub fn key(self) -> &'static str {
                match self {
                    $(Slot::$variant => $key),*
                }
            }
        }
    };
}

slots! {
    Background BACKGROUND "background",
    Surface SURFACE "surface",
    Panel PANEL "panel",
    Border BORDER "border",
    Text TEXT "text",
    Heading HEADING "heading",
    Muted MUTED "muted",
    Link LINK "link",
    Tag TAG "tag",
    Accent ACCENT "accent",
    InlineCode INLINE_CODE "inline_code",
    InlineCodeBackground INLINE_CODE_BACKGROUND "inline_code_background",
    CodeBackground CODE_BACKGROUND "code_background",
    /// Highlighted text, behind it.
    HighlightBackground HIGHLIGHT_BACKGROUND "highlight_background",
    QuoteBar QUOTE_BAR "quote_bar",
    QuoteText QUOTE_TEXT "quote_text",
    Selection SELECTION "selection",
    /// Matches of the find bar, behind the text.
    FindMatch FIND_MATCH "find_match",
    Cursor CURSOR "cursor",
    Error ERROR "error",
    /// Over the window, behind a dialog.
    Overlay OVERLAY "overlay",
    CalloutNote CALLOUT_NOTE "callout_note",
    CalloutTip CALLOUT_TIP "callout_tip",
    CalloutSuccess CALLOUT_SUCCESS "callout_success",
    CalloutWarning CALLOUT_WARNING "callout_warning",
    CalloutDanger CALLOUT_DANGER "callout_danger",
    CalloutExample CALLOUT_EXAMPLE "callout_example",
    CalloutQuote CALLOUT_QUOTE "callout_quote",
    SyntaxKeyword SYNTAX_KEYWORD "syntax_keyword",
    SyntaxString SYNTAX_STRING "syntax_string",
    SyntaxEscape SYNTAX_ESCAPE "syntax_escape",
    SyntaxComment SYNTAX_COMMENT "syntax_comment",
    SyntaxNumber SYNTAX_NUMBER "syntax_number",
    SyntaxFunction SYNTAX_FUNCTION "syntax_function",
    SyntaxType SYNTAX_TYPE "syntax_type",
    SyntaxProperty SYNTAX_PROPERTY "syntax_property",
    SyntaxTag SYNTAX_TAG "syntax_tag",
    SyntaxOperator SYNTAX_OPERATOR "syntax_operator",
    SyntaxPunctuation SYNTAX_PUNCTUATION "syntax_punctuation",
    SyntaxVariable SYNTAX_VARIABLE "syntax_variable",
    SyntaxLabel SYNTAX_LABEL "syntax_label",
}

/// The theme shown when none is chosen, or the chosen one cannot be found.
pub const DEFAULT_THEME: &str = "Tomorrow Night";

const BUILT_IN: [&str; 4] = [
    include_str!("../themes/tomorrow-night.json"),
    include_str!("../themes/tomorrow.json"),
    include_str!("../themes/catppuccin-mocha.json"),
    include_str!("../themes/catppuccin-latte.json"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    /// Each slot's colour as 0xRRGGBBAA, in the order of `Slot::ALL`.
    colors: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    name: String,
    appearance: Appearance,
    #[serde(default)]
    colors: HashMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    Dark,
    Light,
}

/// `#rrggbb` or `#rrggbbaa` as 0xRRGGBBAA.
fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(value << 8 | 0xff),
        8 => Some(value),
        _ => None,
    }
}

impl Theme {
    /// Reads a theme file. Slots it leaves out take the colours `base` gives for its
    /// appearance; with no base, it must give them all.
    pub fn parse(json: &str, base: impl Fn(bool) -> Option<Arc<Theme>>) -> Result<Theme, String> {
        let file: ThemeFile = serde_json::from_str(json).map_err(|error| error.to_string())?;
        let dark = file.appearance == Appearance::Dark;
        if let Some(key) = file.colors.keys().find(|key| !Slot::ALL.iter().any(|slot| slot.key() == key.as_str())) {
            return Err(format!("there is no colour named {key}"));
        }
        let base = base(dark);
        let colors = Slot::ALL
            .iter()
            .enumerate()
            .map(|(index, slot)| match file.colors.get(slot.key()) {
                Some(text) => parse_color(text).ok_or_else(|| format!("{}: {text} is not #rrggbb or #rrggbbaa", slot.key())),
                None => base.as_ref().map(|base| base.colors[index]).ok_or_else(|| format!("{} is not given", slot.key())),
            })
            .collect::<Result<Vec<u32>, String>>()?;
        Ok(Theme { name: file.name, dark, colors })
    }

    pub fn color(&self, slot: Slot) -> u32 {
        self.colors[slot as usize]
    }
}

/// The built-in themes, Tomorrow Night first.
fn built_in() -> &'static [Arc<Theme>] {
    static THEMES: LazyLock<Vec<Arc<Theme>>> = LazyLock::new(|| {
        BUILT_IN.iter().map(|json| Arc::new(Theme::parse(json, |_| None).expect("a built-in theme gives every colour"))).collect()
    });
    &THEMES
}

/// The built-in theme a theme file of an appearance falls back on.
fn base(dark: bool) -> Option<Arc<Theme>> {
    built_in().iter().find(|theme| theme.dark == dark).cloned()
}

/// Where the user's theme files go.
pub fn themes_dir() -> Option<PathBuf> {
    crate::settings::config_dir().map(|dir| dir.join("themes"))
}

/// The themes that can be chosen, by name: the built-in ones, then those of the
/// themes folder, a file replacing a built-in theme of its name. Files that cannot be
/// read come back as errors naming them.
pub fn themes() -> (Vec<Arc<Theme>>, Vec<String>) {
    let mut themes = built_in().to_vec();
    let mut errors = Vec::new();
    let mut files: Vec<PathBuf> = themes_dir()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .map(|entries| entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == "json")).collect())
        .unwrap_or_default();
    files.sort();
    for path in files {
        let read = std::fs::read_to_string(&path).map_err(|error| error.to_string()).and_then(|json| Theme::parse(&json, base));
        match read {
            Ok(theme) => {
                themes.retain(|known| known.name != theme.name);
                themes.push(Arc::new(theme));
            }
            Err(error) => errors.push(format!("{}: {error}", path.display())),
        }
    }
    (themes, errors)
}

static CURRENT: RwLock<Option<Arc<Theme>>> = RwLock::new(None);
/// Counts the changes of theme, for what is drawn in the theme's colours.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// The size of a note's text relative to the default, as f32 bits.
static TEXT_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// How thick a scroll bar in a note is, in pixels, as f32 bits (8 to start with).
static SCROLL_BAR_SIZE: AtomicU32 = AtomicU32::new(0x4100_0000);

/// Shows the theme of a name, or the default one when there is none of that name.
pub fn select(name: &str) -> Result<(), String> {
    let (themes, _) = themes();
    let found = themes.iter().find(|theme| theme.name == name).cloned();
    let theme = found.clone().or_else(|| themes.iter().find(|theme| theme.name == DEFAULT_THEME).cloned()).unwrap_or_else(|| built_in()[0].clone());
    *CURRENT.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(theme);
    GENERATION.fetch_add(1, Ordering::Relaxed);
    found.map(|_| ()).ok_or_else(|| format!("there is no theme named {name}"))
}

pub fn current() -> Arc<Theme> {
    CURRENT.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone().unwrap_or_else(|| built_in()[0].clone())
}

/// Changes whenever the theme does.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

pub fn is_light() -> bool {
    !current().dark
}

/// The size of a note's text; the default is 1.
pub fn text_scale() -> f32 {
    f32::from_bits(TEXT_SCALE.load(Ordering::Relaxed))
}

pub fn set_text_scale(scale: f32) {
    TEXT_SCALE.store(scale.clamp(0.5, 2.5).to_bits(), Ordering::Relaxed);
}

/// How thick a scroll bar in a note is, in pixels.
pub fn scroll_bar_size() -> f32 {
    f32::from_bits(SCROLL_BAR_SIZE.load(Ordering::Relaxed))
}

pub fn set_scroll_bar_size(size: f32) {
    SCROLL_BAR_SIZE.store(size.to_bits(), Ordering::Relaxed);
}

fn value(slot: Slot) -> u32 {
    match CURRENT.read().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref() {
        Some(theme) => theme.color(slot),
        None => built_in()[0].color(slot),
    }
}

pub fn color(slot: Slot) -> Hsla {
    Rgba::from(rgba(value(slot))).into()
}

/// A slot's colour with the opacity `alpha` out of 255 instead of its own.
pub fn faded(slot: Slot, alpha: u8) -> Hsla {
    Rgba::from(rgba(value(slot) & !0xff | alpha as u32)).into()
}

/// A slot's colour as `#rrggbb`, for what is drawn outside gpui.
pub fn hex(slot: Slot) -> String {
    format!("#{:06x}", value(slot) >> 8)
}

pub fn token_color(token: Token) -> Slot {
    match token {
        Token::Keyword => SYNTAX_KEYWORD,
        Token::String => SYNTAX_STRING,
        Token::Escape => SYNTAX_ESCAPE,
        Token::Comment => SYNTAX_COMMENT,
        Token::Number | Token::Constant => SYNTAX_NUMBER,
        Token::Function => SYNTAX_FUNCTION,
        Token::Type | Token::Attribute | Token::Module => SYNTAX_TYPE,
        Token::Property => SYNTAX_PROPERTY,
        Token::Tag => SYNTAX_TAG,
        Token::Operator => SYNTAX_OPERATOR,
        Token::Punctuation => SYNTAX_PUNCTUATION,
        Token::Variable => SYNTAX_VARIABLE,
        Token::Label => SYNTAX_LABEL,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_file_falls_back_on_the_built_in_theme_of_its_appearance() {
        assert_eq!(built_in()[0].name, DEFAULT_THEME);
        assert!(built_in().iter().any(|theme| !theme.dark));
        let json = r##"{"name": "Mine", "appearance": "dark", "colors": {"text": "#112233", "selection": "#44556680"}}"##;
        let theme = Theme::parse(json, base).unwrap();
        assert_eq!((theme.name.as_str(), theme.dark), ("Mine", true));
        assert_eq!(theme.color(TEXT), 0x112233ff);
        assert_eq!(theme.color(SELECTION), 0x44556680);
        assert_eq!(theme.color(LINK), built_in()[0].color(LINK));
        let light = Theme::parse(r##"{"name": "Pale", "appearance": "light"}"##, base).unwrap();
        assert_eq!(light.color(BACKGROUND), base(false).unwrap().color(BACKGROUND));
    }

    #[test]
    fn a_theme_file_with_a_mistake_is_refused() {
        assert!(Theme::parse(r##"{"name": "X", "appearance": "dark", "colors": {"txet": "#112233"}}"##, base).unwrap_err().contains("txet"));
        assert!(Theme::parse(r##"{"name": "X", "appearance": "dark", "colors": {"text": "red"}}"##, base).unwrap_err().contains("text"));
        assert!(Theme::parse(r##"{"name": "X", "appearance": "dim"}"##, base).is_err());
        assert!(Theme::parse(r##"{"name": "X", "appearance": "dark"}"##, |_| None).unwrap_err().contains("not given"));
    }
}
