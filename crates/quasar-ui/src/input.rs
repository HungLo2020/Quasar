//! Optional `quasar-input` adapter. Games can also build `UiInput` manually.
use crate::{ButtonState, PointerButton, UiInput, UiInputEvent, UiKey};
use quasar_input::{FrameInput, InputEvent, InputState, Key, KeyState, MouseButton};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiBindings {
    pub up: String,
    pub down: String,
    pub left: String,
    pub right: String,
    pub next: String,
    pub previous: String,
    pub activate: String,
    pub cancel: String,
}

impl Default for UiBindings {
    fn default() -> Self {
        Self::new(
            "ui_up",
            "ui_down",
            "ui_left",
            "ui_right",
            "ui_next",
            "ui_previous",
            "ui_activate",
            "ui_cancel",
        )
    }
}

impl UiBindings {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        up: impl Into<String>,
        down: impl Into<String>,
        left: impl Into<String>,
        right: impl Into<String>,
        next: impl Into<String>,
        previous: impl Into<String>,
        activate: impl Into<String>,
        cancel: impl Into<String>,
    ) -> Self {
        Self {
            up: up.into(),
            down: down.into(),
            left: left.into(),
            right: right.into(),
            next: next.into(),
            previous: previous.into(),
            activate: activate.into(),
            cancel: cancel.into(),
        }
    }
}

/// Maps a runner frame snapshot into a UI snapshot.
///
/// This is the preferred path for applications using `quasar-app`: the same
/// edges are visible to UI and fixed simulation, and UI consumption can be
/// routed explicitly through `FrameInput`. Editing keys (Backspace, Delete,
/// arrows, Home/End, PageUp/PageDown) follow OS key repeat; Ctrl+A, Ctrl+C,
/// Ctrl+X and Ctrl+V become select-all, copy, cut and paste, and Ctrl+Z,
/// Ctrl+Shift+Z and Ctrl+Y undo and redo. Cmd does the same as Ctrl. The
/// letters are the ones the keyboard layout types.
pub fn from_frame_input(input: &FrameInput, bindings: &UiBindings) -> UiInput {
    build(
        &|name| input.action(name).pressed,
        &|key| input.pressed(key),
        &|key| input.pressed_or_repeated(key),
        input.events(),
        &|button| {
            (
                input.mouse_held(button),
                input.mouse_pressed(button),
                input.mouse_released(button),
            )
        },
        input.modifiers(),
        input.cursor_physical(),
        [input.scroll_lines(), input.scroll_pixels()],
        input.text(),
        input.preedit(),
        input.preedit_cursor(),
        bindings,
    )
}

/// Maps physical/action input into a UI snapshot. Text is passed separately from
/// physical key state, preserving IME/committed text.
///
/// Prefer [`from_frame_input`] with the runner's frame snapshot.
pub fn from_input_state(input: &InputState, bindings: &UiBindings) -> UiInput {
    build(
        &|name| input.action(name).pressed,
        &|key| input.pressed(key),
        &|key| input.pressed_or_repeated(key),
        input.events(),
        &|button| {
            (
                input.mouse_held(button),
                input.mouse_pressed(button),
                input.mouse_released(button),
            )
        },
        input.modifiers(),
        input.cursor_physical,
        [input.scroll_lines, input.scroll_pixels],
        &input.text,
        &input.preedit,
        input.preedit_cursor,
        bindings,
    )
}

/// Converts `quasar-input` modifiers.
pub fn modifiers(modifiers: quasar_input::Modifiers) -> crate::Modifiers {
    crate::Modifiers {
        shift: modifiers.shift,
        control: modifiers.control,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

/// The commands given in `events`, with the modifiers held at each press
/// (they may be up again by the end of the frame).
fn commands(events: &[InputEvent]) -> impl Iterator<Item = (UiKey, bool)> + '_ {
    events.iter().filter_map(|event| {
        let InputEvent::Key {
            state: state @ (KeyState::Pressed | KeyState::Repeat),
            modifiers,
            ..
        } = event
        else {
            return None;
        };
        let key = command_key(event.shortcut_key()?, *modifiers)?;
        Some((key, *state == KeyState::Repeat))
    })
}

/// The command that Ctrl or Cmd with a letter gives. Ctrl+Alt is AltGr, which
/// types.
fn command_key(key: Key, modifiers: quasar_input::Modifiers) -> Option<UiKey> {
    if !modifiers.is_command() {
        return None;
    }
    Some(match key {
        Key::KeyA => UiKey::SelectAll,
        Key::KeyC => UiKey::Copy,
        Key::KeyX => UiKey::Cut,
        Key::KeyV => UiKey::Paste,
        Key::KeyZ if modifiers.shift => UiKey::Redo,
        Key::KeyZ => UiKey::Undo,
        Key::KeyY => UiKey::Redo,
        _ => return None,
    })
}

fn vec2((x, y): (f64, f64)) -> crate::Vec2 {
    crate::Vec2::new(x as f32, y as f32)
}

#[allow(clippy::too_many_arguments)]
fn build(
    action: &dyn Fn(&str) -> bool,
    pressed: &dyn Fn(Key) -> bool,
    repeating: &dyn Fn(Key) -> bool,
    events: &[InputEvent],
    mouse: &dyn Fn(MouseButton) -> (bool, bool, bool),
    mods: quasar_input::Modifiers,
    cursor: Option<(f64, f64)>,
    scroll: [(f64, f64); 2],
    text: &str,
    preedit: &str,
    preedit_cursor: usize,
    bindings: &UiBindings,
) -> UiInput {
    let button = |button: MouseButton| {
        let (down, pressed, released) = mouse(button);
        ButtonState {
            down,
            pressed,
            released,
        }
    };
    let primary = button(MouseButton::Left);
    let commands: Vec<(UiKey, bool)> = commands(events).collect();
    let command = |key, repeats: bool| {
        let given = |(command, repeat): &(UiKey, bool)| *command == key && (repeats || !repeat);
        commands.iter().any(given)
    };
    UiInput {
        pointer: cursor.map(|(x, y)| crate::Vec2::new(x as f32, y as f32)),
        primary_down: primary.down,
        primary_pressed: primary.pressed,
        primary_released: primary.released,
        scroll: vec2(scroll[0]),
        scroll_pixels: vec2(scroll[1]),
        up: action(&bindings.up) || repeating(Key::ArrowUp) && !pressed(Key::ArrowUp),
        down: action(&bindings.down) || repeating(Key::ArrowDown) && !pressed(Key::ArrowDown),
        left: action(&bindings.left) || repeating(Key::ArrowLeft) && !pressed(Key::ArrowLeft),
        right: action(&bindings.right) || repeating(Key::ArrowRight) && !pressed(Key::ArrowRight),
        next: action(&bindings.next),
        previous: action(&bindings.previous),
        activate: action(&bindings.activate),
        cancel: action(&bindings.cancel),
        text: text.to_owned(),
        backspace: repeating(Key::Backspace),
        delete: repeating(Key::Delete),
        home: repeating(Key::Home),
        end: repeating(Key::End),
        shift: mods.shift,
        preedit: preedit.to_owned(),
        preedit_cursor,
        select_all: command(UiKey::SelectAll, false),
        secondary: button(MouseButton::Right),
        middle: button(MouseButton::Middle),
        back: button(MouseButton::Back),
        forward: button(MouseButton::Forward),
        modifiers: modifiers(mods),
        copy: command(UiKey::Copy, false),
        cut: command(UiKey::Cut, false),
        paste: command(UiKey::Paste, true),
        undo: command(UiKey::Undo, true),
        redo: command(UiKey::Redo, true),
        page_up: repeating(Key::PageUp),
        page_down: repeating(Key::PageDown),
        access: Vec::new(),
    }
}

/// The frame's input as ordered events for [`crate::Ui::apply_events`]
/// and [`crate::LineEditor::apply_events`]: every key press and repeat,
/// typed text, pointer motion, buttons and wheel, in arrival order.
///
/// Editing and navigation keys are read from the physical keys (arrows,
/// Tab, Enter, Escape, Backspace, Delete, Home, End, Page Up/Down and
/// Ctrl/Cmd+A/C/X/V/Z/Y). UI actions pressed through other bindings (for
/// example a gamepad's `ui_activate`) come first, as long as no key event
/// in the frame already produced them.
pub fn events_from_frame_input(input: &FrameInput, bindings: &UiBindings) -> Vec<UiInputEvent> {
    events(
        input.events(),
        &|name| input.action(name).pressed,
        input.modifiers(),
        bindings,
    )
}

/// [`events_from_frame_input`] for an [`InputState`] (events since the
/// edges were last consumed).
pub fn events_from_input_state(input: &InputState, bindings: &UiBindings) -> Vec<UiInputEvent> {
    events(
        input.events(),
        &|name| input.action(name).pressed,
        input.modifiers(),
        bindings,
    )
}

/// The UI key a key press means, if any. For letters, pass the key of
/// [`InputEvent::shortcut_key`], which follows the keyboard layout.
pub fn ui_key(key: Key, modifiers: quasar_input::Modifiers) -> Option<UiKey> {
    if let Some(command) = command_key(key, modifiers) {
        return Some(command);
    }
    Some(match key {
        Key::ArrowUp => UiKey::Up,
        Key::ArrowDown => UiKey::Down,
        Key::ArrowLeft => UiKey::Left,
        Key::ArrowRight => UiKey::Right,
        Key::Tab if modifiers.shift => UiKey::Previous,
        Key::Tab => UiKey::Next,
        Key::Enter | Key::NumpadEnter => UiKey::Activate,
        Key::Escape => UiKey::Cancel,
        Key::Backspace => UiKey::Backspace,
        Key::Delete => UiKey::Delete,
        Key::Home => UiKey::Home,
        Key::End => UiKey::End,
        Key::PageUp => UiKey::PageUp,
        Key::PageDown => UiKey::PageDown,
        _ => return None,
    })
}

fn pointer_button(button: MouseButton) -> Option<PointerButton> {
    Some(match button {
        MouseButton::Left => PointerButton::Primary,
        MouseButton::Right => PointerButton::Secondary,
        MouseButton::Middle => PointerButton::Middle,
        MouseButton::Back => PointerButton::Back,
        MouseButton::Forward => PointerButton::Forward,
        MouseButton::Other(_) => return None,
    })
}

fn events(
    stream: &[InputEvent],
    action: &dyn Fn(&str) -> bool,
    mods: quasar_input::Modifiers,
    bindings: &UiBindings,
) -> Vec<UiInputEvent> {
    let mut out = Vec::with_capacity(stream.len());
    for event in stream {
        match event {
            InputEvent::Key {
                state: KeyState::Pressed | KeyState::Repeat,
                text,
                modifiers: key_mods,
                ..
            } => {
                if let Some(ui) = (event.shortcut_key()).and_then(|key| ui_key(key, *key_mods)) {
                    out.push(UiInputEvent::Key {
                        key: ui,
                        modifiers: modifiers(*key_mods),
                    });
                }
                if let Some(text) = text
                    && !key_mods.is_command()
                    && text.chars().any(|ch| !ch.is_control())
                {
                    out.push(UiInputEvent::Text(text.clone()));
                }
            }
            InputEvent::Key { .. } | InputEvent::Focus(_) => {}
            InputEvent::Text(text) => out.push(UiInputEvent::Text(text.clone())),
            InputEvent::Preedit { text, cursor } => out.push(UiInputEvent::Preedit {
                text: text.clone(),
                cursor: *cursor,
            }),
            InputEvent::CursorMoved { x, y } => {
                out.push(UiInputEvent::PointerMoved(crate::Vec2::new(
                    *x as f32, *y as f32,
                )));
            }
            InputEvent::CursorLeft => out.push(UiInputEvent::PointerLeft),
            InputEvent::MouseButton {
                button,
                pressed,
                position,
                ..
            } => {
                if let Some((x, y)) = position {
                    out.push(UiInputEvent::PointerMoved(crate::Vec2::new(
                        *x as f32, *y as f32,
                    )));
                }
                if let Some(button) = pointer_button(*button) {
                    out.push(UiInputEvent::Button {
                        button,
                        pressed: *pressed,
                    });
                }
            }
            InputEvent::Scroll { lines, pixels, .. } => {
                if *lines != (0.0, 0.0) {
                    out.push(UiInputEvent::Scroll(vec2(*lines)));
                }
                if *pixels != (0.0, 0.0) {
                    out.push(UiInputEvent::ScrollPixels(vec2(*pixels)));
                }
            }
            InputEvent::Modifiers(m) => out.push(UiInputEvent::Modifiers(modifiers(*m))),
        }
    }
    // Actions from other devices or rebinds, ahead of the ordered stream.
    let mut leading = Vec::new();
    for (name, key) in [
        (&bindings.up, UiKey::Up),
        (&bindings.down, UiKey::Down),
        (&bindings.left, UiKey::Left),
        (&bindings.right, UiKey::Right),
        (&bindings.next, UiKey::Next),
        (&bindings.previous, UiKey::Previous),
        (&bindings.activate, UiKey::Activate),
        (&bindings.cancel, UiKey::Cancel),
    ] {
        let from_keys = out
            .iter()
            .any(|event| matches!(event, UiInputEvent::Key { key: k, .. } if *k == key));
        if action(name) && !from_keys {
            leading.push(UiInputEvent::Key {
                key,
                modifiers: modifiers(mods),
            });
        }
    }
    leading.extend(out);
    leading
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_input::{Binding, Bindings, MouseButton};

    #[test]
    fn frame_input_maps_actions_pointer_text_and_modifiers() {
        let mut bindings = Bindings::default();
        bindings.bind("ui_activate", Binding::key(Key::Enter));
        let mut state = InputState::default();
        state.set_bindings(bindings).unwrap();
        state.key(Key::Enter, true);
        state.key(Key::ShiftLeft, true);
        state.mouse_button(MouseButton::Left, true);
        state.cursor_physical = Some((12.0, 34.0));
        state.scroll_lines = (0.0, -2.0);
        state.text = "é".into();
        state.preedit = "e".into();
        state.preedit_cursor = 1;
        let frame = state.frame(1);
        let input = from_frame_input(&frame, &UiBindings::default());
        assert!(input.activate);
        assert!(input.primary_down);
        assert!(input.primary_pressed);
        assert_eq!(input.pointer, Some(crate::Vec2::new(12.0, 34.0)));
        assert_eq!(input.scroll, crate::Vec2::new(0.0, -2.0));
        assert_eq!(input.text, "é");
        assert_eq!(input.preedit, "e");
        assert_eq!(input.preedit_cursor, 1);
        assert!(input.shift);
    }

    #[test]
    fn frame_input_does_not_report_a_held_action_as_pressed() {
        let mut bindings = Bindings::default();
        bindings.bind("ui_activate", Binding::key(Key::Enter));
        let mut state = InputState::default();
        state.set_bindings(bindings).unwrap();
        state.key(Key::Enter, true);
        let mut frame = state.frame(1);
        assert!(from_frame_input(&frame, &UiBindings::default()).activate);
        // The fixed tick consumes the first-frame edge.
        frame.apply_consumption(&mut state);
        state.consume_edges();
        frame.clear_transient();
        let next = state.frame(2);
        assert!(!from_frame_input(&next, &UiBindings::default()).activate);
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;

    /// Ctrl+A pressed and released within one frame still selects all, and
    /// never types an "a"; AltGr (Ctrl+Alt) types.
    #[test]
    fn a_quick_chord_is_a_command_and_not_text() {
        let mut input = InputState::default();
        input.key_event(Some(Key::ControlLeft), KeyState::Pressed, None);
        input.key_event(Some(Key::KeyA), KeyState::Pressed, Some("a"));
        input.key_event(Some(Key::KeyA), KeyState::Released, None);
        input.key_event(Some(Key::ControlLeft), KeyState::Released, None);
        let ui = from_input_state(&input, &UiBindings::default());
        assert!(ui.select_all && !ui.copy);
        assert_eq!(ui.text, "");
        let events = events_from_input_state(&input, &UiBindings::default());
        assert!(!events.iter().any(|e| matches!(e, UiInputEvent::Text(_))));

        let mut input = InputState::default();
        input.key_event(Some(Key::ControlLeft), KeyState::Pressed, None);
        input.key_event(Some(Key::AltRight), KeyState::Pressed, None);
        input.key_event(Some(Key::KeyQ), KeyState::Pressed, Some("@"));
        assert_eq!(from_input_state(&input, &UiBindings::default()).text, "@");
    }

    /// What Ctrl, Cmd or AltGr with `key`, typing `text`, gives as a snapshot
    /// and as an event.
    fn given(held: &[Key], key: Key, text: &str) -> (Vec<UiKey>, String) {
        let mut input = InputState::default();
        for key in held {
            input.key_event(Some(*key), KeyState::Pressed, None);
        }
        input.key_event(Some(key), KeyState::Pressed, Some(text));
        let ui = from_input_state(&input, &UiBindings::default());
        let pairs = [
            (ui.undo, UiKey::Undo),
            (ui.redo, UiKey::Redo),
            (ui.copy, UiKey::Copy),
            (ui.select_all, UiKey::SelectAll),
        ];
        let commands: Vec<UiKey> = pairs.iter().filter(|p| p.0).map(|p| p.1).collect();
        let events = events_from_input_state(&input, &UiBindings::default());
        let keys = events.iter().filter_map(|event| match event {
            UiInputEvent::Key { key, .. } => Some(*key),
            _ => None,
        });
        assert_eq!(keys.collect::<Vec<_>>(), commands);
        (commands, ui.text)
    }

    #[test]
    fn undo_and_redo_follow_the_layout_on_every_platform() {
        for command in [Key::ControlLeft, Key::SuperLeft] {
            let shift = [command, Key::ShiftLeft];
            let undo = |key, text| given(&[command], key, text).0;
            assert_eq!(undo(Key::KeyZ, "z"), [UiKey::Undo]);
            assert_eq!(undo(Key::KeyY, "y"), [UiKey::Redo]);
            assert_eq!(given(&shift, Key::KeyZ, "Z").0, [UiKey::Redo]);
            // German: Y and Z change places.
            assert_eq!(undo(Key::KeyY, "z"), [UiKey::Undo]);
            assert_eq!(undo(Key::KeyZ, "y"), [UiKey::Redo]);
            // French: A is where Q is.
            assert_eq!(undo(Key::KeyQ, "a"), [UiKey::SelectAll]);
            // Russian types no Latin letters.
            assert_eq!(undo(Key::KeyC, "с"), [UiKey::Copy]);
        }
        // Polish: AltGr with C types a letter and copies nothing.
        let alt_gr = [Key::ControlLeft, Key::AltRight];
        assert_eq!(given(&alt_gr, Key::KeyC, "ć"), (vec![], "ć".to_owned()));
    }
}
