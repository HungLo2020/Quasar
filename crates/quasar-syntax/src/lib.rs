#![doc = include_str!("../README.md")]
#[cfg(feature = "grammars")]
mod grammars;
mod highlighter;
mod highlights;
mod language;
mod lexers;
mod lines;

pub use highlighter::{Highlighter, LONG_LINE};
pub use highlights::{HighlightWorker, Highlights};
pub use language::{Language, UnknownLanguage};

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The licences of the grammars that feature `grammars` puts into a
/// program, as Markdown, for its page of notices.
#[cfg(feature = "grammars")]
pub fn grammar_notices() -> String {
    two_face::acknowledgement::listing().to_md()
}

/// What a piece of text is. An application gives each its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Token {
    Plain,
    Keyword,
    /// Type names (capitalised in Rust, built-in types).
    Type,
    Function,
    Macro,
    String,
    Escape,
    Number,
    Comment,
    DocComment,
    Attribute,
    Lifetime,
    Operator,
    Punctuation,
    /// `true`, `false`, `None`, `Self`, constants in capitals.
    Constant,
    /// Keys in TOML, JSON and YAML, CSS properties.
    Property,
    /// TOML tables, Markdown headings.
    Heading,
    /// Emphasis in Markdown.
    Emphasis,
    /// Tags in HTML and XML.
    Tag,
    /// Added lines in a diff.
    Inserted,
    /// Removed lines in a diff.
    Deleted,
}

impl Token {
    /// Every token, for a table of colours.
    pub const ALL: [Self; 21] = [
        Self::Plain,
        Self::Keyword,
        Self::Type,
        Self::Function,
        Self::Macro,
        Self::String,
        Self::Escape,
        Self::Number,
        Self::Comment,
        Self::DocComment,
        Self::Attribute,
        Self::Lifetime,
        Self::Operator,
        Self::Punctuation,
        Self::Constant,
        Self::Property,
        Self::Heading,
        Self::Emphasis,
        Self::Tag,
        Self::Inserted,
        Self::Deleted,
    ];

    /// Inside a comment or a string, where brackets and quotes are text.
    pub fn is_quoted(self) -> bool {
        matches!(
            self,
            Self::Comment | Self::DocComment | Self::String | Self::Escape
        )
    }
}

/// A coloured run of bytes within one line. What no span covers is plain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub token: Token,
}

/// The spans of one line, in order.
pub type LineSpans = Arc<Vec<Span>>;
