//! [`Widget::NumberInput`]: a number with typing, two step buttons and
//! limits.
//!
//! While the box has focus its text is a [`LineEditor`] kept in the `Ui`.
//! The widget's value changes when the text is finished: Enter, a step, or
//! focus going elsewhere. Text that is not a number is dropped.
use crate::line::LineEditor;
use crate::math::{Rect, Vec2};
use crate::{NodeId, TextMeasure, TextStyle, Ui, UiError, UiEvent, UiFrame, UiInput, UiResult};
use crate::{UiValue, Widget};

/// Seconds a step button is held before it repeats, then between repeats.
const HOLD_DELAY: f32 = 0.4;
const HOLD_REPEAT: f32 = 0.05;

/// The box being typed in.
#[derive(Clone, Debug)]
pub(crate) struct NumberEdit {
    pub id: NodeId,
    pub line: LineEditor,
}

/// A step button held down: its box, direction and seconds to the next step.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NumberHold {
    pub id: NodeId,
    direction: i32,
    pub wait: f32,
}

/// Where the parts of a number box are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NumberParts {
    pub field: Rect,
    pub less: Rect,
    pub more: Rect,
}

fn accepts(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | ',')
}

/// `value` within the limits, rounded to the digits shown.
pub(crate) fn settle(value: f64, min: f64, max: f64, decimals: u8) -> f64 {
    let scale = 10f64.powi(i32::from(decimals.min(12)));
    let rounded = (value * scale).round() / scale;
    // Rounding must not step over a limit such as 0.25 shown with one digit.
    let limited = rounded.max(min).min(max);
    if limited == 0.0 { 0.0 } else { limited } // no "-0"
}

pub(crate) fn format_number(value: f64, decimals: u8) -> String {
    format!("{value:.*}", usize::from(decimals.min(12)))
}

impl Ui {
    pub(crate) fn number_parts(&self, rect: Rect, labelled: bool) -> NumberParts {
        let button = rect.height.min(rect.width * 0.25);
        let wanted = 96.0 * self.scale + button * 2.0;
        let width = if labelled {
            wanted.min(rect.width * 0.6)
        } else {
            rect.width
        };
        let x = rect.right() - width;
        NumberParts {
            field: Rect::new(x, rect.y, (width - button * 2.0).max(0.0), rect.height),
            less: Rect::new(rect.right() - button * 2.0, rect.y, button, rect.height),
            more: Rect::new(rect.right() - button, rect.y, button, rect.height),
        }
    }

    pub(crate) fn number_parts_of(&self, id: NodeId) -> Option<NumberParts> {
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let Widget::NumberInput { label, .. } = &self.nodes.get(&id)?.widget else {
            return None;
        };
        let labelled = !self.resolve_text(label).is_empty();
        Some(self.number_parts(entry.rect, labelled))
    }

    /// The value of a [`Widget::NumberInput`].
    pub fn number(&self, id: NodeId) -> Option<f64> {
        match &self.nodes.get(&id)?.widget {
            Widget::NumberInput { value, .. } => Some(*value),
            _ => None,
        }
    }

    /// Sets the value of a [`Widget::NumberInput`], kept within its limits,
    /// and drops what is typed in it. Returns the value it has now.
    pub fn set_number(&mut self, id: NodeId, value: f64) -> UiResult<f64> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let Widget::NumberInput {
            value: current,
            min,
            max,
            decimals,
            ..
        } = &mut node.widget
        else {
            return Err(UiError::InvalidValue);
        };
        if !value.is_finite() || min.partial_cmp(&max).is_none_or(|order| order.is_gt()) {
            return Err(UiError::InvalidValue);
        }
        *current = settle(value, *min, *max, *decimals);
        let now = *current;
        self.number_edit = self.number_edit.take().filter(|edit| edit.id != id);
        Ok(now)
    }

    /// Changes the value and says so when it is different.
    fn change_number(&mut self, id: NodeId, value: f64, frame: &mut UiFrame) {
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let Widget::NumberInput {
            value: current,
            min,
            max,
            decimals,
            action,
            ..
        } = &mut node.widget
        else {
            return;
        };
        let next = settle(value, *min, *max, *decimals);
        if next == *current {
            return;
        }
        *current = next;
        frame.events.push(UiEvent::Changed {
            id,
            value: UiValue::Number(next),
        });
        if let Some(action) = *action {
            frame.events.push(UiEvent::Pressed(action));
        }
    }

    /// Takes over what was typed, then starts afresh from the new value.
    fn finish_number(&mut self, frame: &mut UiFrame) {
        let Some(edit) = self.number_edit.take() else {
            return;
        };
        let Some(node) = self.nodes.get(&edit.id) else {
            return;
        };
        let Widget::NumberInput {
            value, decimals, ..
        } = &node.widget
        else {
            return;
        };
        // Untouched text would lose digits that are not shown.
        if edit.line.text() == format_number(*value, *decimals) {
            return;
        }
        let typed = edit.line.text().replace(',', ".").parse::<f64>();
        if let Ok(typed) = typed
            && typed.is_finite()
        {
            self.change_number(edit.id, typed, frame);
        }
    }

    /// Keeps the editor on the focused box and finishes the one left.
    pub(crate) fn sync_number_edit(&mut self, frame: &mut UiFrame) {
        if self.number_edit.as_ref().map(|edit| edit.id) != self.focus {
            self.finish_number(frame);
        }
        if self.number_edit.is_none()
            && let Some(id) = self.focus
            && let Some(Widget::NumberInput {
                value, decimals, ..
            }) = self.nodes.get(&id).map(|node| &node.widget)
        {
            let mut line = LineEditor::new(format_number(*value, *decimals))
                .with_filter(accepts)
                .with_max_len(32);
            line.select_all();
            self.number_edit = Some(NumberEdit { id, line });
        }
    }

    /// Steps the focused or held box: `steps` times its step.
    pub(crate) fn step_number(&mut self, id: NodeId, steps: i32, frame: &mut UiFrame) {
        if self.number_edit.as_ref().is_some_and(|edit| edit.id == id) {
            self.finish_number(frame);
        }
        if let Some(Widget::NumberInput { value, step, .. }) =
            self.nodes.get(&id).map(|node| &node.widget)
        {
            let step = if *step > 0.0 { *step } else { 1.0 };
            self.change_number(id, *value + step * f64::from(steps), frame);
        }
        self.sync_number_edit(frame);
    }

    /// A press on box `id` (already focused); `double` for a double-click.
    pub(crate) fn press_number(
        &mut self,
        id: NodeId,
        pointer: Vec2,
        shift: bool,
        double: bool,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        let Some(parts) = self.number_parts_of(id) else {
            return;
        };
        for (part, direction) in [(parts.less, -1), (parts.more, 1)] {
            if part.contains(pointer) {
                self.number_hold = Some(NumberHold {
                    id,
                    direction,
                    wait: HOLD_DELAY,
                });
                self.step_number(id, direction, frame);
                return;
            }
        }
        let fresh = self.number_edit.as_ref().is_none_or(|edit| edit.id != id);
        self.sync_number_edit(frame);
        if parts.field.contains(pointer) {
            let index = self.number_index_at(id, pointer, measure);
            if let (Some(index), Some(edit)) = (index, &mut self.number_edit) {
                // The first click selects the number, so typing replaces it.
                if !fresh || shift {
                    let word = double && !shift;
                    edit.line.place(index, shift, word);
                    self.text_drag = (!word).then_some(id);
                }
            }
        }
    }

    pub(crate) fn drag_number(&mut self, id: NodeId, pointer: Vec2, measure: &dyn TextMeasure) {
        if let Some(index) = self.number_index_at(id, pointer, measure)
            && let Some(edit) = &mut self.number_edit
        {
            edit.line.drag(index);
        }
    }

    pub(crate) fn over_number_text(&self, pointer: Vec2) -> bool {
        self.layout.iter().rev().any(|entry| {
            entry.rect.contains(pointer)
                && self
                    .number_parts_of(entry.id)
                    .is_some_and(|parts| parts.field.contains(pointer))
        })
    }

    fn number_index_at(
        &self,
        id: NodeId,
        pointer: Vec2,
        measure: &dyn TextMeasure,
    ) -> Option<usize> {
        let edit = self.number_edit.as_ref().filter(|edit| edit.id == id)?;
        let parts = self.number_parts_of(id)?;
        let size = self.text_size(self.nodes.get(&id)?, TextStyle::Body) * self.scale;
        let x = pointer.x - parts.field.x - self.theme.padding * self.scale + edit.line.scroll();
        Some(edit.line.index_at(measure, TextStyle::Body, size, x))
    }

    /// Repeats the held step button, and lets go of it with the pointer.
    pub(crate) fn hold_number(&mut self, input: &UiInput, dt: f32, frame: &mut UiFrame) {
        let Some(mut hold) = self.number_hold else {
            return;
        };
        if !input.primary_down || self.pointer_capture != Some(hold.id) {
            self.number_hold = None;
            return;
        }
        hold.wait -= dt;
        let mut steps = 0;
        while hold.wait <= 0.0 && steps < 10 {
            hold.wait += HOLD_REPEAT;
            steps += 1;
        }
        hold.wait = hold.wait.max(0.0);
        self.number_hold = Some(hold);
        if steps > 0 {
            self.step_number(hold.id, steps * hold.direction, frame);
        }
    }

    /// Keys and typing for the focused box. Up and Down step, PageUp and
    /// PageDown step ten times, Enter takes the typed number.
    pub(crate) fn number_keys(
        &mut self,
        id: NodeId,
        input: &UiInput,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        let steps = i32::from(input.up) - i32::from(input.down)
            + 10 * (i32::from(input.page_up) - i32::from(input.page_down));
        if steps != 0 {
            self.step_number(id, steps, frame);
        }
        self.sync_number_edit(frame);
        let Some(entry) = self.number_parts_of(id) else {
            return;
        };
        let size = self.nodes.get(&id).map_or(0.0, |node| {
            self.text_size(node, TextStyle::Body) * self.scale
        });
        let width = entry.field.width - 2.0 * self.theme.padding * self.scale;
        let Ui {
            number_edit: Some(edit),
            clipboard,
            ..
        } = self
        else {
            return;
        };
        edit.line
            .apply_with_clipboard(input, measure, clipboard.as_mut());
        edit.line
            .scroll_to_caret(measure, TextStyle::Body, size, width);
        if input.activate {
            self.finish_number(frame);
            self.sync_number_edit(frame);
        }
    }
}
