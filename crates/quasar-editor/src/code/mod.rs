//! The code editor: the project's open files ([`CodeWorkspace`]), each with
//! its text, cursors and view ([`view`]), its language server ([`lsp`]),
//! `cargo check` ([`build`]) and templates ([`generate`]). Every change is a
//! [`CodeCommand`], so the window, the console and agents edit code the same
//! way.
//!
//! The text itself, its colours, how it is laid out and the language server's
//! protocol come from `quasar-document`, `quasar-syntax`, `quasar-text-view`
//! and `quasar-lsp`, which any application can use without the editor.
pub mod build;
pub mod fonts;
pub mod generate;
pub mod lsp;
#[cfg(feature = "gui")]
mod shader;
pub mod view;
pub mod workspace;

pub use quasar_document::{Motion, Pos, ReplaceEdit, TextCommand};
pub use quasar_lsp::Severity;
pub use quasar_syntax::{Language, Token};
pub use view::{CodeCommand, CodeEditor, Diagnostic, ViewCommand};
pub use workspace::{CodeWorkspace, install, workspace};
