//! Portable device state and named action mapping. No window or graphics dependencies.
//! Feed physical button changes from any backend (or a script), then read named
//! action values/edges. In a lower-level loop, consume edges after a simulation
//! tick, not after rendering. Under `quasar-app`, a [`FrameInput`] snapshot is
//! captured once per frame and shared by variable-rate and fixed-phase callbacks;
//! consumers explicitly claim actions/buttons/text/pointer with its `consume_*`
//! methods. Implementations of [`InputRead`] can be used by game code that works
//! with either [`InputState`] or [`FrameInput`].
//!
//! Controller types, player routing and the pure [`GamepadHub`] event path are
//! always available. Enable the optional `gilrs` feature for the native
//! `GilrsGamepads` adapter; without it the core remains free of platform device
//! libraries and accepts synthetic [`GamepadEvent`] values.
mod bindings;
mod command;
mod device;
mod event;
mod files;
mod frame;
mod gamepad;
mod key;
mod shortcut;
pub use bindings::{Binding, BindingConflict, BindingError, Bindings};
pub use command::{InputCommand, InputCommandError};
pub use device::{
    DeviceActivity, DeviceFamily, InputDevice, most_recent_activity, most_recent_device,
};
pub use event::{InputEvent, KeyLayout, KeyState, MAX_PENDING_EVENTS, Modifiers};
pub use files::FileDrop;
pub use frame::{ConsumedInput, FrameInput};
#[cfg(feature = "gilrs")]
pub use gamepad::GilrsGamepads;
pub use gamepad::{
    AxisCalibration, GamepadAxis, GamepadButton, GamepadConfig, GamepadError, GamepadEvent,
    GamepadEventKind, GamepadFingerprint, GamepadHub, GamepadId, GamepadInfo, GamepadPreferences,
    GamepadSet, GamepadState, PlayerGamepadPreference, PlayerId, PlayerInput, StickConfig,
    TriggerConfig, Vibration,
};
pub use key::Key;
use serde::{Deserialize, Serialize};
pub use shortcut::{Shortcut, ShortcutError};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Read-only input view shared by [`InputState`] and [`FrameInput`].
///
/// Game code can accept this trait without caring whether it is executing in a
/// lower-level loop or under the runner's frame/tick scheduler.
pub trait InputRead {
    fn action(&self, name: &str) -> ActionState;
    fn held(&self, key: Key) -> bool;
    fn pressed(&self, key: Key) -> bool;
    fn released(&self, key: Key) -> bool;
    fn mouse_held(&self, button: MouseButton) -> bool;
    fn mouse_pressed(&self, button: MouseButton) -> bool;
    fn mouse_released(&self, button: MouseButton) -> bool;
    fn cursor_physical(&self) -> Option<(f64, f64)>;
    fn relative_motion(&self) -> (f64, f64);
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    Other(u16),
}
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum Button {
    Key(Key),
    Mouse(MouseButton),
    Gamepad(GamepadButton),
}

impl Button {
    /// A gamepad button on the player owned by this [`InputState`].
    ///
    /// There is intentionally no device id here: assign a device to a
    /// [`PlayerInput`]/[`GamepadHub`] and keep one input state per player.
    pub const fn gamepad(button: GamepadButton) -> Self {
        Self::Gamepad(button)
    }
}

/// Edges are accumulated across native events, even for a press/release between ticks.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ActionState {
    pub value: f32,
    pub pressed: bool,
    pub released: bool,
}
impl ActionState {
    pub fn held(self) -> bool {
        self.value != 0.0
    }
}

#[derive(Debug, Default)]
pub struct InputState {
    held: HashSet<Button>,
    pressed: HashSet<Button>,
    released: HashSet<Button>,
    bindings: Bindings,
    gamepad_axes: HashMap<GamepadAxis, f32>,
    actions: HashMap<String, ActionState>,
    /// What [`FrameInput`] needs to know about them.
    actions_mark: ActionsMark,
    pub cursor_physical: Option<(f64, f64)>,
    pub relative_motion: (f64, f64),
    pub scroll_lines: (f64, f64),
    pub scroll_pixels: (f64, f64),
    /// Text from the backend, separate from physical keyboard bindings.
    pub text: String,
    /// Uncommitted IME composition text.
    pub preedit: String,
    /// Cursor position within `preedit`, in character indices.
    pub preedit_cursor: usize,
    last_device: Option<DeviceActivity>,
    /// Transitions since the last `consume_edges`, in arrival order.
    events: Vec<InputEvent>,
    /// Keys that auto-repeated since the last `consume_edges`.
    repeated: HashSet<Key>,
    /// Modifier state last reported by the platform.
    platform_modifiers: Modifiers,
    /// Layout names learned from the native keymap and from typed keys.
    layout: KeyLayout,
    files: files::DraggedFiles,
}

/// Processed stick/trigger magnitude that counts as deliberate gamepad use
/// for [`InputState::last_active_device`]; smaller values are treated as
/// drift that should not flip prompts away from the keyboard.
pub const ACTIVE_AXIS_THRESHOLD: f32 = 0.5;

/// One state of the actions of an [`InputState`]. Two marks are equal only if
/// nothing changed in between, so that frames without input copy nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ActionsMark {
    /// Unique in the program; 0 while there are no actions yet.
    number: u64,
    /// There may be presses and releases.
    edges: bool,
}

impl ActionsMark {
    fn new(edges: bool) -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self {
            number: LAST.fetch_add(1, Ordering::Relaxed) + 1,
            edges,
        }
    }
}

impl InputRead for InputState {
    fn action(&self, name: &str) -> ActionState {
        InputState::action(self, name)
    }
    fn held(&self, key: Key) -> bool {
        InputState::held(self, key)
    }
    fn pressed(&self, key: Key) -> bool {
        InputState::pressed(self, key)
    }
    fn released(&self, key: Key) -> bool {
        InputState::released(self, key)
    }
    fn mouse_held(&self, button: MouseButton) -> bool {
        InputState::mouse_held(self, button)
    }
    fn mouse_pressed(&self, button: MouseButton) -> bool {
        InputState::mouse_pressed(self, button)
    }
    fn mouse_released(&self, button: MouseButton) -> bool {
        InputState::mouse_released(self, button)
    }
    fn cursor_physical(&self) -> Option<(f64, f64)> {
        self.cursor_physical
    }
    fn relative_motion(&self) -> (f64, f64) {
        self.relative_motion
    }
}

impl InputState {
    /// Replaces all bindings after validation. Held devices initialize action
    /// values without generating spurious presses; pending edges are discarded.
    pub fn set_bindings(&mut self, bindings: Bindings) -> Result<(), BindingError> {
        bindings.validate()?;
        self.actions = bindings
            .values(&self.held, &self.gamepad_axes)
            .map(|(name, value)| {
                (
                    name.to_owned(),
                    ActionState {
                        value,
                        ..Default::default()
                    },
                )
            })
            .collect();
        // A rebind is a configuration boundary: stale raw edges from the old
        // binding set must not surface through raw button queries later.
        self.pressed.clear();
        self.released.clear();
        self.bindings = bindings;
        self.actions_mark = ActionsMark::new(false);
        Ok(())
    }
    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }
    /// Unknown/disabled actions return neutral state.
    pub fn action(&self, name: &str) -> ActionState {
        self.actions.get(name).copied().unwrap_or_default()
    }
    /// Consume a single action's press for immediate UI/desktop commands, without
    /// clearing simulation actions or the raw device edges.
    pub fn take_pressed(&mut self, name: &str) -> bool {
        let state = self.actions.get_mut(name);
        let pressed = state.is_some_and(|state| std::mem::take(&mut state.pressed));
        if pressed {
            self.actions_mark = ActionsMark::new(true);
        }
        pressed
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
    /// Buttons pressed since the edges were last consumed, in a stable
    /// order (for rebind capture).
    pub fn pressed_buttons(&self) -> Vec<Button> {
        let mut buttons: Vec<Button> = self.pressed.iter().copied().collect();
        buttons.sort_by_key(|b| format!("{b:?}"));
        buttons
    }
    pub fn button_released(&self, button: Button) -> bool {
        self.released.contains(&button)
    }
    /// The device that produced the latest press, deliberate stick/trigger
    /// movement ([`ACTIVE_AXIS_THRESHOLD`]) or reported pointer activity
    /// ([`Self::note_device`]). `None` until the first such input. Releases
    /// do not change it, and focus loss keeps the last value.
    pub fn last_active_device(&self) -> Option<InputDevice> {
        self.last_device.map(|a| a.device)
    }
    /// [`Self::last_active_device`] with its recency stamp, comparable with
    /// other input states through [`most_recent_device`].
    pub fn last_activity(&self) -> Option<DeviceActivity> {
        self.last_device
    }
    /// Records activity that is not a button or axis, such as pointer motion
    /// or scrolling. Native adapters call this; games may call it too.
    pub fn note_device(&mut self, device: InputDevice) {
        self.last_device = Some(DeviceActivity::now(device));
    }
    /// Presses or releases a physical key. A state change is also recorded
    /// as an [`InputEvent::Key`]; a press of a key that is already held is
    /// ignored, as with [`Self::button`].
    pub fn key(&mut self, key: Key, down: bool) {
        self.key_event(
            Some(key),
            if down {
                KeyState::Pressed
            } else {
                KeyState::Released
            },
            None,
        );
    }

    /// Applies one keyboard event with its text, as a native adapter does.
    ///
    /// * `Pressed`/`Released` change the held state and create edges like
    ///   [`Self::key`]. A `Pressed` for a key that is already held (a lost
    ///   release, or a backend that does not flag repeats) is recorded as a
    ///   repeat instead.
    /// * `Repeat` never creates a press edge or action edge, so gameplay
    ///   ignores it; it marks [`Self::repeated`] for text editing.
    /// * `text` from a press or repeat is appended to [`Self::text`], unless
    ///   Ctrl or Cmd is held without Alt: Ctrl+A is a command, not an "a".
    ///   (Ctrl+Alt is AltGr, which types.) The event keeps the text.
    ///
    /// `key` is `None` for keys Quasar does not name; their text and event
    /// are still recorded.
    pub fn key_event(&mut self, key: Option<Key>, state: KeyState, text: Option<&str>) {
        let mut state = state;
        if let Some(key) = key {
            match state {
                KeyState::Pressed => {
                    if self.held.contains(&Button::Key(key)) {
                        state = KeyState::Repeat;
                    } else {
                        self.button(Button::Key(key), true);
                    }
                }
                KeyState::Released => {
                    if !self.held.contains(&Button::Key(key)) {
                        return;
                    }
                    self.button(Button::Key(key), false);
                }
                KeyState::Repeat => {}
            }
            if state == KeyState::Repeat {
                self.repeated.insert(key);
            }
        }
        let text = text.filter(|text| !text.is_empty() && state != KeyState::Released);
        let modifiers = self.modifiers();
        if let Some(text) = text
            && !modifiers.is_command()
        {
            self.text.push_str(text);
        }
        event::push_bounded(
            &mut self.events,
            InputEvent::Key {
                key,
                state,
                text: text.map(str::to_owned),
                modifiers,
            },
        );
    }

    /// Presses or releases a mouse button; a state change is also recorded
    /// as an [`InputEvent::MouseButton`] at the current cursor position.
    pub fn mouse_button(&mut self, button: MouseButton, down: bool) {
        if self.held.contains(&Button::Mouse(button)) == down {
            return;
        }
        self.button(Button::Mouse(button), down);
        let modifiers = self.modifiers();
        event::push_bounded(
            &mut self.events,
            InputEvent::MouseButton {
                button,
                pressed: down,
                position: self.cursor_physical,
                modifiers,
            },
        );
    }

    /// Moves the cursor to a physical window position and records it.
    pub fn cursor_moved(&mut self, x: f64, y: f64) {
        let position = Some((x, y));
        // Only real movement counts as keyboard/mouse activity, so a
        // synthetic event at the same spot does not flip prompts.
        if self.cursor_physical.is_some() && self.cursor_physical != position {
            self.note_device(InputDevice::KeyboardMouse);
        }
        if self.cursor_physical != position {
            event::push_bounded(&mut self.events, InputEvent::CursorMoved { x, y });
        }
        self.cursor_physical = position;
    }

    /// The cursor left the window.
    pub fn cursor_left(&mut self) {
        if self.cursor_physical.take().is_some() {
            event::push_bounded(&mut self.events, InputEvent::CursorLeft);
        }
    }

    /// Accumulates wheel scrolling in lines and/or pixels and records it.
    pub fn scroll(&mut self, lines: (f64, f64), pixels: (f64, f64)) {
        self.note_device(InputDevice::KeyboardMouse);
        self.scroll_lines.0 += lines.0;
        self.scroll_lines.1 += lines.1;
        self.scroll_pixels.0 += pixels.0;
        self.scroll_pixels.1 += pixels.1;
        let modifiers = self.modifiers();
        event::push_bounded(
            &mut self.events,
            InputEvent::Scroll {
                lines,
                pixels,
                modifiers,
            },
        );
    }

    /// Commits IME text: appends it to [`Self::text`], clears the preedit
    /// and records an [`InputEvent::Text`].
    pub fn commit_text(&mut self, text: &str) {
        self.text.push_str(text);
        self.preedit.clear();
        self.preedit_cursor = 0;
        if !text.is_empty() {
            event::push_bounded(&mut self.events, InputEvent::Text(text.to_owned()));
        }
    }

    /// Replaces the IME composition text (cursor in characters).
    pub fn set_preedit(&mut self, text: &str, cursor: usize) {
        self.preedit.clear();
        self.preedit.push_str(text);
        self.preedit_cursor = cursor.min(text.chars().count());
        event::push_bounded(
            &mut self.events,
            InputEvent::Preedit {
                text: text.to_owned(),
                cursor: self.preedit_cursor,
            },
        );
    }

    /// Records a focus change. Losing focus also releases every held key
    /// and button through [`Self::release_all`].
    pub fn focus_changed(&mut self, focused: bool) {
        event::push_bounded(&mut self.events, InputEvent::Focus(focused));
        if !focused {
            self.release_all();
        }
    }

    /// Stores the modifier state reported by the platform.
    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        if self.platform_modifiers != modifiers {
            self.platform_modifiers = modifiers;
            event::push_bounded(&mut self.events, InputEvent::Modifiers(modifiers));
        }
    }

    /// Active modifiers: the platform's report combined with held modifier
    /// keys.
    pub fn modifiers(&self) -> Modifiers {
        self.held
            .iter()
            .fold(self.platform_modifiers, |mods, button| match button {
                Button::Key(key) => mods | Modifiers::of_key(*key),
                _ => mods,
            })
    }

    /// Appends an event without changing any state. Replays and custom
    /// backends that apply state themselves can use it to keep the ordered
    /// stream complete.
    pub fn push_event(&mut self, event: InputEvent) {
        event::push_bounded(&mut self.events, event);
    }

    /// Transitions since the edges were last consumed, in arrival order.
    pub fn events(&self) -> &[InputEvent] {
        &self.events
    }

    /// Whether `key` auto-repeated since the edges were last consumed.
    pub fn repeated(&self, key: Key) -> bool {
        self.repeated.contains(&key)
    }

    /// A fresh press or an auto-repeat: what text editing keys follow.
    pub fn pressed_or_repeated(&self, key: Key) -> bool {
        self.pressed(key) || self.repeated(key)
    }

    /// How many times `button` was pressed since the edges were last
    /// consumed (repeats excluded). Counts presses that a snapshot would
    /// merge, such as a double tap within one frame.
    pub fn press_count(&self, button: Button) -> u32 {
        count_presses(&self.events, button)
    }

    /// Layout names for key prompts, see [`Key::display_name_for_layout`].
    pub fn key_layout(&self) -> &KeyLayout {
        &self.layout
    }

    pub fn key_layout_mut(&mut self) -> &mut KeyLayout {
        &mut self.layout
    }
    pub fn gamepad_button(&mut self, button: GamepadButton, down: bool) {
        self.button(Button::Gamepad(button), down);
    }
    /// Updates one processed analog value. Sticks are normally fed as a pair with
    /// [`Self::gamepad_axes`] so a diagonal transition produces one action update.
    pub fn gamepad_axis(&mut self, axis: GamepadAxis, value: f32) {
        self.gamepad_axes([(axis, value)]);
    }
    /// Atomically updates several processed analog values and then evaluates actions.
    pub fn gamepad_axes(&mut self, values: impl IntoIterator<Item = (GamepadAxis, f32)>) {
        let mut changed = false;
        for (axis, value) in values {
            let value = if value.is_finite() {
                value.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            if self
                .gamepad_axes
                .get(&axis)
                .is_none_or(|current| (*current - value).abs() > f32::EPSILON)
            {
                changed = true;
                if value.abs() >= ACTIVE_AXIS_THRESHOLD {
                    self.last_device = Some(DeviceActivity::now(InputDevice::Gamepad));
                }
                if value == 0.0 {
                    self.gamepad_axes.remove(&axis);
                } else {
                    self.gamepad_axes.insert(axis, value);
                }
            }
        }
        if changed {
            self.update_actions();
        }
    }
    pub fn gamepad_axis_value(&self, axis: GamepadAxis) -> f32 {
        self.gamepad_axes.get(&axis).copied().unwrap_or(0.0)
    }
    /// Releases every gamepad button/axis in this state while leaving keyboard and
    /// mouse state intact. Used when a controller disconnects or is reassigned.
    pub fn release_gamepad(&mut self) {
        let buttons: Vec<Button> = self
            .held
            .iter()
            .copied()
            .filter(|button| matches!(button, Button::Gamepad(_)))
            .collect();
        for button in buttons {
            self.held.remove(&button);
            self.released.insert(button);
        }
        self.gamepad_axes.clear();
        self.update_actions();
    }
    /// Repeated down/up events do not create new edges. Actions are evaluated on
    /// every actual change so chords, alternate bindings, and short taps retain
    /// their true transitions until the consumer advances.
    pub fn button(&mut self, button: Button, down: bool) {
        let changed = if down {
            if self.held.insert(button) {
                self.pressed.insert(button);
                self.last_device = Some(DeviceActivity::now(button.device()));
                true
            } else {
                false
            }
        } else if self.held.remove(&button) {
            self.released.insert(button);
            true
        } else {
            false
        };
        if changed {
            self.update_actions();
        }
    }
    fn update_actions(&mut self) {
        self.actions_mark = ActionsMark::new(true);
        for (name, value) in self.bindings.values(&self.held, &self.gamepad_axes) {
            let state = self
                .actions
                .get_mut(name)
                .expect("bindings and action states are installed together");
            state.pressed |= state.value == 0.0 && value != 0.0;
            state.released |= state.value != 0.0 && value == 0.0;
            state.value = value;
        }
    }
    /// Cancels pending presses and clears devices on focus loss. Releases remain
    /// observable, while stale commands cannot fire after focus returns.
    pub fn release_all(&mut self) {
        let mut held: Vec<Button> = self.held.iter().copied().collect();
        held.sort_by_key(|b| format!("{b:?}"));
        for button in held {
            let event = match button {
                Button::Key(key) => InputEvent::Key {
                    key: Some(key),
                    state: KeyState::Released,
                    text: None,
                    modifiers: Modifiers::NONE,
                },
                Button::Mouse(button) => InputEvent::MouseButton {
                    button,
                    pressed: false,
                    position: self.cursor_physical,
                    modifiers: Modifiers::NONE,
                },
                Button::Gamepad(_) => continue,
            };
            event::push_bounded(&mut self.events, event);
        }
        self.platform_modifiers = Modifiers::NONE;
        self.released.extend(self.held.drain());
        self.gamepad_axes.clear();
        self.pressed.clear();
        self.update_actions();
        for state in self.actions.values_mut() {
            state.pressed = false;
        }
        self.cursor_physical = None;
        self.preedit.clear();
        self.preedit_cursor = 0;
        self.clear_motion_and_text();
    }
    /// Consume once per simulation tick/UI update, retaining held values.
    pub fn consume_edges(&mut self) {
        self.pressed.clear();
        self.released.clear();
        if self.actions_mark.edges {
            for state in self.actions.values_mut() {
                state.pressed = false;
                state.released = false;
            }
            self.actions_mark = ActionsMark::new(false);
        }
        self.events.clear();
        self.files.clear_dropped();
        self.clear_motion_and_text();
    }

    /// Captures the pending edges and held state for one runner frame.
    pub fn capture_frame(&self, frame: &mut FrameInput, index: u64) {
        frame.capture(self, index);
    }

    /// Convenience snapshot for tests and lower-level callers.
    pub fn frame(&self, index: u64) -> FrameInput {
        let mut frame = FrameInput::default();
        self.capture_frame(&mut frame, index);
        frame
    }

    fn clear_motion_and_text(&mut self) {
        self.repeated.clear();
        self.relative_motion = (0.0, 0.0);
        self.scroll_lines = (0.0, 0.0);
        self.scroll_pixels = (0.0, 0.0);
        self.text.clear();
    }
}

pub(crate) fn count_presses(events: &[InputEvent], button: Button) -> u32 {
    events
        .iter()
        .filter(|event| match (event, button) {
            (
                InputEvent::Key {
                    key: Some(key),
                    state: KeyState::Pressed,
                    ..
                },
                Button::Key(wanted),
            ) => *key == wanted,
            (
                InputEvent::MouseButton {
                    button,
                    pressed: true,
                    ..
                },
                Button::Mouse(wanted),
            ) => *button == wanted,
            _ => false,
        })
        .count() as u32
}

#[cfg(test)]
mod tests;
