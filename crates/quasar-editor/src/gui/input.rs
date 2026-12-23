//! What the window's keys and pointer mean, and what it gives back.
use super::*;

/// The rectangle at `at` of `size` pixels, in units of `zoom` pixels.
pub(crate) fn units(at: (f32, f32), size: (u32, u32), zoom: f32) -> quasar_ui::Rect {
    quasar_ui::Rect::new(
        at.0 / zoom,
        at.1 / zoom,
        size.0 as f32 / zoom,
        size.1 as f32 / zoom,
    )
}

/// This frame's input for a window drawn at `zoom`.
pub(crate) fn window_input(input: &quasar_input::FrameInput, zoom: f32) -> quasar_ui::UiInput {
    let mut input = from_frame_input(input, &UiBindings::default());
    input.pointer = input
        .pointer
        .map(|p| quasar_ui::Vec2::new(p.x / zoom, p.y / zoom));
    input
}

/// What the person did this frame, for the game running in the viewport at
/// `view` (window pixels): the game's window is the viewport, so the
/// pointer is relative to its corner and clicks elsewhere are left out. The
/// editor keeps F1 and its play keys, F5 to F8.
pub fn play_commands(
    input: &quasar_input::FrameInput,
    view: quasar_ui::Rect,
) -> Vec<quasar_input::InputCommand> {
    use quasar_input::{InputCommand as C, InputEvent as E, KeyState};
    let kept = |key: Key| matches!(key, Key::F1 | Key::F5 | Key::F6 | Key::F7 | Key::F8);
    let inside = |(x, y): (f64, f64)| view.contains(quasar_ui::Vec2::new(x as f32, y as f32));
    let local = |(x, y): (f64, f64)| (x - f64::from(view.x), y - f64::from(view.y));
    let mut out = Vec::new();
    let (mut moved, mut button_down) = (false, false);
    for event in input.events() {
        match event {
            E::Key {
                key, state, text, ..
            } => {
                if key.is_some_and(kept) {
                    continue;
                }
                if let Some(key) = key {
                    out.push(match state {
                        KeyState::Pressed => C::Press(*key),
                        KeyState::Repeat => C::Repeat(*key),
                        KeyState::Released => C::Release(*key),
                    });
                }
                out.extend(text.clone().map(C::Text));
            }
            E::Text(text) => out.push(C::Text(text.clone())),
            E::MouseButton {
                button,
                pressed,
                position,
                ..
            } => {
                let at = position.or(input.cursor_physical());
                if !pressed {
                    out.push(C::MouseUp(*button));
                } else if at.is_some_and(inside) {
                    button_down = true;
                    let (x, y) = local(at.expect("checked"));
                    out.push(C::Cursor(x, y));
                    out.push(C::MouseDown(*button));
                }
            }
            E::Scroll { lines, pixels, .. } if input.cursor_physical().is_some_and(inside) => {
                // About 16 pixels to a line, for touchpads.
                out.push(C::Scroll(
                    lines.0 + pixels.0 / 16.0,
                    lines.1 + pixels.1 / 16.0,
                ));
            }
            E::CursorMoved { .. } | E::CursorLeft => moved = true,
            _ => {}
        }
    }
    // The pointer keeps moving outside while a button is held (a drag).
    let dragging = button_down
        || [
            quasar_input::MouseButton::Left,
            quasar_input::MouseButton::Right,
            quasar_input::MouseButton::Middle,
        ]
        .into_iter()
        .any(|b| input.mouse_held(b));
    match input.cursor_physical() {
        // Left alone, so an agent that plays along can point too.
        _ if !moved => {}
        Some(at) if inside(at) || dragging => {
            let (x, y) = local(at);
            out.push(C::Cursor(x, y));
        }
        _ => out.push(C::CursorLeave),
    }
    let motion = input.relative_motion();
    if motion != (0.0, 0.0) {
        out.push(C::Motion(motion.0, motion.1));
    }
    out
}

/// The keys that fly the viewport's camera: W, A, S and D or the arrows, E
/// and Q for up and down, and Shift to go faster.
pub(super) fn fly_keys(input: &quasar_input::FrameInput) -> crate::workbench::FlyKeys {
    static KEYS: std::sync::OnceLock<BTreeMap<&str, Key>> = std::sync::OnceLock::new();
    let keys = KEYS.get_or_init(|| {
        [
            "KeyW",
            "KeyA",
            "KeyS",
            "KeyD",
            "KeyE",
            "KeyQ",
            "ArrowUp",
            "ArrowLeft",
            "ArrowDown",
            "ArrowRight",
            "ShiftLeft",
            "ShiftRight",
        ]
        .into_iter()
        .filter_map(|name| Some((name, Key::from_name(name)?)))
        .collect()
    });
    let down = |names: &[&str]| {
        let mut held = names.iter().filter_map(|name| keys.get(name));
        held.any(|key| input.held(*key))
    };
    let between =
        |more: &[&str], less: &[&str]| f32::from(i8::from(down(more)) - i8::from(down(less)));
    crate::workbench::FlyKeys {
        right: between(&["KeyD", "ArrowRight"], &["KeyA", "ArrowLeft"]),
        up: between(&["KeyE"], &["KeyQ"]),
        forward: between(&["KeyW", "ArrowUp"], &["KeyS", "ArrowDown"]),
        fast: down(&["ShiftLeft", "ShiftRight"]),
    }
}

/// Keyboard chords for [`Workbench::shortcut`] pressed this frame, as
/// [`crate::workbench::normalize_chord`] writes them (`ctrl+alt+shift+k`).
pub(super) fn chords(input: &quasar_input::FrameInput) -> Vec<String> {
    use quasar_input::{InputEvent, KeyState};
    let keys = crate::workbench::shortcuts::chord_keys();
    // The modifiers each key was pressed with: on a slow frame both may be
    // up again by now.
    input
        .events()
        .iter()
        .filter_map(|event| {
            let InputEvent::Key {
                key: Some(key),
                state: KeyState::Pressed,
                modifiers: m,
                ..
            } = event
            else {
                return None;
            };
            let (_, name) = keys.iter().find(|(k, _)| k == key)?;
            let mut chord = String::new();
            if m.control || m.super_key {
                chord.push_str("ctrl+");
            }
            if m.alt {
                chord.push_str("alt+");
            }
            if m.shift {
                chord.push_str("shift+");
            }
            chord.push_str(name);
            Some(chord)
        })
        .collect()
}

/// The window's pointer shape for a UI's cursor hint.
pub fn cursor_shape(hint: quasar_ui::CursorHint) -> quasar_window::CursorShape {
    use quasar_ui::CursorHint as H;
    use quasar_window::CursorShape as S;
    match hint {
        H::Default => S::Default,
        H::Pointer => S::Pointer,
        H::Text => S::Text,
        H::ResizeHorizontal => S::ResizeHorizontal,
        H::ResizeVertical => S::ResizeVertical,
        H::Move => S::Move,
        H::Grab => S::Grab,
        H::Grabbing => S::Grabbing,
        H::Crosshair => S::Crosshair,
        H::NotAllowed => S::NotAllowed,
        H::Progress => S::Progress,
    }
}

/// The system clipboard (in process when there is none), shared by the
/// workbench's text fields and the code panels.
pub(crate) fn system_clipboard() -> crate::code_panel::SharedClipboard {
    let system = std::sync::Arc::new(std::sync::Mutex::new(quasar_window::Clipboard::new()));
    let (get, set) = (system.clone(), system);
    std::sync::Arc::new(std::sync::Mutex::new(Box::new(
        quasar_ui::FnClipboard::new(
            move || get.lock().ok()?.get_text(),
            move |text: String| {
                if let Ok(mut c) = set.lock() {
                    c.set_text(text);
                }
            },
        ),
    )))
}
