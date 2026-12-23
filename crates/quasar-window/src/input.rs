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

macro_rules! define_key_codes {
    ($($key:ident)*) => {
        /// Maps supported physical codes. Future winit codes are ignored until mapped.
        pub fn physical_key(code: KeyCode) -> Option<Key> {
            Some(match code {
                $(KeyCode::$key => Key::$key,)*
                _ => return None,
            })
        }

        /// Every winit code that maps to a Quasar [`Key`].
        #[cfg_attr(not(all(target_os = "linux", feature = "x11")), allow(dead_code))]
        pub(crate) const MAPPED_KEY_CODES: &[KeyCode] = &[$(KeyCode::$key),*];

        /// The winit code for a Quasar physical key (the inverse of [`physical_key`]).
        pub fn key_code(key: Key) -> Option<KeyCode> {
            Some(match key {
                $(Key::$key => KeyCode::$key,)*
                _ => return None,
            })
        }
    };
}
quasar_input::with_every_key!(define_key_codes);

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
    fn every_key_has_the_winit_code_of_its_name() {
        for &code in MAPPED_KEY_CODES {
            let key = physical_key(code).unwrap();
            assert_eq!(key.name(), format!("{code:?}"));
            assert_eq!(key_code(key), Some(code));
        }
        assert_eq!(MAPPED_KEY_CODES.len(), 194);
    }
}
