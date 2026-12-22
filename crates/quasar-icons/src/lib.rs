//! Icons by name, drawn from SVG at the exact pixel size asked for.
//!
//! [`IconSet::builtin`] has Quasar's own icons ([`BUILTIN`]) for toolbars,
//! menus and lists; [`IconSet::add_svg`] adds a program's own. An icon drawn
//! in `currentColor` comes out white, so a renderer can tint it to the text
//! colour. Images are straight-alpha RGBA and nothing here needs a GPU.
#![forbid(unsafe_code)]
mod set;

pub use set::{Icon, IconError, IconSet, MAX_ICON_PIXELS};

macro_rules! builtin {
    ($($name:literal),* $(,)?) => {
        /// The names of Quasar's own icons, in order. The files are in the
        /// crate's `icons` folder.
        pub const BUILTIN: &[&str] = &[$($name),*];
        const FILES: &[&str] = &[$(include_str!(concat!("../icons/", $name, ".svg"))),*];
    };
}

builtin![
    "add",
    "arrow-down",
    "arrow-left",
    "arrow-right",
    "arrow-up",
    "camera",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "circle",
    "clock",
    "close",
    "code",
    "copy",
    "cube",
    "cut",
    "delete",
    "download",
    "edit",
    "error",
    "file",
    "file-new",
    "filter",
    "folder",
    "folder-new",
    "gamepad",
    "grid",
    "help",
    "hide",
    "home",
    "image",
    "info",
    "light",
    "link",
    "link-out",
    "list",
    "lock",
    "menu",
    "moon",
    "more",
    "mountain",
    "open",
    "package",
    "panel",
    "particles",
    "paste",
    "pause",
    "play",
    "redo",
    "refresh",
    "remove",
    "save",
    "search",
    "settings",
    "show",
    "sort",
    "sound",
    "star",
    "stop",
    "sun",
    "terminal",
    "text",
    "undo",
    "unlink",
    "unlock",
    "upload",
    "user",
    "warning",
];
