//! Keyboard shortcuts of programs, such as `Ctrl+Shift+S`.
use crate::{InputEvent, Key, KeyLayout, KeyState};
use serde::{Deserialize, Serialize};
use std::fmt;

/// A key with exactly the modifiers held that it names, for the commands of a
/// menu. In text and in files it is `Ctrl+Shift+S`, `Alt+Enter` or `F5`.
///
/// Ctrl also stands for Cmd, so one shortcut fits every system, and a letter
/// is the one the key types ([`InputEvent::shortcut_key`]).
///
/// This is for commands that happen at a key press. Controls of a game that
/// are held, or come from a controller, are [`Bindings`](crate::Bindings).
///
/// ```
/// use quasar_input::{Key, KeyLayout, Shortcut};
///
/// let save_as: Shortcut = "shift+ctrl+s".parse().unwrap();
/// assert_eq!(save_as, Shortcut::ctrl(Key::KeyS).with_shift());
/// assert_eq!(save_as.to_string(), "Ctrl+Shift+S");
/// assert_eq!(save_as.label_for(&KeyLayout::new(), true), "⇧⌘S");
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Shortcut {
    pub key: Key,
    /// Ctrl, or Cmd.
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Short names, before the names that [`Key::name`] gives.
const NAMES: &[(Key, &str)] = &[
    (Key::ArrowUp, "Up"),
    (Key::ArrowDown, "Down"),
    (Key::ArrowLeft, "Left"),
    (Key::ArrowRight, "Right"),
    (Key::Minus, "-"),
    (Key::Equal, "="),
    (Key::Comma, ","),
    (Key::Period, "."),
    (Key::Slash, "/"),
    (Key::Backslash, "\\"),
    (Key::Semicolon, ";"),
    (Key::Quote, "'"),
    (Key::Backquote, "`"),
    (Key::BracketLeft, "["),
    (Key::BracketRight, "]"),
];

fn key_name(key: Key) -> String {
    if let Some((_, name)) = NAMES.iter().find(|(named, _)| *named == key) {
        return (*name).to_owned();
    }
    let name = key.name();
    let digit = |rest: &str| rest.len() == 1 && rest.starts_with(|c: char| c.is_ascii_digit());
    if let Some(rest) = name.strip_prefix("Key").or(name.strip_prefix("Digit")) {
        return rest.to_owned();
    }
    match name.strip_prefix("Numpad") {
        Some(rest) if digit(rest) => format!("Num{rest}"),
        _ => name.to_owned(),
    }
}

/// The keys by the names shortcuts use, in lower case.
fn keys_by_name() -> &'static std::collections::HashMap<String, Key> {
    static KEYS: std::sync::OnceLock<std::collections::HashMap<String, Key>> =
        std::sync::OnceLock::new();
    macro_rules! every_key {
        ($($key:ident)*) => { [$(Key::$key),*] };
    }
    KEYS.get_or_init(|| {
        let keys = crate::with_every_key!(every_key);
        let names = keys.into_iter().map(|key| (key_name(key), key));
        names
            .map(|(name, key)| (name.to_ascii_lowercase(), key))
            .collect()
    })
}

impl Shortcut {
    /// `key` with nothing held.
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    /// `key` with Ctrl, or Cmd.
    pub const fn ctrl(key: Key) -> Self {
        Self {
            ctrl: true,
            ..Self::new(key)
        }
    }

    pub const fn with_shift(mut self) -> Self {
        self.shift = true;
        self
    }

    pub const fn with_alt(mut self) -> Self {
        self.alt = true;
        self
    }

    /// What was pressed, or is repeating, in `event`. `None` for other events
    /// and for the modifier keys themselves.
    pub fn of_event(event: &InputEvent) -> Option<Self> {
        let InputEvent::Key {
            state: KeyState::Pressed | KeyState::Repeat,
            modifiers,
            ..
        } = event
        else {
            return None;
        };
        let key = event.shortcut_key()?;
        crate::Modifiers::of_key(key).is_empty().then_some(Self {
            key,
            ctrl: modifiers.control || modifiers.super_key,
            alt: modifiers.alt,
            shift: modifiers.shift,
        })
    }

    /// How a menu shows it here: `⇧⌘S` on a Mac and `Ctrl+Shift+S` elsewhere,
    /// with signs as the keyboard `layout` has them.
    pub fn label(&self, layout: &KeyLayout) -> String {
        self.label_for(layout, cfg!(target_os = "macos"))
    }

    /// [`Self::label`] for a Mac, or for another system.
    pub fn label_for(&self, layout: &KeyLayout, mac: bool) -> String {
        let key = match self.key {
            // A letter is found by what it types, so it is itself.
            key if key.name().starts_with("Key") => key.display_name(),
            key => key.display_name_for_layout(layout),
        };
        let mut label = String::new();
        let held = match mac {
            true => [(self.alt, "⌥"), (self.shift, "⇧"), (self.ctrl, "⌘")],
            false => [
                (self.ctrl, "Ctrl+"),
                (self.alt, "Alt+"),
                (self.shift, "Shift+"),
            ],
        };
        for (_, name) in held.iter().filter(|(held, _)| *held) {
            label.push_str(name);
        }
        label + &key
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(&key_name(self.key))
    }
}

impl std::str::FromStr for Shortcut {
    type Err = ShortcutError;

    fn from_str(text: &str) -> Result<Self, ShortcutError> {
        let error = |problem: String| Err(ShortcutError(format!("{problem} in '{text}'")));
        let mut parts = text.split('+').map(str::trim);
        let name = parts.next_back().unwrap_or_default();
        if name.is_empty() {
            return Err(ShortcutError(format!("'{text}' has no key")));
        }
        let Some(key) = keys_by_name().get(&name.to_ascii_lowercase()) else {
            return error(format!(
                "no key '{name}' (a key is a letter, a digit, Num0 to Num9, F1 to F35, a sign \
                 such as /, or a name such as Delete, Escape, PageUp, Space or Up)"
            ));
        };
        let mut shortcut = Self::new(*key);
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => shortcut.ctrl = true,
                "alt" | "option" => shortcut.alt = true,
                "shift" => shortcut.shift = true,
                _ => return error(format!("unknown modifier '{part}'")),
            }
        }
        Ok(shortcut)
    }
}

impl TryFrom<String> for Shortcut {
    type Error = ShortcutError;
    fn try_from(text: String) -> Result<Self, ShortcutError> {
        text.parse()
    }
}

impl TryFrom<&str> for Shortcut {
    type Error = ShortcutError;
    fn try_from(text: &str) -> Result<Self, ShortcutError> {
        text.parse()
    }
}

impl From<Shortcut> for String {
    fn from(shortcut: Shortcut) -> Self {
        shortcut.to_string()
    }
}

/// Text that is no [`Shortcut`], and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortcutError(String);

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ShortcutError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InputState;

    #[test]
    fn every_key_is_read_as_it_is_written() {
        assert_eq!(keys_by_name().len(), 194, "no two keys share a name");
        for key in keys_by_name().values() {
            for shortcut in [
                Shortcut::new(*key),
                Shortcut::ctrl(*key).with_alt().with_shift(),
            ] {
                assert_eq!(shortcut.to_string().parse(), Ok(shortcut));
            }
        }
        let file = serde_json::to_string(&Shortcut::ctrl(Key::Slash)).unwrap();
        assert_eq!(file, "\"Ctrl+/\"");
        assert!(serde_json::from_str::<Shortcut>("\"Ctrl+Nothing\"").is_err());
    }

    #[test]
    fn mistakes_are_named() {
        let problem = |text: &str| text.parse::<Shortcut>().unwrap_err().to_string();
        assert!(problem("Ctrl+").contains("has no key"));
        assert!(problem("").contains("has no key"));
        assert!(problem("Ctrl+Foo").contains("no key 'Foo'"));
        assert!(problem("Hyper+S").contains("unknown modifier 'Hyper'"));
    }

    #[test]
    fn presses_follow_the_layout_and_cmd_is_ctrl() {
        let pressed = |held: &[Key], key, text| {
            let mut input = InputState::default();
            for held in held {
                input.key_event(Some(*held), KeyState::Pressed, None);
            }
            input.key_event(Some(key), KeyState::Pressed, text);
            input.events().last().and_then(Shortcut::of_event)
        };
        let ctrl_z = Some(Shortcut::ctrl(Key::KeyZ));
        assert_eq!(pressed(&[Key::ControlLeft], Key::KeyZ, Some("z")), ctrl_z);
        assert_eq!(pressed(&[Key::SuperRight], Key::KeyZ, Some("z")), ctrl_z);
        assert_eq!(pressed(&[Key::ControlLeft], Key::KeyY, Some("z")), ctrl_z);
        assert_eq!(pressed(&[], Key::ControlLeft, None), None);
        let label = |shortcut: Shortcut, mac| {
            let mut german = KeyLayout::new();
            german.observe(Key::KeyY, "z");
            german.observe(Key::Slash, "-");
            shortcut.label_for(&german, mac)
        };
        assert_eq!(label(Shortcut::ctrl(Key::KeyY), false), "Ctrl+Y");
        assert_eq!(
            label(Shortcut::ctrl(Key::Slash).with_alt(), false),
            "Ctrl+Alt+-"
        );
        assert_eq!(label(Shortcut::ctrl(Key::KeyN).with_shift(), true), "⇧⌘N");
        assert_eq!(label(Shortcut::new(Key::F5), true), "F5");
    }
}
