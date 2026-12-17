//! Optional `quasar-input` adapter. Games can also build `UiInput` manually.
use crate::{ButtonState, UiInput};
use quasar_input::{FrameInput, InputState, Key, MouseButton};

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
/// Ctrl+X and Ctrl+V become select-all, copy, cut and paste.
pub fn from_frame_input(input: &FrameInput, bindings: &UiBindings) -> UiInput {
    build(
        &|name| input.action(name).pressed,
        &|key| input.pressed(key),
        &|key| input.pressed_or_repeated(key),
        &|button| {
            (
                input.mouse_held(button),
                input.mouse_pressed(button),
                input.mouse_released(button),
            )
        },
        input.modifiers(),
        input.cursor_physical(),
        input.scroll_lines(),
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
        &|button| {
            (
                input.mouse_held(button),
                input.mouse_pressed(button),
                input.mouse_released(button),
            )
        },
        input.modifiers(),
        input.cursor_physical,
        input.scroll_lines,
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

#[allow(clippy::too_many_arguments)]
fn build(
    action: &dyn Fn(&str) -> bool,
    pressed: &dyn Fn(Key) -> bool,
    repeating: &dyn Fn(Key) -> bool,
    mouse: &dyn Fn(MouseButton) -> (bool, bool, bool),
    mods: quasar_input::Modifiers,
    cursor: Option<(f64, f64)>,
    scroll: (f64, f64),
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
    let command = mods.control || mods.super_key;
    UiInput {
        pointer: cursor.map(|(x, y)| crate::Vec2::new(x as f32, y as f32)),
        primary_down: primary.down,
        primary_pressed: primary.pressed,
        primary_released: primary.released,
        scroll: crate::Vec2::new(scroll.0 as f32, scroll.1 as f32),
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
        select_all: command && pressed(Key::KeyA),
        secondary: button(MouseButton::Right),
        middle: button(MouseButton::Middle),
        back: button(MouseButton::Back),
        forward: button(MouseButton::Forward),
        modifiers: modifiers(mods),
        copy: command && pressed(Key::KeyC),
        cut: command && pressed(Key::KeyX),
        paste: command && repeating(Key::KeyV),
        page_up: repeating(Key::PageUp),
        page_down: repeating(Key::PageDown),
    }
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
