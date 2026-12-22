//! Native event adapter; state and action mapping belong to quasar-input.
//!
//! Every handled event updates the [`InputState`] snapshot and appends an
//! ordered [`quasar_input::InputEvent`], including OS key repeats (flagged as
//! [`KeyState::Repeat`], never press edges) and modifier changes.
use quasar_input::{InputDevice, InputState, Key, KeyState, Modifiers, MouseButton};
use winit::{
    event::{DeviceEvent, ElementState, Ime, KeyEvent, MouseScrollDelta, WindowEvent},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
};

/// Feed one native event without consuming accumulated action or device edges.
pub fn process_window_event(input: &mut InputState, event: &WindowEvent) {
    match event {
        WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } => {
            process_key_event(
                input,
                event.physical_key,
                event.state,
                event.repeat,
                event.text.as_deref(),
            );
            observe_layout(input, event);
        }
        WindowEvent::ModifiersChanged(modifiers) => {
            input.set_modifiers(modifiers_from_winit(modifiers.state()));
        }
        WindowEvent::MouseInput { state, button, .. } => {
            input.mouse_button(mouse_button(*button), state.is_pressed())
        }
        // IME commits are the authoritative text entry path on Wayland and
        // composed-input platforms. Preedit remains separate until commit.
        WindowEvent::Ime(Ime::Commit(text)) => input.commit_text(text),
        WindowEvent::Ime(Ime::Preedit(text, cursor)) => {
            let cursor = cursor.map_or(0, |(start, _)| {
                let start = start.min(text.len());
                text.get(..start).map_or(0, |prefix| prefix.chars().count())
            });
            input.set_preedit(text, cursor);
        }
        WindowEvent::CursorMoved { position, .. } => input.cursor_moved(position.x, position.y),
        WindowEvent::CursorLeft { .. } => input.cursor_left(),
        WindowEvent::MouseWheel { delta, .. } => match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                input.scroll((f64::from(*x), f64::from(*y)), (0.0, 0.0))
            }
            MouseScrollDelta::PixelDelta(p) => input.scroll((0.0, 0.0), (p.x, p.y)),
        },
        WindowEvent::Focused(focused) => input.focus_changed(*focused),
        WindowEvent::HoveredFile(path) => input.hover_file(path),
        WindowEvent::DroppedFile(path) => input.drop_file(path),
        WindowEvent::HoveredFileCancelled => {
            input.files_left();
            input.cursor_left();
        }
        _ => {}
    }
}

/// Converts winit's modifier state.
pub fn modifiers_from_winit(state: ModifiersState) -> Modifiers {
    Modifiers {
        shift: state.shift_key(),
        control: state.control_key(),
        alt: state.alt_key(),
        super_key: state.super_key(),
    }
}

/// Learns the layout name of a character key from an unmodified press, so
/// [`Key::display_name_for_layout`] works on platforms without a keymap
/// query (Wayland, Windows, macOS) once the player has used the key.
fn observe_layout(input: &mut InputState, event: &KeyEvent) {
    if event.state != ElementState::Pressed || !input.modifiers().is_empty() {
        return;
    }
    if let PhysicalKey::Code(code) = event.physical_key
        && let Some(key) = physical_key(code)
        && let winit::keyboard::Key::Character(text) = &event.logical_key
    {
        input.key_layout_mut().observe(key, text);
    }
}

/// Applies a native key event.
///
/// OS auto-repeat never creates a physical or action press edge: a held key
/// remains held until its real release. Repeats are recorded as
/// [`KeyState::Repeat`] events and mark [`InputState::repeated`], for every
/// key (Backspace, Delete, arrows and Home/End included). Printable text from
/// a press or repeat is appended to [`InputState::text`] so chat, console and
/// UI text fields keep normal key-repeat editing. `text` is separate from
/// bindings and is cleared with the other edges by
/// [`InputState::consume_edges`].
pub fn process_key_event(
    input: &mut InputState,
    physical: PhysicalKey,
    state: ElementState,
    repeat: bool,
    text: Option<&str>,
) {
    let key = match physical {
        PhysicalKey::Code(code) => physical_key(code),
        PhysicalKey::Unidentified(_) => None,
    };
    let state = match (state, repeat) {
        (ElementState::Released, _) => KeyState::Released,
        (ElementState::Pressed, true) => KeyState::Repeat,
        (ElementState::Pressed, false) => KeyState::Pressed,
    };
    input.key_event(key, state, text);
}

/// Relative device motion is accepted only for the focused window.
pub fn process_device_event(input: &mut InputState, event: &DeviceEvent, focused: bool) {
    if focused && let DeviceEvent::MouseMotion { delta } = event {
        if delta.0 != 0.0 || delta.1 != 0.0 {
            input.note_device(InputDevice::KeyboardMouse);
        }
        input.relative_motion.0 += delta.0;
        input.relative_motion.1 += delta.1;
    }
}

fn mouse_button(button: winit::event::MouseButton) -> MouseButton {
    match button {
        winit::event::MouseButton::Left => MouseButton::Left,
        winit::event::MouseButton::Right => MouseButton::Right,
        winit::event::MouseButton::Middle => MouseButton::Middle,
        winit::event::MouseButton::Back => MouseButton::Back,
        winit::event::MouseButton::Forward => MouseButton::Forward,
        winit::event::MouseButton::Other(value) => MouseButton::Other(value),
    }
}

/// Maps supported physical codes. Future winit codes are ignored until mapped.
pub fn physical_key(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::Backquote => Key::Backquote,
        KeyCode::Backslash => Key::Backslash,
        KeyCode::BracketLeft => Key::BracketLeft,
        KeyCode::BracketRight => Key::BracketRight,
        KeyCode::Comma => Key::Comma,
        KeyCode::Digit0 => Key::Digit0,
        KeyCode::Digit1 => Key::Digit1,
        KeyCode::Digit2 => Key::Digit2,
        KeyCode::Digit3 => Key::Digit3,
        KeyCode::Digit4 => Key::Digit4,
        KeyCode::Digit5 => Key::Digit5,
        KeyCode::Digit6 => Key::Digit6,
        KeyCode::Digit7 => Key::Digit7,
        KeyCode::Digit8 => Key::Digit8,
        KeyCode::Digit9 => Key::Digit9,
        KeyCode::Equal => Key::Equal,
        KeyCode::IntlBackslash => Key::IntlBackslash,
        KeyCode::IntlRo => Key::IntlRo,
        KeyCode::IntlYen => Key::IntlYen,
        KeyCode::KeyA => Key::KeyA,
        KeyCode::KeyB => Key::KeyB,
        KeyCode::KeyC => Key::KeyC,
        KeyCode::KeyD => Key::KeyD,
        KeyCode::KeyE => Key::KeyE,
        KeyCode::KeyF => Key::KeyF,
        KeyCode::KeyG => Key::KeyG,
        KeyCode::KeyH => Key::KeyH,
        KeyCode::KeyI => Key::KeyI,
        KeyCode::KeyJ => Key::KeyJ,
        KeyCode::KeyK => Key::KeyK,
        KeyCode::KeyL => Key::KeyL,
        KeyCode::KeyM => Key::KeyM,
        KeyCode::KeyN => Key::KeyN,
        KeyCode::KeyO => Key::KeyO,
        KeyCode::KeyP => Key::KeyP,
        KeyCode::KeyQ => Key::KeyQ,
        KeyCode::KeyR => Key::KeyR,
        KeyCode::KeyS => Key::KeyS,
        KeyCode::KeyT => Key::KeyT,
        KeyCode::KeyU => Key::KeyU,
        KeyCode::KeyV => Key::KeyV,
        KeyCode::KeyW => Key::KeyW,
        KeyCode::KeyX => Key::KeyX,
        KeyCode::KeyY => Key::KeyY,
        KeyCode::KeyZ => Key::KeyZ,
        KeyCode::Minus => Key::Minus,
        KeyCode::Period => Key::Period,
        KeyCode::Quote => Key::Quote,
        KeyCode::Semicolon => Key::Semicolon,
        KeyCode::Slash => Key::Slash,
        KeyCode::AltLeft => Key::AltLeft,
        KeyCode::AltRight => Key::AltRight,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::CapsLock => Key::CapsLock,
        KeyCode::ContextMenu => Key::ContextMenu,
        KeyCode::ControlLeft => Key::ControlLeft,
        KeyCode::ControlRight => Key::ControlRight,
        KeyCode::Enter => Key::Enter,
        KeyCode::SuperLeft => Key::SuperLeft,
        KeyCode::SuperRight => Key::SuperRight,
        KeyCode::ShiftLeft => Key::ShiftLeft,
        KeyCode::ShiftRight => Key::ShiftRight,
        KeyCode::Space => Key::Space,
        KeyCode::Tab => Key::Tab,
        KeyCode::Convert => Key::Convert,
        KeyCode::KanaMode => Key::KanaMode,
        KeyCode::Lang1 => Key::Lang1,
        KeyCode::Lang2 => Key::Lang2,
        KeyCode::Lang3 => Key::Lang3,
        KeyCode::Lang4 => Key::Lang4,
        KeyCode::Lang5 => Key::Lang5,
        KeyCode::NonConvert => Key::NonConvert,
        KeyCode::Delete => Key::Delete,
        KeyCode::End => Key::End,
        KeyCode::Help => Key::Help,
        KeyCode::Home => Key::Home,
        KeyCode::Insert => Key::Insert,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::ArrowDown => Key::ArrowDown,
        KeyCode::ArrowLeft => Key::ArrowLeft,
        KeyCode::ArrowRight => Key::ArrowRight,
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::NumLock => Key::NumLock,
        KeyCode::Numpad0 => Key::Numpad0,
        KeyCode::Numpad1 => Key::Numpad1,
        KeyCode::Numpad2 => Key::Numpad2,
        KeyCode::Numpad3 => Key::Numpad3,
        KeyCode::Numpad4 => Key::Numpad4,
        KeyCode::Numpad5 => Key::Numpad5,
        KeyCode::Numpad6 => Key::Numpad6,
        KeyCode::Numpad7 => Key::Numpad7,
        KeyCode::Numpad8 => Key::Numpad8,
        KeyCode::Numpad9 => Key::Numpad9,
        KeyCode::NumpadAdd => Key::NumpadAdd,
        KeyCode::NumpadBackspace => Key::NumpadBackspace,
        KeyCode::NumpadClear => Key::NumpadClear,
        KeyCode::NumpadClearEntry => Key::NumpadClearEntry,
        KeyCode::NumpadComma => Key::NumpadComma,
        KeyCode::NumpadDecimal => Key::NumpadDecimal,
        KeyCode::NumpadDivide => Key::NumpadDivide,
        KeyCode::NumpadEnter => Key::NumpadEnter,
        KeyCode::NumpadEqual => Key::NumpadEqual,
        KeyCode::NumpadHash => Key::NumpadHash,
        KeyCode::NumpadMemoryAdd => Key::NumpadMemoryAdd,
        KeyCode::NumpadMemoryClear => Key::NumpadMemoryClear,
        KeyCode::NumpadMemoryRecall => Key::NumpadMemoryRecall,
        KeyCode::NumpadMemoryStore => Key::NumpadMemoryStore,
        KeyCode::NumpadMemorySubtract => Key::NumpadMemorySubtract,
        KeyCode::NumpadMultiply => Key::NumpadMultiply,
        KeyCode::NumpadParenLeft => Key::NumpadParenLeft,
        KeyCode::NumpadParenRight => Key::NumpadParenRight,
        KeyCode::NumpadStar => Key::NumpadStar,
        KeyCode::NumpadSubtract => Key::NumpadSubtract,
        KeyCode::Escape => Key::Escape,
        KeyCode::Fn => Key::Fn,
        KeyCode::FnLock => Key::FnLock,
        KeyCode::PrintScreen => Key::PrintScreen,
        KeyCode::ScrollLock => Key::ScrollLock,
        KeyCode::Pause => Key::Pause,
        KeyCode::BrowserBack => Key::BrowserBack,
        KeyCode::BrowserFavorites => Key::BrowserFavorites,
        KeyCode::BrowserForward => Key::BrowserForward,
        KeyCode::BrowserHome => Key::BrowserHome,
        KeyCode::BrowserRefresh => Key::BrowserRefresh,
        KeyCode::BrowserSearch => Key::BrowserSearch,
        KeyCode::BrowserStop => Key::BrowserStop,
        KeyCode::Eject => Key::Eject,
        KeyCode::LaunchApp1 => Key::LaunchApp1,
        KeyCode::LaunchApp2 => Key::LaunchApp2,
        KeyCode::LaunchMail => Key::LaunchMail,
        KeyCode::MediaPlayPause => Key::MediaPlayPause,
        KeyCode::MediaSelect => Key::MediaSelect,
        KeyCode::MediaStop => Key::MediaStop,
        KeyCode::MediaTrackNext => Key::MediaTrackNext,
        KeyCode::MediaTrackPrevious => Key::MediaTrackPrevious,
        KeyCode::Power => Key::Power,
        KeyCode::Sleep => Key::Sleep,
        KeyCode::AudioVolumeDown => Key::AudioVolumeDown,
        KeyCode::AudioVolumeMute => Key::AudioVolumeMute,
        KeyCode::AudioVolumeUp => Key::AudioVolumeUp,
        KeyCode::WakeUp => Key::WakeUp,
        KeyCode::Meta => Key::Meta,
        KeyCode::Hyper => Key::Hyper,
        KeyCode::Turbo => Key::Turbo,
        KeyCode::Abort => Key::Abort,
        KeyCode::Resume => Key::Resume,
        KeyCode::Suspend => Key::Suspend,
        KeyCode::Again => Key::Again,
        KeyCode::Copy => Key::Copy,
        KeyCode::Cut => Key::Cut,
        KeyCode::Find => Key::Find,
        KeyCode::Open => Key::Open,
        KeyCode::Paste => Key::Paste,
        KeyCode::Props => Key::Props,
        KeyCode::Select => Key::Select,
        KeyCode::Undo => Key::Undo,
        KeyCode::Hiragana => Key::Hiragana,
        KeyCode::Katakana => Key::Katakana,
        KeyCode::F1 => Key::F1,
        KeyCode::F2 => Key::F2,
        KeyCode::F3 => Key::F3,
        KeyCode::F4 => Key::F4,
        KeyCode::F5 => Key::F5,
        KeyCode::F6 => Key::F6,
        KeyCode::F7 => Key::F7,
        KeyCode::F8 => Key::F8,
        KeyCode::F9 => Key::F9,
        KeyCode::F10 => Key::F10,
        KeyCode::F11 => Key::F11,
        KeyCode::F12 => Key::F12,
        KeyCode::F13 => Key::F13,
        KeyCode::F14 => Key::F14,
        KeyCode::F15 => Key::F15,
        KeyCode::F16 => Key::F16,
        KeyCode::F17 => Key::F17,
        KeyCode::F18 => Key::F18,
        KeyCode::F19 => Key::F19,
        KeyCode::F20 => Key::F20,
        KeyCode::F21 => Key::F21,
        KeyCode::F22 => Key::F22,
        KeyCode::F23 => Key::F23,
        KeyCode::F24 => Key::F24,
        KeyCode::F25 => Key::F25,
        KeyCode::F26 => Key::F26,
        KeyCode::F27 => Key::F27,
        KeyCode::F28 => Key::F28,
        KeyCode::F29 => Key::F29,
        KeyCode::F30 => Key::F30,
        KeyCode::F31 => Key::F31,
        KeyCode::F32 => Key::F32,
        KeyCode::F33 => Key::F33,
        KeyCode::F34 => Key::F34,
        KeyCode::F35 => Key::F35,
        _ => return None,
    })
}

/// Every winit code that maps to a Quasar [`Key`].
#[cfg_attr(not(all(target_os = "linux", feature = "x11")), allow(dead_code))]
pub(crate) const MAPPED_KEY_CODES: &[KeyCode] = &[
    KeyCode::Backquote,
    KeyCode::Backslash,
    KeyCode::BracketLeft,
    KeyCode::BracketRight,
    KeyCode::Comma,
    KeyCode::Digit0,
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
    KeyCode::Equal,
    KeyCode::IntlBackslash,
    KeyCode::IntlRo,
    KeyCode::IntlYen,
    KeyCode::KeyA,
    KeyCode::KeyB,
    KeyCode::KeyC,
    KeyCode::KeyD,
    KeyCode::KeyE,
    KeyCode::KeyF,
    KeyCode::KeyG,
    KeyCode::KeyH,
    KeyCode::KeyI,
    KeyCode::KeyJ,
    KeyCode::KeyK,
    KeyCode::KeyL,
    KeyCode::KeyM,
    KeyCode::KeyN,
    KeyCode::KeyO,
    KeyCode::KeyP,
    KeyCode::KeyQ,
    KeyCode::KeyR,
    KeyCode::KeyS,
    KeyCode::KeyT,
    KeyCode::KeyU,
    KeyCode::KeyV,
    KeyCode::KeyW,
    KeyCode::KeyX,
    KeyCode::KeyY,
    KeyCode::KeyZ,
    KeyCode::Minus,
    KeyCode::Period,
    KeyCode::Quote,
    KeyCode::Semicolon,
    KeyCode::Slash,
    KeyCode::AltLeft,
    KeyCode::AltRight,
    KeyCode::Backspace,
    KeyCode::CapsLock,
    KeyCode::ContextMenu,
    KeyCode::ControlLeft,
    KeyCode::ControlRight,
    KeyCode::Enter,
    KeyCode::SuperLeft,
    KeyCode::SuperRight,
    KeyCode::ShiftLeft,
    KeyCode::ShiftRight,
    KeyCode::Space,
    KeyCode::Tab,
    KeyCode::Convert,
    KeyCode::KanaMode,
    KeyCode::Lang1,
    KeyCode::Lang2,
    KeyCode::Lang3,
    KeyCode::Lang4,
    KeyCode::Lang5,
    KeyCode::NonConvert,
    KeyCode::Delete,
    KeyCode::End,
    KeyCode::Help,
    KeyCode::Home,
    KeyCode::Insert,
    KeyCode::PageDown,
    KeyCode::PageUp,
    KeyCode::ArrowDown,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
    KeyCode::ArrowUp,
    KeyCode::NumLock,
    KeyCode::Numpad0,
    KeyCode::Numpad1,
    KeyCode::Numpad2,
    KeyCode::Numpad3,
    KeyCode::Numpad4,
    KeyCode::Numpad5,
    KeyCode::Numpad6,
    KeyCode::Numpad7,
    KeyCode::Numpad8,
    KeyCode::Numpad9,
    KeyCode::NumpadAdd,
    KeyCode::NumpadBackspace,
    KeyCode::NumpadClear,
    KeyCode::NumpadClearEntry,
    KeyCode::NumpadComma,
    KeyCode::NumpadDecimal,
    KeyCode::NumpadDivide,
    KeyCode::NumpadEnter,
    KeyCode::NumpadEqual,
    KeyCode::NumpadHash,
    KeyCode::NumpadMemoryAdd,
    KeyCode::NumpadMemoryClear,
    KeyCode::NumpadMemoryRecall,
    KeyCode::NumpadMemoryStore,
    KeyCode::NumpadMemorySubtract,
    KeyCode::NumpadMultiply,
    KeyCode::NumpadParenLeft,
    KeyCode::NumpadParenRight,
    KeyCode::NumpadStar,
    KeyCode::NumpadSubtract,
    KeyCode::Escape,
    KeyCode::Fn,
    KeyCode::FnLock,
    KeyCode::PrintScreen,
    KeyCode::ScrollLock,
    KeyCode::Pause,
    KeyCode::BrowserBack,
    KeyCode::BrowserFavorites,
    KeyCode::BrowserForward,
    KeyCode::BrowserHome,
    KeyCode::BrowserRefresh,
    KeyCode::BrowserSearch,
    KeyCode::BrowserStop,
    KeyCode::Eject,
    KeyCode::LaunchApp1,
    KeyCode::LaunchApp2,
    KeyCode::LaunchMail,
    KeyCode::MediaPlayPause,
    KeyCode::MediaSelect,
    KeyCode::MediaStop,
    KeyCode::MediaTrackNext,
    KeyCode::MediaTrackPrevious,
    KeyCode::Power,
    KeyCode::Sleep,
    KeyCode::AudioVolumeDown,
    KeyCode::AudioVolumeMute,
    KeyCode::AudioVolumeUp,
    KeyCode::WakeUp,
    KeyCode::Meta,
    KeyCode::Hyper,
    KeyCode::Turbo,
    KeyCode::Abort,
    KeyCode::Resume,
    KeyCode::Suspend,
    KeyCode::Again,
    KeyCode::Copy,
    KeyCode::Cut,
    KeyCode::Find,
    KeyCode::Open,
    KeyCode::Paste,
    KeyCode::Props,
    KeyCode::Select,
    KeyCode::Undo,
    KeyCode::Hiragana,
    KeyCode::Katakana,
    KeyCode::F1,
    KeyCode::F2,
    KeyCode::F3,
    KeyCode::F4,
    KeyCode::F5,
    KeyCode::F6,
    KeyCode::F7,
    KeyCode::F8,
    KeyCode::F9,
    KeyCode::F10,
    KeyCode::F11,
    KeyCode::F12,
    KeyCode::F13,
    KeyCode::F14,
    KeyCode::F15,
    KeyCode::F16,
    KeyCode::F17,
    KeyCode::F18,
    KeyCode::F19,
    KeyCode::F20,
    KeyCode::F21,
    KeyCode::F22,
    KeyCode::F23,
    KeyCode::F24,
    KeyCode::F25,
    KeyCode::F26,
    KeyCode::F27,
    KeyCode::F28,
    KeyCode::F29,
    KeyCode::F30,
    KeyCode::F31,
    KeyCode::F32,
    KeyCode::F33,
    KeyCode::F34,
    KeyCode::F35,
];

/// The winit code for a Quasar physical key (the inverse of [`physical_key`]).
pub fn key_code(key: Key) -> Option<KeyCode> {
    Some(match key {
        Key::Backquote => KeyCode::Backquote,
        Key::Backslash => KeyCode::Backslash,
        Key::BracketLeft => KeyCode::BracketLeft,
        Key::BracketRight => KeyCode::BracketRight,
        Key::Comma => KeyCode::Comma,
        Key::Digit0 => KeyCode::Digit0,
        Key::Digit1 => KeyCode::Digit1,
        Key::Digit2 => KeyCode::Digit2,
        Key::Digit3 => KeyCode::Digit3,
        Key::Digit4 => KeyCode::Digit4,
        Key::Digit5 => KeyCode::Digit5,
        Key::Digit6 => KeyCode::Digit6,
        Key::Digit7 => KeyCode::Digit7,
        Key::Digit8 => KeyCode::Digit8,
        Key::Digit9 => KeyCode::Digit9,
        Key::Equal => KeyCode::Equal,
        Key::IntlBackslash => KeyCode::IntlBackslash,
        Key::IntlRo => KeyCode::IntlRo,
        Key::IntlYen => KeyCode::IntlYen,
        Key::KeyA => KeyCode::KeyA,
        Key::KeyB => KeyCode::KeyB,
        Key::KeyC => KeyCode::KeyC,
        Key::KeyD => KeyCode::KeyD,
        Key::KeyE => KeyCode::KeyE,
        Key::KeyF => KeyCode::KeyF,
        Key::KeyG => KeyCode::KeyG,
        Key::KeyH => KeyCode::KeyH,
        Key::KeyI => KeyCode::KeyI,
        Key::KeyJ => KeyCode::KeyJ,
        Key::KeyK => KeyCode::KeyK,
        Key::KeyL => KeyCode::KeyL,
        Key::KeyM => KeyCode::KeyM,
        Key::KeyN => KeyCode::KeyN,
        Key::KeyO => KeyCode::KeyO,
        Key::KeyP => KeyCode::KeyP,
        Key::KeyQ => KeyCode::KeyQ,
        Key::KeyR => KeyCode::KeyR,
        Key::KeyS => KeyCode::KeyS,
        Key::KeyT => KeyCode::KeyT,
        Key::KeyU => KeyCode::KeyU,
        Key::KeyV => KeyCode::KeyV,
        Key::KeyW => KeyCode::KeyW,
        Key::KeyX => KeyCode::KeyX,
        Key::KeyY => KeyCode::KeyY,
        Key::KeyZ => KeyCode::KeyZ,
        Key::Minus => KeyCode::Minus,
        Key::Period => KeyCode::Period,
        Key::Quote => KeyCode::Quote,
        Key::Semicolon => KeyCode::Semicolon,
        Key::Slash => KeyCode::Slash,
        Key::AltLeft => KeyCode::AltLeft,
        Key::AltRight => KeyCode::AltRight,
        Key::Backspace => KeyCode::Backspace,
        Key::CapsLock => KeyCode::CapsLock,
        Key::ContextMenu => KeyCode::ContextMenu,
        Key::ControlLeft => KeyCode::ControlLeft,
        Key::ControlRight => KeyCode::ControlRight,
        Key::Enter => KeyCode::Enter,
        Key::SuperLeft => KeyCode::SuperLeft,
        Key::SuperRight => KeyCode::SuperRight,
        Key::ShiftLeft => KeyCode::ShiftLeft,
        Key::ShiftRight => KeyCode::ShiftRight,
        Key::Space => KeyCode::Space,
        Key::Tab => KeyCode::Tab,
        Key::Convert => KeyCode::Convert,
        Key::KanaMode => KeyCode::KanaMode,
        Key::Lang1 => KeyCode::Lang1,
        Key::Lang2 => KeyCode::Lang2,
        Key::Lang3 => KeyCode::Lang3,
        Key::Lang4 => KeyCode::Lang4,
        Key::Lang5 => KeyCode::Lang5,
        Key::NonConvert => KeyCode::NonConvert,
        Key::Delete => KeyCode::Delete,
        Key::End => KeyCode::End,
        Key::Help => KeyCode::Help,
        Key::Home => KeyCode::Home,
        Key::Insert => KeyCode::Insert,
        Key::PageDown => KeyCode::PageDown,
        Key::PageUp => KeyCode::PageUp,
        Key::ArrowDown => KeyCode::ArrowDown,
        Key::ArrowLeft => KeyCode::ArrowLeft,
        Key::ArrowRight => KeyCode::ArrowRight,
        Key::ArrowUp => KeyCode::ArrowUp,
        Key::NumLock => KeyCode::NumLock,
        Key::Numpad0 => KeyCode::Numpad0,
        Key::Numpad1 => KeyCode::Numpad1,
        Key::Numpad2 => KeyCode::Numpad2,
        Key::Numpad3 => KeyCode::Numpad3,
        Key::Numpad4 => KeyCode::Numpad4,
        Key::Numpad5 => KeyCode::Numpad5,
        Key::Numpad6 => KeyCode::Numpad6,
        Key::Numpad7 => KeyCode::Numpad7,
        Key::Numpad8 => KeyCode::Numpad8,
        Key::Numpad9 => KeyCode::Numpad9,
        Key::NumpadAdd => KeyCode::NumpadAdd,
        Key::NumpadBackspace => KeyCode::NumpadBackspace,
        Key::NumpadClear => KeyCode::NumpadClear,
        Key::NumpadClearEntry => KeyCode::NumpadClearEntry,
        Key::NumpadComma => KeyCode::NumpadComma,
        Key::NumpadDecimal => KeyCode::NumpadDecimal,
        Key::NumpadDivide => KeyCode::NumpadDivide,
        Key::NumpadEnter => KeyCode::NumpadEnter,
        Key::NumpadEqual => KeyCode::NumpadEqual,
        Key::NumpadHash => KeyCode::NumpadHash,
        Key::NumpadMemoryAdd => KeyCode::NumpadMemoryAdd,
        Key::NumpadMemoryClear => KeyCode::NumpadMemoryClear,
        Key::NumpadMemoryRecall => KeyCode::NumpadMemoryRecall,
        Key::NumpadMemoryStore => KeyCode::NumpadMemoryStore,
        Key::NumpadMemorySubtract => KeyCode::NumpadMemorySubtract,
        Key::NumpadMultiply => KeyCode::NumpadMultiply,
        Key::NumpadParenLeft => KeyCode::NumpadParenLeft,
        Key::NumpadParenRight => KeyCode::NumpadParenRight,
        Key::NumpadStar => KeyCode::NumpadStar,
        Key::NumpadSubtract => KeyCode::NumpadSubtract,
        Key::Escape => KeyCode::Escape,
        Key::Fn => KeyCode::Fn,
        Key::FnLock => KeyCode::FnLock,
        Key::PrintScreen => KeyCode::PrintScreen,
        Key::ScrollLock => KeyCode::ScrollLock,
        Key::Pause => KeyCode::Pause,
        Key::BrowserBack => KeyCode::BrowserBack,
        Key::BrowserFavorites => KeyCode::BrowserFavorites,
        Key::BrowserForward => KeyCode::BrowserForward,
        Key::BrowserHome => KeyCode::BrowserHome,
        Key::BrowserRefresh => KeyCode::BrowserRefresh,
        Key::BrowserSearch => KeyCode::BrowserSearch,
        Key::BrowserStop => KeyCode::BrowserStop,
        Key::Eject => KeyCode::Eject,
        Key::LaunchApp1 => KeyCode::LaunchApp1,
        Key::LaunchApp2 => KeyCode::LaunchApp2,
        Key::LaunchMail => KeyCode::LaunchMail,
        Key::MediaPlayPause => KeyCode::MediaPlayPause,
        Key::MediaSelect => KeyCode::MediaSelect,
        Key::MediaStop => KeyCode::MediaStop,
        Key::MediaTrackNext => KeyCode::MediaTrackNext,
        Key::MediaTrackPrevious => KeyCode::MediaTrackPrevious,
        Key::Power => KeyCode::Power,
        Key::Sleep => KeyCode::Sleep,
        Key::AudioVolumeDown => KeyCode::AudioVolumeDown,
        Key::AudioVolumeMute => KeyCode::AudioVolumeMute,
        Key::AudioVolumeUp => KeyCode::AudioVolumeUp,
        Key::WakeUp => KeyCode::WakeUp,
        Key::Meta => KeyCode::Meta,
        Key::Hyper => KeyCode::Hyper,
        Key::Turbo => KeyCode::Turbo,
        Key::Abort => KeyCode::Abort,
        Key::Resume => KeyCode::Resume,
        Key::Suspend => KeyCode::Suspend,
        Key::Again => KeyCode::Again,
        Key::Copy => KeyCode::Copy,
        Key::Cut => KeyCode::Cut,
        Key::Find => KeyCode::Find,
        Key::Open => KeyCode::Open,
        Key::Paste => KeyCode::Paste,
        Key::Props => KeyCode::Props,
        Key::Select => KeyCode::Select,
        Key::Undo => KeyCode::Undo,
        Key::Hiragana => KeyCode::Hiragana,
        Key::Katakana => KeyCode::Katakana,
        Key::F1 => KeyCode::F1,
        Key::F2 => KeyCode::F2,
        Key::F3 => KeyCode::F3,
        Key::F4 => KeyCode::F4,
        Key::F5 => KeyCode::F5,
        Key::F6 => KeyCode::F6,
        Key::F7 => KeyCode::F7,
        Key::F8 => KeyCode::F8,
        Key::F9 => KeyCode::F9,
        Key::F10 => KeyCode::F10,
        Key::F11 => KeyCode::F11,
        Key::F12 => KeyCode::F12,
        Key::F13 => KeyCode::F13,
        Key::F14 => KeyCode::F14,
        Key::F15 => KeyCode::F15,
        Key::F16 => KeyCode::F16,
        Key::F17 => KeyCode::F17,
        Key::F18 => KeyCode::F18,
        Key::F19 => KeyCode::F19,
        Key::F20 => KeyCode::F20,
        Key::F21 => KeyCode::F21,
        Key::F22 => KeyCode::F22,
        Key::F23 => KeyCode::F23,
        Key::F24 => KeyCode::F24,
        Key::F25 => KeyCode::F25,
        Key::F26 => KeyCode::F26,
        Key::F27 => KeyCode::F27,
        Key::F28 => KeyCode::F28,
        Key::F29 => KeyCode::F29,
        Key::F30 => KeyCode::F30,
        Key::F31 => KeyCode::F31,
        Key::F32 => KeyCode::F32,
        Key::F33 => KeyCode::F33,
        Key::F34 => KeyCode::F34,
        Key::F35 => KeyCode::F35,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_input::{Binding, Bindings};
    #[test]
    fn keyboard_auto_repeat_preserves_text_but_not_gameplay_edges() {
        let mut input = InputState::default();
        let mut bindings = Bindings::default();
        bindings.bind("fire", Binding::key(Key::KeyW));
        input.set_bindings(bindings).unwrap();
        process_key_event(
            &mut input,
            PhysicalKey::Code(KeyCode::KeyW),
            ElementState::Pressed,
            false,
            Some("w"),
        );
        assert!(input.action("fire").pressed);
        assert_eq!(input.text, "w");
        input.consume_edges();
        for _ in 0..3 {
            process_key_event(
                &mut input,
                PhysicalKey::Code(KeyCode::KeyW),
                ElementState::Pressed,
                true,
                Some("w"),
            );
        }
        // Repeat text reaches chat/console fields, but the physical press and
        // action edge remain consumed while the key is held.
        assert_eq!(input.text, "www");
        assert!(input.action("fire").held());
        assert!(!input.action("fire").pressed);
        assert!(!input.pressed(Key::KeyW));
        process_key_event(
            &mut input,
            PhysicalKey::Code(KeyCode::KeyW),
            ElementState::Released,
            false,
            Some("ignored"),
        );
        assert!(!input.action("fire").held());
        assert!(input.action("fire").released);
        assert_eq!(input.text, "www");
        input.consume_edges();
        assert!(input.text.is_empty());
    }

    #[test]
    fn ime_commit_updates_text_without_creating_a_key_edge() {
        let mut input = InputState::default();
        process_window_event(&mut input, &WindowEvent::Ime(Ime::Commit("chat".into())));
        assert_eq!(input.text, "chat");
        input.consume_edges();
        assert!(input.text.is_empty());
    }

    #[test]
    fn ime_preedit_stays_separate_until_commit() {
        let mut input = InputState::default();
        process_window_event(
            &mut input,
            &WindowEvent::Ime(Ime::Preedit("かな".into(), Some((6, 6)))),
        );
        assert_eq!(input.preedit, "かな");
        assert_eq!(input.preedit_cursor, 2);
        assert!(input.text.is_empty());
        process_window_event(&mut input, &WindowEvent::Ime(Ime::Commit("仮名".into())));
        assert!(input.preedit.is_empty());
        assert_eq!(input.preedit_cursor, 0);
        assert_eq!(input.text, "仮名");
    }

    #[test]
    fn pointer_activity_marks_keyboard_mouse_as_the_active_device() {
        let mut input = InputState::default();
        input.gamepad_button(quasar_input::GamepadButton::South, true);
        let moved = |x: f64| WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: winit::dpi::PhysicalPosition::new(x, 10.0),
        };
        // The first position report (window entry) and a repeat of the same
        // spot are not deliberate mouse use.
        process_window_event(&mut input, &moved(5.0));
        process_window_event(&mut input, &moved(5.0));
        assert_eq!(input.last_active_device(), Some(InputDevice::Gamepad));
        process_window_event(&mut input, &moved(9.0));
        assert_eq!(input.last_active_device(), Some(InputDevice::KeyboardMouse));
        input.gamepad_button(quasar_input::GamepadButton::South, false);
        input.gamepad_button(quasar_input::GamepadButton::East, true);
        process_device_event(
            &mut input,
            &DeviceEvent::MouseMotion { delta: (0.0, 0.0) },
            true,
        );
        assert_eq!(input.last_active_device(), Some(InputDevice::Gamepad));
        process_device_event(
            &mut input,
            &DeviceEvent::MouseMotion { delta: (1.0, 0.0) },
            true,
        );
        assert_eq!(input.last_active_device(), Some(InputDevice::KeyboardMouse));
    }

    #[test]
    fn adapter_preserves_focus_release_and_separates_wheel_units() {
        let mut input = InputState::default();
        let mut bindings = Bindings::default();
        bindings.bind("move", Binding::key(Key::KeyW));
        input.set_bindings(bindings).unwrap();
        input.key(Key::KeyW, true);
        process_device_event(
            &mut input,
            &DeviceEvent::MouseMotion { delta: (3.0, 4.0) },
            false,
        );
        assert_eq!(input.relative_motion, (0.0, 0.0));
        process_device_event(
            &mut input,
            &DeviceEvent::MouseMotion { delta: (3.0, 4.0) },
            true,
        );
        assert_eq!(input.relative_motion, (3.0, 4.0));
        let scroll = |delta| WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta,
            phase: winit::event::TouchPhase::Moved,
        };
        process_window_event(&mut input, &scroll(MouseScrollDelta::LineDelta(1.0, 2.0)));
        process_window_event(
            &mut input,
            &scroll(MouseScrollDelta::PixelDelta(
                winit::dpi::PhysicalPosition::new(5.0, 6.0),
            )),
        );
        assert_eq!(input.scroll_lines, (1.0, 2.0));
        assert_eq!(input.scroll_pixels, (5.0, 6.0));
        process_window_event(&mut input, &WindowEvent::Focused(false));
        assert!(!input.action("move").held());
        assert!(!input.action("move").pressed);
        assert!(input.action("move").released);
        assert_eq!(physical_key(KeyCode::KeyW), Some(Key::KeyW));
    }

    #[test]
    fn native_repeats_of_editing_keys_become_repeat_events() {
        let mut input = InputState::default();
        for repeat in [false, true, true] {
            process_key_event(
                &mut input,
                PhysicalKey::Code(KeyCode::Backspace),
                ElementState::Pressed,
                repeat,
                None,
            );
        }
        assert!(input.pressed(Key::Backspace));
        assert!(input.repeated(Key::Backspace));
        let states: Vec<KeyState> = input
            .events()
            .iter()
            .filter_map(|event| match event {
                quasar_input::InputEvent::Key { state, .. } => Some(*state),
                _ => None,
            })
            .collect();
        assert_eq!(
            states,
            vec![KeyState::Pressed, KeyState::Repeat, KeyState::Repeat]
        );
    }

    #[test]
    fn modifier_changes_and_focus_loss_are_tracked() {
        let mut input = InputState::default();
        process_window_event(
            &mut input,
            &WindowEvent::ModifiersChanged(winit::event::Modifiers::from(
                ModifiersState::SHIFT | ModifiersState::CONTROL,
            )),
        );
        assert_eq!(input.modifiers(), Modifiers::SHIFT | Modifiers::CONTROL);
        process_window_event(&mut input, &WindowEvent::Focused(false));
        assert!(input.modifiers().is_empty());
        assert!(
            input
                .events()
                .iter()
                .any(|event| matches!(event, quasar_input::InputEvent::Focus(false)))
        );
    }

    #[test]
    fn key_codes_round_trip_through_physical_keys() {
        for code in [
            KeyCode::KeyA,
            KeyCode::KeyZ,
            KeyCode::Digit0,
            KeyCode::Semicolon,
            KeyCode::ShiftLeft,
            KeyCode::F35,
            KeyCode::NumpadEnter,
        ] {
            let key = physical_key(code).unwrap();
            assert_eq!(key_code(key), Some(code));
        }
    }
}
