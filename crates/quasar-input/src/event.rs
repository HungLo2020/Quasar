//! Ordered input events, modifier state and keyboard-layout key names.
//!
//! [`InputState`](crate::InputState) keeps a per-frame snapshot (held keys,
//! edges, deltas), which loses order and multiplicity: a key pressed twice
//! between two ticks shows up as one press, and "click then type" cannot be
//! told from "type then click". Alongside that snapshot it records an
//! [`InputEvent`] for every transition in arrival order. The events are
//! cleared with the other edges by
//! [`InputState::consume_edges`](crate::InputState::consume_edges) and copied
//! into each [`FrameInput`](crate::FrameInput).
//!
//! OS key repeat appears as [`KeyState::Repeat`] events. Repeats never create
//! a press edge, so gameplay bindings and actions ignore them; text editing
//! can follow them (Backspace, Delete, arrows, Home/End) through
//! [`InputState::repeated`](crate::InputState::repeated).
use crate::{Key, MouseButton};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;

/// Keyboard modifier state.
///
/// The native adapter reports the platform's modifier state (winit
/// `ModifiersChanged`); [`InputState::modifiers`](crate::InputState::modifiers)
/// also includes held modifier keys, so scripted input that only presses
/// `ShiftLeft` still reads as Shift.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    /// The Windows/Command/Super key.
    pub super_key: bool,
}

impl Modifiers {
    /// Whether a key pressed now is a command (Ctrl+S, Cmd+C), not typing.
    /// Ctrl+Alt is AltGr on Windows, which types.
    pub fn is_command(self) -> bool {
        (self.control || self.super_key) && !self.alt
    }

    pub const NONE: Self = Self {
        shift: false,
        control: false,
        alt: false,
        super_key: false,
    };
    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };
    pub const CONTROL: Self = Self {
        control: true,
        ..Self::NONE
    };
    pub const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };
    pub const SUPER: Self = Self {
        super_key: true,
        ..Self::NONE
    };

    /// No modifier is active.
    pub const fn is_empty(self) -> bool {
        !(self.shift || self.control || self.alt || self.super_key)
    }

    /// Both sets combined.
    pub const fn union(self, other: Self) -> Self {
        Self {
            shift: self.shift || other.shift,
            control: self.control || other.control,
            alt: self.alt || other.alt,
            super_key: self.super_key || other.super_key,
        }
    }

    /// Every modifier in `other` is active (an empty `other` always matches).
    pub const fn contains(self, other: Self) -> bool {
        (!other.shift || self.shift)
            && (!other.control || self.control)
            && (!other.alt || self.alt)
            && (!other.super_key || self.super_key)
    }

    /// The modifier a physical key belongs to, if any.
    pub fn of_key(key: Key) -> Self {
        match key {
            Key::ShiftLeft | Key::ShiftRight => Self::SHIFT,
            Key::ControlLeft | Key::ControlRight => Self::CONTROL,
            Key::AltLeft | Key::AltRight => Self::ALT,
            Key::SuperLeft | Key::SuperRight | Key::Meta => Self::SUPER,
            _ => Self::NONE,
        }
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

/// Transition carried by an [`InputEvent::Key`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum KeyState {
    Pressed,
    Released,
    /// OS auto-repeat while the key is held. Never a press edge.
    Repeat,
}

/// One input transition, in the order the platform delivered it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    /// A keyboard key. `key` is the physical key (`None` when the backend
    /// reported a key Quasar does not name); `text` is the text the key
    /// produced under the active layout, if any.
    Key {
        key: Option<Key>,
        state: KeyState,
        text: Option<String>,
        modifiers: Modifiers,
    },
    /// A mouse button changed. `position` is the cursor in physical window
    /// pixels when known.
    MouseButton {
        button: MouseButton,
        pressed: bool,
        position: Option<(f64, f64)>,
        modifiers: Modifiers,
    },
    /// The cursor moved to a physical window position.
    CursorMoved { x: f64, y: f64 },
    /// The cursor left the window.
    CursorLeft,
    /// Wheel or touchpad scrolling, in lines and/or pixels.
    Scroll {
        lines: (f64, f64),
        pixels: (f64, f64),
        modifiers: Modifiers,
    },
    /// Committed text from an input method (IME). Text typed with ordinary
    /// keys arrives in [`InputEvent::Key::text`] instead.
    Text(String),
    /// Uncommitted IME composition text and its cursor (character index).
    Preedit { text: String, cursor: usize },
    /// The window gained (`true`) or lost (`false`) keyboard focus.
    Focus(bool),
    /// The platform reported a new modifier state.
    Modifiers(Modifiers),
}

impl InputEvent {
    /// Whether this event belongs to the keyboard (keys, text, modifiers).
    pub fn is_keyboard(&self) -> bool {
        matches!(
            self,
            Self::Key { .. } | Self::Text(_) | Self::Preedit { .. } | Self::Modifiers(_)
        )
    }

    /// The key a shortcut means by this press: the one named after the letter
    /// it types. On a German keyboard the key labelled Z is
    /// [`Key::KeyY`], and Ctrl with it is still Ctrl+Z. Keys that type no
    /// Latin letter keep their physical name, so Ctrl+C also works on a
    /// Russian keyboard. `None` for other events.
    pub fn shortcut_key(&self) -> Option<Key> {
        let Self::Key { key, text, .. } = self else {
            return None;
        };
        let mut typed = text.iter().flat_map(|text| text.chars());
        let letter = match (typed.next(), typed.next()) {
            (Some(letter), None) if letter.is_ascii_alphabetic() => {
                Key::from_name(&format!("Key{}", letter.to_ascii_uppercase()))
            }
            _ => None,
        };
        letter.or(*key)
    }

    /// Whether this event belongs to the pointer (buttons, motion, wheel).
    pub fn is_pointer(&self) -> bool {
        matches!(
            self,
            Self::MouseButton { .. } | Self::CursorMoved { .. } | Self::CursorLeft
        )
    }
}

/// Upper bound on recorded events between two `consume_edges` calls. Older
/// events are dropped first, so a state that is never consumed cannot grow
/// without limit.
pub const MAX_PENDING_EVENTS: usize = 4096;

pub(crate) fn push_bounded(events: &mut Vec<InputEvent>, event: InputEvent) {
    if events.len() >= MAX_PENDING_EVENTS {
        events.drain(..MAX_PENDING_EVENTS / 2);
    }
    events.push(event);
}

/// Display names for physical keys under the active keyboard layout.
///
/// Physical [`Key`]s are layout independent (`KeyZ` is the key right of the
/// left Shift on a US board). On a German layout that key types "y", so a
/// binding prompt should say "Y". A `KeyLayout` maps physical keys to the
/// text they produce; [`Key::display_name_for_layout`] falls back to
/// [`Key::display_name`] for keys it does not know.
///
/// `quasar-window` fills one from the native keymap where the platform
/// exposes it, and from the keys the player actually presses everywhere else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyLayout {
    names: HashMap<Key, String>,
}

impl KeyLayout {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the unmodified text a physical key produces. Control
    /// characters, whitespace and empty strings are ignored; letters are
    /// stored upper-case for display.
    pub fn observe(&mut self, key: Key, text: &str) -> bool {
        let Some(name) = display_text(text) else {
            return false;
        };
        let changed = self.names.get(&key) != Some(&name);
        if changed {
            self.names.insert(key, name);
        }
        changed
    }

    /// Sets a display name verbatim.
    pub fn set(&mut self, key: Key, name: impl Into<String>) {
        self.names.insert(key, name.into());
    }

    /// The layout's name for `key`, if known.
    pub fn get(&self, key: Key) -> Option<&str> {
        self.names.get(&key).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Adds every name from `other`, replacing existing names.
    pub fn merge(&mut self, other: &KeyLayout) {
        for (key, name) in &other.names {
            self.names.insert(*key, name.clone());
        }
    }
}

fn display_text(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let first = chars.next()?;
    if chars.next().is_some() || first.is_control() || first.is_whitespace() {
        return None;
    }
    Some(first.to_uppercase().collect())
}

/// Keys whose label is the character they type. Named keys (Enter, F1,
/// arrows, modifiers) keep their English names under every layout.
fn layout_dependent(key: Key) -> bool {
    let name = key.name();
    name.starts_with("Key")
        || name.starts_with("Digit")
        || matches!(
            key,
            Key::Backquote
                | Key::Backslash
                | Key::BracketLeft
                | Key::BracketRight
                | Key::Comma
                | Key::Equal
                | Key::IntlBackslash
                | Key::IntlRo
                | Key::IntlYen
                | Key::Minus
                | Key::Period
                | Key::Quote
                | Key::Semicolon
                | Key::Slash
        )
}

impl Key {
    /// [`Key::display_name`] under a keyboard layout: character keys show
    /// what they type ("Y" for `KeyZ` on a German layout), named keys and
    /// unknown keys keep the English label.
    pub fn display_name_for_layout(self, layout: &KeyLayout) -> Cow<'static, str> {
        if layout_dependent(self)
            && let Some(name) = layout.get(self)
        {
            return Cow::Owned(name.to_owned());
        }
        self.display_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_names_follow_observed_text_and_fall_back_to_english() {
        let mut layout = KeyLayout::new();
        assert_eq!(Key::KeyZ.display_name_for_layout(&layout), "Z");
        // German QWERTZ: the physical Z key types y, the Y key types z.
        assert!(layout.observe(Key::KeyZ, "y"));
        assert!(layout.observe(Key::KeyY, "z"));
        assert!(!layout.observe(Key::KeyY, "z"), "unchanged");
        assert!(layout.observe(Key::Semicolon, "ö"));
        assert_eq!(Key::KeyZ.display_name_for_layout(&layout), "Y");
        assert_eq!(Key::KeyY.display_name_for_layout(&layout), "Z");
        assert_eq!(Key::Semicolon.display_name_for_layout(&layout), "Ö");
        // Named keys never take layout text.
        layout.set(Key::Enter, "x");
        assert_eq!(Key::Enter.display_name_for_layout(&layout), "Enter");
        // Control and whitespace text is not a name.
        assert!(!layout.observe(Key::Space, " "));
        assert!(!layout.observe(Key::KeyA, "\u{8}"));
        assert!(!layout.observe(Key::KeyA, ""));
        assert_eq!(Key::KeyA.display_name_for_layout(&layout), "A");
    }

    #[test]
    fn modifier_sets_combine_and_match() {
        let both = Modifiers::SHIFT | Modifiers::CONTROL;
        assert!(both.contains(Modifiers::SHIFT));
        assert!(both.contains(Modifiers::NONE));
        assert!(!Modifiers::SHIFT.contains(both));
        assert!(Modifiers::NONE.is_empty());
        assert_eq!(Modifiers::of_key(Key::ControlRight), Modifiers::CONTROL);
        assert_eq!(Modifiers::of_key(Key::KeyA), Modifiers::NONE);
    }
}
