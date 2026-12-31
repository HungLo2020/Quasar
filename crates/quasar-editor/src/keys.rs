//! Key presses for the code editor and terminal panels, which need every
//! key (not just the UI's navigation keys): a short key name, the text it
//! typed, and the modifiers. `Cmd` on macOS counts as Ctrl.
use serde::{Deserialize, Serialize};

/// One key press or repeat.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPress {
    /// `a`..`z`, `0`..`9`, `enter`, `tab`, `backspace`, `escape`, `space`,
    /// `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`,
    /// `insert`, `delete`, `f1`..`f12`, or the punctuation itself (`/`,
    /// `[`, ...).
    pub key: String,
    /// The text the key typed under the keyboard layout.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}

impl KeyPress {
    pub fn new(key: &str) -> Self {
        Self {
            key: key.into(),
            ..Self::default()
        }
    }

    /// The chord name (`ctrl+shift+k`), as shortcuts write it.
    pub fn chord(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("ctrl+");
        }
        if self.alt {
            s.push_str("alt+");
        }
        if self.shift {
            s.push_str("shift+");
        }
        s.push_str(&self.key);
        s
    }
}

/// The short name of a W3C key code (`KeyA` is `a`, `ArrowUp` is `up`).
pub fn key_name(code: &str) -> Option<String> {
    if let Some(c) = code.strip_prefix("Key") {
        return Some(c.to_lowercase());
    }
    if let Some(d) = code.strip_prefix("Digit") {
        return Some(d.to_owned());
    }
    if let Some(d) = code.strip_prefix("Numpad")
        && d.len() == 1
    {
        return Some(d.to_owned());
    }
    if code.len() <= 3 && code.starts_with('F') && code[1..].parse::<u8>().is_ok_and(|n| n <= 12) {
        return Some(code.to_lowercase());
    }
    Some(
        match code {
            "Enter" | "NumpadEnter" => "enter",
            "Tab" => "tab",
            "Backspace" => "backspace",
            "Escape" => "escape",
            "Space" => "space",
            "ArrowUp" => "up",
            "ArrowDown" => "down",
            "ArrowLeft" => "left",
            "ArrowRight" => "right",
            "Home" => "home",
            "End" => "end",
            "PageUp" => "pageup",
            "PageDown" => "pagedown",
            "Insert" => "insert",
            "Delete" => "delete",
            "Minus" | "NumpadSubtract" => "-",
            "Equal" => "=",
            "BracketLeft" => "[",
            "BracketRight" => "]",
            "Backslash" => "\\",
            "Semicolon" => ";",
            "Quote" => "'",
            "Comma" => ",",
            "Period" => ".",
            "Slash" | "NumpadDivide" => "/",
            "Backquote" => "`",
            _ => return None,
        }
        .to_owned(),
    )
}

/// The frame's key presses and repeats, in order.
#[cfg(feature = "gui")]
pub fn from_frame_input(input: &quasar_input::FrameInput) -> Vec<KeyPress> {
    use quasar_input::{InputEvent, KeyState};
    let mut out = Vec::new();
    for e in input.events() {
        match e {
            InputEvent::Key {
                state: KeyState::Pressed | KeyState::Repeat,
                text,
                modifiers,
                ..
            } => {
                let name = e.shortcut_key().and_then(|k| key_name(k.name()));
                let Some(name) = name.or_else(|| {
                    // A key Quasar does not name that typed text.
                    text.as_ref()
                        .filter(|t| !t.is_empty())
                        .map(|_| "text".to_owned())
                }) else {
                    continue;
                };
                out.push(KeyPress {
                    key: name,
                    text: text.clone().filter(|t| t.chars().any(|c| !c.is_control())),
                    ctrl: modifiers.control || modifiers.super_key,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                });
            }
            // IME commits arrive as text without a key.
            InputEvent::Text(t) if !t.is_empty() => out.push(KeyPress {
                key: "text".into(),
                text: Some(t.clone()),
                ..KeyPress::default()
            }),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(key_name("KeyA").as_deref(), Some("a"));
        assert_eq!(key_name("Digit7").as_deref(), Some("7"));
        assert_eq!(key_name("ArrowLeft").as_deref(), Some("left"));
        assert_eq!(key_name("F12").as_deref(), Some("f12"));
        assert_eq!(key_name("F13"), None);
        assert_eq!(key_name("Slash").as_deref(), Some("/"));
        let mut k = KeyPress::new("k");
        k.ctrl = true;
        k.shift = true;
        assert_eq!(k.chord(), "ctrl+shift+k");
    }
}
