#![doc = include_str!("../README.md")]
mod input;
mod keys;
mod osc7;
mod terminal;
mod view;

pub use input::INPUT_LIMIT;
pub use keys::{Key, Pointer, PointerKind};
pub use terminal::{Terminal, TerminalOptions};
pub use view::{CursorShape, Palette, TermCell, TermView};
