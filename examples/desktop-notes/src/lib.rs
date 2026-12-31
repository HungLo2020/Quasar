//! A small notes program: what a desktop tool looks like on Quasar.
//!
//! [`notes`] keeps the notes, [`app`] is the whole program without a window
//! (tests and agents drive it with [`app::App::act`]), and `window` opens it.
#![forbid(unsafe_code)]
pub mod apart;
pub mod app;
pub mod notes;
#[cfg(feature = "desktop")]
pub mod window;
