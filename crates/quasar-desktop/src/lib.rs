//! What a desktop program asks of the desktop it runs on: light or dark,
//! the accent colour and fonts the person chose ([`Appearance`]), and the
//! desktop's own file pickers ([`Picker`]).
//!
//! On Linux both come from the desktop portal, a D-Bus service that KDE,
//! GNOME and others provide, so a program gets KDE's picker on KDE and
//! GNOME's on GNOME without linking either. Nothing here needs a window, a
//! renderer or another Quasar crate.
#![forbid(unsafe_code)]
mod appearance;
mod picker;
#[cfg(all(unix, not(target_os = "macos")))]
mod portal;

pub use appearance::{Appearance, AppearanceWatch, ColorScheme, DesktopFont};
pub use picker::{ANSWERS_VARIABLE, FileFilter, Pick, PickKind, PickRequest, Picker, PickerError};
