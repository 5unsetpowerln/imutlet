//! What the editor needs to know about the markdown of a note to show it as live
//! preview: for each source line, how it is styled, which syntax is hidden and which
//! is replaced by a glyph when the cursor is elsewhere, and the images, links and
//! code blocks it holds.

mod analysis;
mod blocks;
mod display;
mod links;
mod list;
mod meta;
mod properties;

pub use analysis::{
    Alignment, Analysis, CalloutKind, CalloutLine, CodeBlock, Drawing, DrawingKind, ImageRef, ImageSize, Indent, LineInfo, LineKind, LinkRef, ListLine, PropertyRow, Style, TableBlock, TaskRef,
    analyze,
};
pub use display::{DisplayLine, display_line};
pub use links::{LinkSpan, links};
pub use list::{ListContinuation, continue_line};
pub use meta::{Heading, aliases, headings, properties, tag_length, tags};
pub use properties::{Property, PropertyLine, parse_properties, property_line};

/// The glyph shown instead of a bullet list marker, with a thin space after it so
/// that a bullet drawn bigger over it has room before the text.
pub const BULLET: &str = "\u{2022}\u{2009}";
/// The glyphs shown instead of an open and a done task box.
pub const TASK_OPEN: &str = "\u{2610}";
pub const TASK_DONE: &str = "\u{2611}";
