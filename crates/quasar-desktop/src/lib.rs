//! What a desktop program asks of the desktop it runs on: light or dark,
//! the accent colour and fonts the person chose ([`Appearance`]), and the
//! desktop's own file pickers ([`Picker`]). [`SingleInstance`] keeps a
//! program to one running copy that later launches hand their files to.
//!
//! On Linux the first three come from the desktop portal, a D-Bus service that KDE,
//! GNOME and others provide, so a program gets KDE's picker on KDE and
//! GNOME's on GNOME without linking either. Nothing here needs a window, a
//! renderer or another Quasar crate.
#![forbid(unsafe_code)]
mod appearance;
mod instance;
mod picker;
#[cfg(all(unix, not(target_os = "macos")))]
mod portal;

pub use appearance::{Appearance, AppearanceWatch, ColorScheme, DesktopFont};
pub use instance::{Claim, Launch, SingleInstance};
pub use picker::{ANSWERS_VARIABLE, FileFilter, Pick, PickKind, PickRequest, Picker, PickerError};
