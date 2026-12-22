#![doc = include_str!("../README.md")]
mod client;
mod connection;
mod tools;
mod types;

pub use client::{Answer, Client, ClientOptions, Event, LspError, RequestId};
pub use connection::{Connection, frame, read_message};
pub use tools::LanguageTools;
pub use types::{
    CodeAction, CompletionItem, Completions, Diagnostic, FileChange, Location, Position, Severity,
    Signature, Symbol, TextEdit, WorkspaceEdit, path_of, uri,
};
