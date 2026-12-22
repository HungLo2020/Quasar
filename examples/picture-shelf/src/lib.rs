//! A shelf of a thousand covers: pictures loaded in the background, and long
//! work with a progress bar and a cancel button.
//!
//! [`covers`] is the long work, [`app`] the whole program without a window
//! (tests and agents drive it with [`app::App::act`]), and `window` opens it.
#![forbid(unsafe_code)]
pub mod app;
pub mod covers;
#[cfg(feature = "desktop")]
pub mod window;
