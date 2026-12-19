//! The game's components, one per file.
//!
//! The editor writes this list from the folder's files when it adds one
//! (Code > New component), so leave it to the editor: a file here with a
//! `register(app)` function is listed next time. The other files are yours.
use quasar::prelude::*;

pub mod pickup;
pub mod spin;

pub use pickup::Pickup;
pub use spin::Spin;

/// Registers every component in this folder.
pub fn register(app: &mut App) {
    pickup::register(app);
    spin::register(app);
}
