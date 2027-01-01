//! Frame-level input snapshot and explicit consumer consumption.
//!
//! `InputState` accumulates native transitions until a simulation tick. A
//! `FrameInput` snapshot is captured once per runner frame. Variable-rate UI
//! and rendering can inspect it even when no fixed tick is due, while fixed
//! simulation ticks see the same edges exactly once.
use crate::files::DraggedFiles;
use crate::{
    ActionState, ActionsMark, Button, DeviceActivity, GamepadAxis, InputDevice, InputEvent,
    InputRead, InputState, Key, Modifiers, MouseButton, most_recent_activity,
};
use std::collections::{HashMap, HashSet};

/// Consumption requests recorded by one or more input consumers.
///
/// The runner applies these to the underlying [`InputState`] after all frame
/// callbacks. Consumed edges are not retried on the next frame. Device positions and held
/// values remain authoritative until a native transition changes them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConsumedInput {
    pub all: bool,
    pub actions: HashSet<String>,
    pub buttons: HashSet<Button>,
    pub text: bool,
    pub pointer: bool,
    pub relative_motion: bool,
    pub scroll: bool,
    /// Every keyboard event, including keys Quasar does not name.
    pub keyboard: bool,
    pub dropped_files: bool,
}

impl ConsumedInput {
    fn clear(&mut self) {
        self.all = false;
        self.actions.clear();
        self.buttons.clear();
        self.text = false;
        self.pointer = false;
        self.relative_motion = false;
        self.scroll = false;
        self.keyboard = false;
        self.dropped_files = false;
    }
}

/// An action's state and the buttons behind it.
#[derive(Clone, Debug, Default)]
struct FrameAction {
    state: ActionState,
    /// The buttons that hold, pressed or released the action in this frame.
    buttons: Vec<Button>,
}

impl FrameAction {
    fn is_active(&self) -> bool {
        self.state.pressed || self.state.released || self.state.value != 0.0
    }
}

/// Deterministic input snapshot for one application frame.
///
/// It owns copies of transient edges, action values and pointer deltas, and a
/// copy of held devices. The copy buffers are reused each frame by the runner;
/// steady-state frames do not allocate when capacity is already sufficient.
#[derive(Clone, Debug, Default)]
pub struct FrameInput {
    frame: u64,
    held: HashSet<Button>,
    pressed: HashSet<Button>,
    released: HashSet<Button>,
    actions: HashMap<String, FrameAction>,
    /// The state that `actions` is a copy of. `None` once it was changed.
    actions_mark: Option<ActionsMark>,
    gamepad_axes: HashMap<GamepadAxis, f32>,
    cursor_physical: Option<(f64, f64)>,
    relative_motion: (f64, f64),
    scroll_lines: (f64, f64),
    scroll_pixels: (f64, f64),
    text: String,
    preedit: String,
    preedit_cursor: usize,
    pub(crate) consumed: ConsumedInput,
    pub(crate) files: DraggedFiles,
    last_device: Option<DeviceActivity>,
    /// The device in use in the previous capture.
    previous_device: Option<InputDevice>,
    events: Vec<InputEvent>,
    repeated: HashSet<Key>,
    modifiers: Modifiers,
}

impl InputRead for FrameInput {
    fn action(&self, name: &str) -> ActionState {
        FrameInput::action(self, name)
    }
    fn held(&self, key: Key) -> bool {
        FrameInput::held(self, key)
    }
    fn pressed(&self, key: Key) -> bool {
        FrameInput::pressed(self, key)
    }
    fn released(&self, key: Key) -> bool {
        FrameInput::released(self, key)
    }
    fn mouse_held(&self, button: MouseButton) -> bool {
        FrameInput::mouse_held(self, button)
    }
    fn mouse_pressed(&self, button: MouseButton) -> bool {
        FrameInput::mouse_pressed(self, button)
    }
    fn mouse_released(&self, button: MouseButton) -> bool {
        FrameInput::mouse_released(self, button)
    }
    fn cursor_physical(&self) -> Option<(f64, f64)> {
        self.cursor_physical
    }
    fn relative_motion(&self) -> (f64, f64) {
        self.relative_motion
    }
}

impl FrameInput {
    /// Captures the pending transitions and current held state.
    pub fn capture(&mut self, state: &InputState, frame: u64) {
        self.frame = frame;
        self.held.clear();
        self.held.extend(state.held.iter().copied());
        self.pressed.clear();
        self.pressed.extend(state.pressed.iter().copied());
        self.released.clear();
        self.released.extend(state.released.iter().copied());
        if self.actions_mark != Some(state.actions_mark) {
            self.capture_actions(state);
        }
        self.gamepad_axes.clear();
        self.gamepad_axes.extend(
            state
                .gamepad_axes
                .iter()
                .map(|(axis, value)| (*axis, *value)),
        );
        self.cursor_physical = state.cursor_physical;
        self.relative_motion = state.relative_motion;
        self.scroll_lines = state.scroll_lines;
        self.scroll_pixels = state.scroll_pixels;
        self.text.clone_from(&state.text);
        self.preedit.clone_from(&state.preedit);
        self.preedit_cursor = state.preedit_cursor;
        self.events.clone_from(&state.events);
        self.repeated.clear();
        self.repeated.extend(state.repeated.iter().copied());
        self.modifiers = state.modifiers();
        self.files.copy_from(state);
        self.consumed.clear();
        self.previous_device = self.last_active_device();
        self.last_device = state.last_activity();
    }

    fn capture_actions(&mut self, state: &InputState) {
        // Update in place so that names are not cloned.
        for (name, value) in &state.actions {
            let action = match self.actions.get_mut(name) {
                Some(action) => action,
                None => self.actions.entry(name.clone()).or_default(),
            };
            action.state = *value;
            action.buttons.clear();
            if action.is_active() {
                let used = |button: &Button| {
                    self.held.contains(button)
                        || self.pressed.contains(button)
                        || self.released.contains(button)
                };
                for binding in state.bindings.actions.get(name).into_iter().flatten() {
                    binding.add_used_buttons(used, &mut action.buttons);
                }
            }
        }
        self.actions
            .retain(|name, _| state.actions.contains_key(name));
        self.actions_mark = Some(state.actions_mark);
    }

    /// [`InputState::last_active_device`] when this frame was captured.
    pub fn last_active_device(&self) -> Option<InputDevice> {
        self.last_device.map(|a| a.device)
    }

    /// [`InputState::last_activity`] when this frame was captured.
    pub fn last_activity(&self) -> Option<DeviceActivity> {
        self.last_device
    }

    /// Whether the active device differs from the previous capture into
    /// this snapshot (true on the first capture that sees a device). Use it
    /// to rebuild prompts only when the player switches devices.
    pub fn active_device_changed(&self) -> bool {
        self.previous_device != self.last_active_device()
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn consumed(&self) -> &ConsumedInput {
        &self.consumed
    }

    pub fn held(&self, key: Key) -> bool {
        self.button_held(Button::Key(key))
    }

    pub fn pressed(&self, key: Key) -> bool {
        self.button_pressed(Button::Key(key))
    }

    pub fn released(&self, key: Key) -> bool {
        self.button_released(Button::Key(key))
    }

    pub fn mouse_held(&self, button: MouseButton) -> bool {
        self.button_held(Button::Mouse(button))
    }

    pub fn mouse_pressed(&self, button: MouseButton) -> bool {
        self.button_pressed(Button::Mouse(button))
    }

    pub fn mouse_released(&self, button: MouseButton) -> bool {
        self.button_released(Button::Mouse(button))
    }

    pub fn button_held(&self, button: Button) -> bool {
        self.held.contains(&button)
    }

    pub fn button_pressed(&self, button: Button) -> bool {
        self.pressed.contains(&button)
    }
    /// See [`InputState::pressed_buttons`].
    pub fn pressed_buttons(&self) -> Vec<Button> {
        let mut buttons: Vec<Button> = self.pressed.iter().copied().collect();
        buttons.sort_by_key(|b| format!("{b:?}"));
        buttons
    }

    pub fn button_released(&self, button: Button) -> bool {
        self.released.contains(&button)
    }

    pub fn action(&self, name: &str) -> ActionState {
        self.actions
            .get(name)
            .map(|action| action.state)
            .unwrap_or_default()
    }

    pub fn gamepad_axis(&self, axis: GamepadAxis) -> f32 {
        self.gamepad_axes.get(&axis).copied().unwrap_or(0.0)
    }

    pub fn cursor_physical(&self) -> Option<(f64, f64)> {
        self.cursor_physical
    }

    pub fn relative_motion(&self) -> (f64, f64) {
        self.relative_motion
    }

    pub fn scroll_lines(&self) -> (f64, f64) {
        self.scroll_lines
    }

    pub fn scroll_pixels(&self) -> (f64, f64) {
        self.scroll_pixels
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    pub fn preedit_cursor(&self) -> usize {
        self.preedit_cursor
    }

    /// Input transitions captured for this frame, in arrival order. The
    /// `consume_*` methods remove the events they cover, so a consumer that
    /// claims the keyboard also hides its key events from later consumers.
    pub fn events(&self) -> &[InputEvent] {
        &self.events
    }

    /// Modifier state when the frame was captured.
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Whether `key` auto-repeated in this frame. Repeats are never press
    /// edges, so bindings ignore them; text editing follows them.
    pub fn repeated(&self, key: Key) -> bool {
        self.repeated.contains(&key)
    }

    /// A fresh press or an auto-repeat of `key`.
    pub fn pressed_or_repeated(&self, key: Key) -> bool {
        self.pressed(key) || self.repeated(key)
    }

    /// Number of presses of `button` in this frame's events, counting
    /// presses that the snapshot merges (a double tap within one frame).
    pub fn press_count(&self, button: Button) -> u32 {
        crate::count_presses(&self.events, button)
    }

    /// Marks one action's edge and value as handled by a consumer.
    pub fn consume_action(&mut self, name: &str) -> bool {
        self.actions_mark = None;
        let found = self
            .actions
            .remove(name)
            .is_some_and(|action| action.is_active());
        if found {
            self.consumed.actions.insert(name.to_owned());
        }
        found
    }

    /// Marks one physical button as fully handled (held, press and release).
    pub fn consume_button(&mut self, button: Button) -> bool {
        let found = self.held.remove(&button)
            | self.pressed.remove(&button)
            | self.released.remove(&button);
        if found {
            self.consumed.buttons.insert(button);
            self.events.retain(|event| !event_is_button(event, button));
            if let Button::Key(key) = button {
                self.repeated.remove(&key);
            }
        }
        found
    }

    pub fn consume_pressed(&mut self, key: Key) -> bool {
        let button = Button::Key(key);
        let found = self.pressed.remove(&button);
        if found {
            self.consumed.buttons.insert(button);
            self.events.retain(|event| !event_is_button(event, button));
        }
        found
    }

    /// Consumes one physical button like [`consume_button`](Self::consume_button),
    /// together with every action that it holds, presses or releases in this
    /// frame.
    pub fn consume_button_and_actions(&mut self, button: Button) -> bool {
        let mut found = self.consume_button(button);
        self.actions_mark = None;
        for (name, action) in &mut self.actions {
            if action.is_active() && action.buttons.contains(&button) {
                action.state = ActionState::default();
                self.consumed.actions.insert(name.clone());
                found = true;
            }
        }
        found
    }

    /// Consumes the keyboard: its keys, their events, and every action that a
    /// key holds, presses or releases in this frame. Actions that only the
    /// mouse or a gamepad drives stay.
    pub fn consume_keyboard(&mut self) -> bool {
        let mut found = false;
        self.actions_mark = None;
        let keys: Vec<Button> = self
            .held
            .iter()
            .chain(self.pressed.iter())
            .chain(self.released.iter())
            .copied()
            .filter(|button| matches!(button, Button::Key(_)))
            .collect();
        for button in keys {
            found |= self.consume_button(button);
        }
        for (name, action) in &mut self.actions {
            let by_key = (action.buttons.iter()).any(|button| matches!(button, Button::Key(_)));
            if by_key && action.is_active() {
                action.state = ActionState::default();
                self.consumed.actions.insert(name.clone());
                found = true;
            }
        }
        let before = self.events.len();
        self.events
            .retain(|event| !matches!(event, InputEvent::Key { .. }));
        found |= self.events.len() != before || !self.repeated.is_empty();
        self.repeated.clear();
        if found {
            self.consumed.keyboard = true;
        }
        found
    }

    /// Consumes mouse buttons and pointer position for UI/render-only handling.
    pub fn consume_pointer(&mut self) -> bool {
        let mut found = self.cursor_physical.take().is_some();
        let mouse: Vec<Button> = self
            .held
            .iter()
            .chain(self.pressed.iter())
            .chain(self.released.iter())
            .copied()
            .filter(|button| matches!(button, Button::Mouse(_)))
            .collect();
        for button in mouse {
            found |= self.consume_button(button);
        }
        let before = self.events.len();
        self.events.retain(|event| !event.is_pointer());
        found |= self.events.len() != before;
        if found {
            self.consumed.pointer = true;
        }
        found
    }

    pub fn consume_text(&mut self) -> bool {
        let found = !self.text.is_empty();
        if found {
            self.text.clear();
            self.consumed.text = true;
            strip_text(&mut self.events);
        }
        found
    }

    pub fn consume_relative_motion(&mut self) -> bool {
        let found = self.relative_motion != (0.0, 0.0);
        if found {
            self.relative_motion = (0.0, 0.0);
            self.consumed.relative_motion = true;
        }
        found
    }

    /// Consumes scrolling in lines and pixels, and its events: also those
    /// that go back and forth, which add up to nothing.
    pub fn consume_scroll(&mut self) -> bool {
        let scrolls = |event: &InputEvent| matches!(event, InputEvent::Scroll { .. });
        let found = self.scroll_lines != (0.0, 0.0)
            || self.scroll_pixels != (0.0, 0.0)
            || self.events.iter().any(scrolls);
        if found {
            self.scroll_lines = (0.0, 0.0);
            self.scroll_pixels = (0.0, 0.0);
            self.consumed.scroll = true;
            self.events.retain(|event| !scrolls(event));
        }
        found
    }

    /// Consumes all currently visible input. Intended for modal UI or a fully
    /// paused gameplay state.
    pub fn consume_all(&mut self) {
        self.consumed.all = true;
        self.actions_mark = None;
        self.held.clear();
        self.pressed.clear();
        self.released.clear();
        self.actions.clear();
        self.gamepad_axes.clear();
        self.relative_motion = (0.0, 0.0);
        self.scroll_lines = (0.0, 0.0);
        self.scroll_pixels = (0.0, 0.0);
        self.text.clear();
        self.preedit.clear();
        self.preedit_cursor = 0;
        self.cursor_physical = None;
        self.events.clear();
        self.repeated.clear();
        self.files.clear();
    }

    /// Clears transient edges after the first fixed tick, retaining held values
    /// for subsequent ticks in the same frame.
    pub fn clear_transient(&mut self) {
        self.pressed.clear();
        self.released.clear();
        if self.actions_mark.is_none_or(|mark| mark.edges) {
            self.actions_mark = None;
            for action in self.actions.values_mut() {
                action.state.pressed = false;
                action.state.released = false;
                action.buttons.retain(|button| self.held.contains(button));
            }
        }
        self.relative_motion = (0.0, 0.0);
        self.scroll_lines = (0.0, 0.0);
        self.scroll_pixels = (0.0, 0.0);
        self.text.clear();
        self.events.clear();
        self.repeated.clear();
        self.files.clear_dropped();
        self.consumed.clear();
    }

    /// Whether this frame holds anything that lasts one frame: a press,
    /// release, repeat, text, scrolling, mouse motion, dropped files or event.
    pub fn has_transient(&self) -> bool {
        !self.pressed.is_empty()
            || !self.released.is_empty()
            || !self.repeated.is_empty()
            || !self.events.is_empty()
            || !self.text.is_empty()
            || self.files.has_dropped()
            || self.relative_motion != (0.0, 0.0)
            || self.scroll_lines != (0.0, 0.0)
            || self.scroll_pixels != (0.0, 0.0)
            || self
                .actions
                .values()
                .any(|a| a.state.pressed || a.state.released)
    }

    /// Adds what lasted one frame in the earlier frame `earlier`: its
    /// presses, releases, repeats, text, scrolling, motion, dropped files and
    /// events, ahead
    /// of this frame's own. Held values stay this frame's.
    pub fn prepend_transient(&mut self, earlier: &Self) {
        if earlier.actions_mark.is_none_or(|mark| mark.edges) {
            self.actions_mark = None;
        }
        self.pressed.extend(earlier.pressed.iter().copied());
        self.released.extend(earlier.released.iter().copied());
        self.repeated.extend(earlier.repeated.iter().copied());
        for (name, action) in &earlier.actions {
            if action.state.pressed || action.state.released {
                let current = self.actions.entry(name.clone()).or_default();
                current.state.pressed |= action.state.pressed;
                current.state.released |= action.state.released;
                current.buttons.extend_from_slice(&action.buttons);
            }
        }
        self.relative_motion.0 += earlier.relative_motion.0;
        self.relative_motion.1 += earlier.relative_motion.1;
        self.scroll_lines.0 += earlier.scroll_lines.0;
        self.scroll_lines.1 += earlier.scroll_lines.1;
        self.scroll_pixels.0 += earlier.scroll_pixels.0;
        self.scroll_pixels.1 += earlier.scroll_pixels.1;
        self.text.insert_str(0, &earlier.text);
        self.files.prepend_dropped(&earlier.files);
        self.events.splice(0..0, earlier.events.iter().cloned());
        let excess = self
            .events
            .len()
            .saturating_sub(crate::event::MAX_PENDING_EVENTS);
        self.events.drain(..excess);
    }

    /// Adds another source of the same frame's input, such as scripted
    /// input on top of the window's: held buttons and edges of both, the
    /// larger action and axis values, `other`'s pointer when it has one, and
    /// the device used last.
    pub fn merge(&mut self, other: &Self) {
        self.prepend_transient(other);
        self.actions_mark = None;
        self.held.extend(other.held.iter().copied());
        for (name, action) in &other.actions {
            let current = self.actions.entry(name.clone()).or_default();
            if action.state.value.abs() > current.state.value.abs() {
                current.state.value = action.state.value;
            }
            current.buttons.extend_from_slice(&action.buttons);
        }
        for (axis, value) in &other.gamepad_axes {
            let current = self.gamepad_axes.entry(*axis).or_default();
            if value.abs() > current.abs() {
                *current = *value;
            }
        }
        if other.cursor_physical.is_some() {
            self.cursor_physical = other.cursor_physical;
        }
        if !other.preedit.is_empty() {
            self.preedit.clone_from(&other.preedit);
            self.preedit_cursor = other.preedit_cursor;
        }
        self.modifiers = self.modifiers | other.modifiers;
        self.files.merge_hovered(&other.files);
        self.last_device = most_recent_activity([self.last_device, other.last_device]);
    }

    /// Consumes here everything a consumer took from `other`, a copy of this
    /// frame that was handed out separately.
    pub fn consume_as(&mut self, other: &Self) {
        let consumed = &other.consumed;
        if consumed.all {
            self.consume_all();
            return;
        }
        for name in &consumed.actions {
            self.consume_action(name);
        }
        for button in &consumed.buttons {
            self.consume_button(*button);
        }
        if consumed.keyboard {
            self.consume_keyboard();
        }
        if consumed.pointer {
            self.consume_pointer();
        }
        if consumed.text {
            self.consume_text();
        }
        if consumed.relative_motion {
            self.consume_relative_motion();
        }
        if consumed.scroll {
            self.consume_scroll();
        }
        if consumed.dropped_files {
            self.take_dropped_files();
        }
    }

    pub fn apply_consumption(&self, state: &mut InputState) {
        if self.consumed.all {
            state.consume_edges();
            return;
        }
        for action in &self.consumed.actions {
            if let Some(current) = state.actions.get_mut(action) {
                current.pressed = false;
                current.released = false;
                state.actions_mark = ActionsMark::new(true);
            }
        }
        for button in &self.consumed.buttons {
            state.pressed.remove(button);
            state.released.remove(button);
            state
                .events
                .retain(|event| !event_is_button(event, *button));
            if let Button::Key(key) = button {
                state.repeated.remove(key);
            }
        }
        if self.consumed.pointer {
            state.events.retain(|event| !event.is_pointer());
        }
        if self.consumed.keyboard {
            state
                .events
                .retain(|event| !matches!(event, InputEvent::Key { .. }));
            state.repeated.clear();
        }
        if self.consumed.text {
            state.text.clear();
            strip_text(&mut state.events);
        }
        if self.consumed.scroll {
            state
                .events
                .retain(|event| !matches!(event, InputEvent::Scroll { .. }));
        }
        if self.consumed.dropped_files {
            state.files.clear_dropped();
        }
        if self.consumed.relative_motion {
            state.relative_motion = (0.0, 0.0);
        }
        if self.consumed.scroll {
            state.scroll_lines = (0.0, 0.0);
            state.scroll_pixels = (0.0, 0.0);
        }
    }
}

fn event_is_button(event: &InputEvent, button: Button) -> bool {
    match (event, button) {
        (InputEvent::Key { key: Some(key), .. }, Button::Key(wanted)) => *key == wanted,
        (InputEvent::MouseButton { button, .. }, Button::Mouse(wanted)) => *button == wanted,
        _ => false,
    }
}

/// Drops committed text: IME commits go, key events keep their transition.
fn strip_text(events: &mut Vec<InputEvent>) {
    events.retain(|event| !matches!(event, InputEvent::Text(_)));
    for event in events {
        if let InputEvent::Key { text, .. } = event {
            *text = None;
        }
    }
}
