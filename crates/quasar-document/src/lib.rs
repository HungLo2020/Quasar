#![doc = include_str!("../README.md")]
mod document;
mod editor;
mod fold;
mod format;
mod map;
mod search;
mod selection;
mod snippet;
mod typing;
mod width;
mod wrap;

pub use document::{Change, Document, Edit, EditError, EditKind, MAX_BYTES, Pos};
pub use editor::{EditorOptions, FindState, Motion, ReplaceEdit, TextCommand, TextEditor};
pub use fold::{Folds, fold_end, foldable};
pub use format::{
    Decoded, FormatError, LineEnding, TextFormat, decode, encode, encoding_name, normalize,
};
pub use map::{Follow, PositionMap};
pub use ropey::Rope;
pub use search::{Search, SearchError};
pub use selection::{MAX_SELECTIONS, Selection, merge_selections};
pub use snippet::{Expansion, expand_snippet};
pub use typing::{Pairs, matching_bracket, word_at};
pub use width::{column_offset, display_width, grapheme_width};
pub use wrap::{Row, WrapCache, row_of, wrap_line};
