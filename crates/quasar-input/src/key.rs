//! Backend-independent physical key identifiers (W3C UI Events code names).
use serde::{Deserialize, Serialize};

/// The one list of the physical keys: hands every name in [`Key`] to the macro
/// `$with`, in order. `quasar-window` makes its tables from it.
#[doc(hidden)]
#[macro_export]
macro_rules! with_every_key {
    ($with:ident) => {
        $with! {
            Backquote Backslash BracketLeft BracketRight Comma Digit0 Digit1
            Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Equal
            IntlBackslash IntlRo IntlYen KeyA KeyB KeyC KeyD KeyE KeyF KeyG
            KeyH KeyI KeyJ KeyK KeyL KeyM KeyN KeyO KeyP KeyQ KeyR KeyS KeyT
            KeyU KeyV KeyW KeyX KeyY KeyZ Minus Period Quote Semicolon Slash
            AltLeft AltRight Backspace CapsLock ContextMenu ControlLeft
            ControlRight Enter SuperLeft SuperRight ShiftLeft ShiftRight
            Space Tab Convert KanaMode Lang1 Lang2 Lang3 Lang4 Lang5
            NonConvert Delete End Help Home Insert PageDown PageUp ArrowDown
            ArrowLeft ArrowRight ArrowUp NumLock Numpad0 Numpad1 Numpad2
            Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8 Numpad9 NumpadAdd
            NumpadBackspace NumpadClear NumpadClearEntry NumpadComma
            NumpadDecimal NumpadDivide NumpadEnter NumpadEqual NumpadHash
            NumpadMemoryAdd NumpadMemoryClear NumpadMemoryRecall
            NumpadMemoryStore NumpadMemorySubtract NumpadMultiply
            NumpadParenLeft NumpadParenRight NumpadStar NumpadSubtract Escape
            Fn FnLock PrintScreen ScrollLock Pause BrowserBack
            BrowserFavorites BrowserForward BrowserHome BrowserRefresh
            BrowserSearch BrowserStop Eject LaunchApp1 LaunchApp2 LaunchMail
            MediaPlayPause MediaSelect MediaStop MediaTrackNext
            MediaTrackPrevious Power Sleep AudioVolumeDown AudioVolumeMute
            AudioVolumeUp WakeUp Meta Hyper Turbo Abort Resume Suspend Again
            Copy Cut Find Open Paste Props Select Undo Hiragana Katakana F1
            F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19
            F20 F21 F22 F23 F24 F25 F26 F27 F28 F29 F30 F31 F32 F33 F34 F35
        }
    };
}

macro_rules! define_keys {
    ($($key:ident)*) => {
        /// Physical keyboard locations, independent of keyboard layout and text input.
        /// Names match winit/W3C codes, but this type has no native window dependency.
        #[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
        #[non_exhaustive]
        pub enum Key {
            $($key,)*
        }

        impl Key {
            /// Parses a W3C/physical key code such as `KeyW`, `Space`, or `ArrowUp`.
            pub fn from_name(name: &str) -> Option<Self> {
                Some(match name {
                    $(stringify!($key) => Self::$key,)*
                    _ => return None,
                })
            }
            /// Canonical W3C/physical key code name.
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$key => stringify!($key),)*
                }
            }
        }
    };
}
with_every_key!(define_keys);

impl std::str::FromStr for Key {
    type Err = KeyNameError;
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::from_name(name).ok_or_else(|| KeyNameError(name.to_owned()))
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyNameError(pub String);
impl std::fmt::Display for KeyNameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "unknown physical key name '{}'", self.0)
    }
}
impl std::error::Error for KeyNameError {}

#[cfg(test)]
mod tests {
    use super::*;
    /// Every key's name, which saved bindings hold, in the order of the enum,
    /// which binary formats count by.
    const NAMES: &str = "
        Backquote Backslash BracketLeft BracketRight Comma Digit0 Digit1
        Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Equal
        IntlBackslash IntlRo IntlYen KeyA KeyB KeyC KeyD KeyE KeyF KeyG KeyH
        KeyI KeyJ KeyK KeyL KeyM KeyN KeyO KeyP KeyQ KeyR KeyS KeyT KeyU KeyV
        KeyW KeyX KeyY KeyZ Minus Period Quote Semicolon Slash AltLeft
        AltRight Backspace CapsLock ContextMenu ControlLeft ControlRight
        Enter SuperLeft SuperRight ShiftLeft ShiftRight Space Tab Convert
        KanaMode Lang1 Lang2 Lang3 Lang4 Lang5 NonConvert Delete End Help
        Home Insert PageDown PageUp ArrowDown ArrowLeft ArrowRight ArrowUp
        NumLock Numpad0 Numpad1 Numpad2 Numpad3 Numpad4 Numpad5 Numpad6
        Numpad7 Numpad8 Numpad9 NumpadAdd NumpadBackspace NumpadClear
        NumpadClearEntry NumpadComma NumpadDecimal NumpadDivide NumpadEnter
        NumpadEqual NumpadHash NumpadMemoryAdd NumpadMemoryClear
        NumpadMemoryRecall NumpadMemoryStore NumpadMemorySubtract
        NumpadMultiply NumpadParenLeft NumpadParenRight NumpadStar
        NumpadSubtract Escape Fn FnLock PrintScreen ScrollLock Pause
        BrowserBack BrowserFavorites BrowserForward BrowserHome
        BrowserRefresh BrowserSearch BrowserStop Eject LaunchApp1 LaunchApp2
        LaunchMail MediaPlayPause MediaSelect MediaStop MediaTrackNext
        MediaTrackPrevious Power Sleep AudioVolumeDown AudioVolumeMute
        AudioVolumeUp WakeUp Meta Hyper Turbo Abort Resume Suspend Again Copy
        Cut Find Open Paste Props Select Undo Hiragana Katakana F1 F2 F3 F4
        F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19 F20 F21 F22
        F23 F24 F25 F26 F27 F28 F29 F30 F31 F32 F33 F34 F35
    ";

    #[test]
    fn every_name_and_serialized_form_stays() {
        let names: Vec<&str> = NAMES.split_whitespace().collect();
        assert_eq!(names.len(), 194);
        for (index, name) in names.iter().enumerate() {
            let key = Key::from_name(name).unwrap_or_else(|| panic!("no key {name}"));
            assert_eq!(key as usize, index, "{name}");
            assert_eq!(key.name(), *name);
            assert_eq!(name.parse::<Key>().as_ref(), Ok(&key));
            assert_eq!(serde_json::to_value(key).unwrap(), *name);
            assert_eq!(serde_json::from_value::<Key>((*name).into()).unwrap(), key);
        }
        // The list holds every key: none comes after the last one.
        macro_rules! count {
            ($($key:ident)*) => { [$(Key::$key),*].len() };
        }
        assert_eq!(with_every_key!(count), names.len());
        assert!(Key::from_name("NotAKey").is_none());
        assert!("NotAKey".parse::<Key>().is_err());
    }
}
