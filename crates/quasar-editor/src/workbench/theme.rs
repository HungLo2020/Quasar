//! The editor's colours and sizes.
use super::*;

/// The editor's built-in themes (`theme.set {"name": ..}`).
pub const THEMES: [&str; 3] = ["dark", "light", "midnight"];

/// A built-in theme by name (see [`THEMES`]); unknown names are dark.
pub fn editor_theme_named(name: &str) -> Theme {
    let mut t = editor_theme();
    match name {
        "light" => {
            t.name = "light".into();
            t.background = Color::rgb(214, 218, 225);
            t.panel = Color::rgb(236, 238, 242);
            t.panel_alt = Color::rgb(224, 228, 234);
            t.text = Color::rgb(28, 32, 40);
            t.dim_text = Color::rgb(82, 90, 104);
            t.button = Color::rgb(210, 215, 224);
            t.button_hover = Color::rgb(194, 202, 216);
            t.button_active = Color::rgb(126, 160, 214);
            t.selection = Color::rgb(160, 190, 232);
            t.track = Color::rgb(250, 251, 253);
            t.accent = Color::rgb(30, 100, 200);
            t.focus = t.accent;
        }
        "midnight" => {
            t.name = "midnight".into();
            t.background = Color::rgb(12, 13, 18);
            t.panel = Color::rgb(20, 22, 30);
            t.panel_alt = Color::rgb(28, 31, 42);
            t.button = Color::rgb(34, 38, 52);
            t.button_hover = Color::rgb(46, 52, 72);
            t.button_active = Color::rgb(90, 70, 150);
            t.selection = Color::rgb(70, 56, 120);
            t.accent = Color::rgb(170, 140, 255);
            t.focus = t.accent;
        }
        _ => {}
    }
    t
}

/// The editor's compact dark theme.
pub fn editor_theme() -> Theme {
    let mut t = Theme::modern();
    t.name = "dark".into();
    t.background = Color::rgb(30, 33, 40);
    t.panel = Color::rgb(37, 41, 50);
    t.panel_alt = Color::rgb(44, 49, 60);
    t.button = Color::rgb(52, 58, 71);
    t.button_hover = Color::rgb(64, 73, 90);
    t.button_active = Color::rgb(74, 98, 140);
    t.font_size = 14.0;
    t.heading_size = 16.0;
    t.small_size = 12.0;
    t.row_height = 24.0;
    t.padding = 6.0;
    t.gap = 4.0;
    t.modal_outline = false;
    t.focus = t.accent;
    t.focus_width = 1.0;
    t.control_inset = 3.0;
    t.scroll_bar = 8.0;
    t
}
