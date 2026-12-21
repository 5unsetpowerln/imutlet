//! The text of a note and the state of editing it, independent of any UI:
//! the buffer with its line tables, the selection, and undo history.

mod boundaries;
mod buffer;
mod document;

pub use boundaries::{CharClass, char_class, next_grapheme, next_word_end, prev_grapheme, prev_word_start};
pub use buffer::Buffer;
pub use document::{Document, EditKind, Selection};
