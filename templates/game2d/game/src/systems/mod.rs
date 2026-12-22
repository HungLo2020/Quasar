//! The game's systems, one per file.
//!
//! The editor writes this list from the folder's files when it adds one
//! (Code > New system), so leave it to the editor: a file here with a
//! `register(app)` function is listed next time. The other files are yours.
use quasar::prelude::*;

pub mod collect;
pub mod go_through;
pub mod menu;
pub mod walk;

pub use collect::collect;
pub use go_through::go_through;
pub use menu::menu;
pub use walk::walk;

/// Registers every system in this folder.
pub fn register(app: &mut App) {
    collect::register(app);
    go_through::register(app);
    menu::register(app);
    walk::register(app);
}
