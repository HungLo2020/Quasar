//! The code editor: buffers with multi-cursor editing and undo
//! ([`buffer`], [`view`]), syntax colouring ([`syntax`]) and the project's
//! open files ([`CodeWorkspace`]). Every change is a [`view::CodeCommand`],
//! so the window, the console and agents edit code the same way.
pub mod buffer;
pub mod syntax;
pub mod view;

pub use buffer::{Buffer, Pos};
pub use syntax::{Language, Token};
pub use view::{CodeCommand, CodeEditor, Diagnostic, Motion, Severity};
pub mod build;
pub mod generate;
pub mod lsp;
pub mod workspace;

pub use workspace::{CodeWorkspace, install, workspace};
