//! Ordered input: a frame's key, text and pointer events applied one at a
//! time, in arrival order, the way GLFW delivers them.
//!
//! [`UiInput`] is a per-frame snapshot, so two Backspace presses in one
//! frame count once and "type a, Left, type b" loses its order.
//! [`Ui::apply_events`] and [`LineEditor::apply_events`] run each
//! [`UiInputEvent`] through the same paths `update` and `apply` use, with
//! layout computed once for the frame.

use crate::{
    ButtonState, Clipboard, Edges, LineEdit, LineEditor, Modifiers, PointerButton, Rect,
    TextMeasure, Ui, UiFrame, UiInput, Vec2,
};

/// A key that the UI acts on. Presses and OS repeats are both sent; each
/// one counts.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UiKey {
    Up,
    Down,
    /// With Ctrl or Alt held, moves (and with Backspace/Delete, deletes)
    /// by word in a text field.
    Left,
    Right,
    /// Focus the next control (Tab).
    Next,
    /// Focus the previous control (Shift+Tab).
    Previous,
    /// Enter.
    Activate,
    /// Escape.
    Cancel,
    Backspace,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
}

/// One input event, in the order it arrived.
#[derive(Clone, Debug, PartialEq)]
pub enum UiInputEvent {
    /// A key press or repeat, with the modifiers held at that moment.
    Key { key: UiKey, modifiers: Modifiers },
    /// Committed text (typed characters or an IME commit).
    Text(String),
    /// The IME composition text and its cursor (characters).
    Preedit { text: String, cursor: usize },
    /// The pointer moved (physical units, like [`UiInput::pointer`]).
    PointerMoved(Vec2),
    /// The pointer left the window.
    PointerLeft,
    /// A pointer button changed.
    Button {
        button: PointerButton,
        pressed: bool,
    },
    /// Lines of a mouse wheel ([`UiInput::scroll`]).
    Scroll(Vec2),
    /// Pixels of a touchpad ([`UiInput::scroll_pixels`]).
    ScrollPixels(Vec2),
    /// The modifier state changed.
    Modifiers(Modifiers),
}

/// Carries the held state (pointer, buttons, modifiers, preedit) from one
/// event to the next and turns each event into a one-event [`UiInput`].
#[derive(Clone, Debug, Default)]
struct EventCursor {
    pointer: Option<Vec2>,
    held: [bool; 5],
    modifiers: Modifiers,
    preedit: (String, usize),
}

impl EventCursor {
    fn base(&self) -> UiInput {
        let mut input = UiInput {
            pointer: self.pointer,
            modifiers: self.modifiers,
            shift: self.modifiers.shift,
            preedit: self.preedit.0.clone(),
            preedit_cursor: self.preedit.1,
            ..UiInput::default()
        };
        for button in PointerButton::ALL {
            input = input.with_button(
                button,
                ButtonState {
                    down: self.held[button.index()],
                    ..ButtonState::default()
                },
            );
        }
        input
    }

    /// The one-event input for `event`, updating the held state.
    fn step(&mut self, event: &UiInputEvent) -> UiInput {
        match event {
            UiInputEvent::Key { key, modifiers } => {
                self.modifiers = *modifiers;
                let mut input = self.base();
                set_key(&mut input, *key);
                input
            }
            UiInputEvent::Text(text) => {
                // A commit ends the composition.
                self.preedit = (String::new(), 0);
                UiInput {
                    text: text.clone(),
                    ..self.base()
                }
            }
            UiInputEvent::Preedit { text, cursor } => {
                self.preedit = (text.clone(), *cursor);
                self.base()
            }
            UiInputEvent::PointerMoved(position) => {
                self.pointer = Some(*position);
                self.base()
            }
            UiInputEvent::PointerLeft => {
                self.pointer = None;
                self.base()
            }
            UiInputEvent::Button { button, pressed } => {
                let was = self.held[button.index()];
                self.held[button.index()] = *pressed;
                let state = ButtonState {
                    down: *pressed,
                    pressed: *pressed && !was,
                    released: !*pressed && was,
                };
                self.base().with_button(*button, state)
            }
            UiInputEvent::Scroll(delta) => UiInput {
                scroll: *delta,
                ..self.base()
            },
            UiInputEvent::ScrollPixels(delta) => UiInput {
                scroll_pixels: *delta,
                ..self.base()
            },
            UiInputEvent::Modifiers(modifiers) => {
                self.modifiers = *modifiers;
                self.base()
            }
        }
    }
}

fn set_key(input: &mut UiInput, key: UiKey) {
    match key {
        UiKey::Up => input.up = true,
        UiKey::Down => input.down = true,
        UiKey::Left => input.left = true,
        UiKey::Right => input.right = true,
        UiKey::Next => input.next = true,
        UiKey::Previous => input.previous = true,
        UiKey::Activate => input.activate = true,
        UiKey::Cancel => input.cancel = true,
        UiKey::Backspace => input.backspace = true,
        UiKey::Delete => input.delete = true,
        UiKey::Home => input.home = true,
        UiKey::End => input.end = true,
        UiKey::PageUp => input.page_up = true,
        UiKey::PageDown => input.page_down = true,
        UiKey::SelectAll => input.select_all = true,
        UiKey::Copy => input.copy = true,
        UiKey::Cut => input.cut = true,
        UiKey::Paste => input.paste = true,
        UiKey::Undo => input.undo = true,
        UiKey::Redo => input.redo = true,
    }
}

impl UiFrame {
    /// Folds a later step of the same frame into this one: events append,
    /// consumption flags accumulate and focus/modal/capturing take the
    /// latest value.
    pub fn merge(&mut self, later: UiFrame) {
        self.events.extend(later.events);
        self.focus = later.focus;
        self.consumed |= later.consumed;
        self.consumed_pointer |= later.consumed_pointer;
        self.consumed_keyboard |= later.consumed_keyboard;
        self.consumed_text |= later.consumed_text;
        self.modal = later.modal;
        self.capturing = later.capturing;
        self.modifiers = later.modifiers;
    }
}

impl Ui {
    /// Applies a frame's input events in arrival order: every key press
    /// and repeat counts, and typing interleaved with editing keys keeps
    /// its order. Each event runs through the same paths as
    /// [`Ui::update`]; layout is computed once, before the first event,
    /// and `dt` is applied once. The result is the same as calling
    /// `update` once per event with `dt = 0` after the first.
    ///
    /// Held state (pointer position, buttons, modifiers, the text being
    /// composed) carries over from the previous update, so a frame's events
    /// only need the changes.
    pub fn apply_events(
        &mut self,
        events: &[UiInputEvent],
        viewport: Rect,
        scale: f32,
        safe_area: Edges,
        measure: &dyn TextMeasure,
        dt: f32,
    ) -> UiFrame {
        let mut cursor = EventCursor {
            pointer: self.last_pointer,
            held: self.held_buttons,
            modifiers: self.last_modifiers,
            preedit: self.composing(),
        };
        if events.is_empty() {
            return self.update_with(
                &cursor.base(),
                viewport,
                scale,
                safe_area,
                measure,
                dt,
                true,
            );
        }
        let mut frame: Option<UiFrame> = None;
        for (index, event) in events.iter().enumerate() {
            let input = cursor.step(event);
            let step_dt = if index == 0 { dt } else { 0.0 };
            let step = self.update_with(
                &input,
                viewport,
                scale,
                safe_area,
                measure,
                step_dt,
                index == 0,
            );
            cursor.preedit = self.composing();
            match &mut frame {
                Some(frame) => frame.merge(step),
                None => frame = Some(step),
            }
        }
        frame.unwrap_or_default()
    }
}

impl Ui {
    /// What an input method composes in the focused field, and its cursor.
    fn composing(&self) -> (String, usize) {
        let node = self.focus.and_then(|id| self.nodes.get(&id));
        node.map_or_else(Default::default, |node| {
            (node.preedit.clone(), node.preedit_cursor)
        })
    }
}

impl LineEditor {
    /// Applies events in arrival order (see [`Ui::apply_events`]); the
    /// returned [`LineEdit`] combines every step. Pointer events are
    /// ignored here: use [`LineEditor::press`] and [`LineEditor::drag`].
    pub fn apply_events(&mut self, events: &[UiInputEvent], measure: &dyn TextMeasure) -> LineEdit {
        self.apply_events_inner(events, measure, None)
    }

    /// [`Self::apply_events`] serving copy, cut and paste via `clipboard`.
    pub fn apply_events_with_clipboard(
        &mut self,
        events: &[UiInputEvent],
        measure: &dyn TextMeasure,
        clipboard: &mut dyn Clipboard,
    ) -> LineEdit {
        self.apply_events_inner(events, measure, Some(clipboard))
    }

    fn apply_events_inner(
        &mut self,
        events: &[UiInputEvent],
        measure: &dyn TextMeasure,
        mut clipboard: Option<&mut dyn Clipboard>,
    ) -> LineEdit {
        let mut cursor = EventCursor::default();
        let mut total = LineEdit::default();
        for event in events {
            let input = cursor.step(event);
            let edit = match clipboard.as_deref_mut() {
                Some(clipboard) => self.apply_with_clipboard(&input, measure, clipboard),
                None => self.apply(&input, measure),
            };
            total.changed |= edit.changed;
            total.moved |= edit.moved;
            total.submitted |= edit.submitted;
            total.cancelled |= edit.cancelled;
            total.vertical = total.vertical.saturating_add(edit.vertical);
            total.tab = total.tab.saturating_add(edit.tab);
        }
        total
    }
}
