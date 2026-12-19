//! The game's systems, one per file.
//!
//! The editor writes this list from the folder's files when it adds one
//! (Code > New system), so leave it to the editor: a file here with a
//! `register(app)` function is listed next time. The other files are yours.
use quasar::prelude::*;

pub mod spin;

pub use spin::spin;

/// Registers every system in this folder.
pub fn register(app: &mut App) {
    spin::register(app);
}
