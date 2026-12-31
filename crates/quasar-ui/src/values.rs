//! What widgets hold, and the ways to change it: by the game, a press, a key
//! or a screen reader.
use crate::math::Vec2;
use crate::widget::*;
use crate::{TextMeasure, Ui, UiError, UiResult};

impl Ui {
    /// Sets the displayed binding of a [`Widget::Binding`] row.
    pub fn set_binding_value(&mut self, id: NodeId, value: impl Into<String>) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Binding { value: current, .. } => *current = value.into(),
            _ => return Err(UiError::InvalidValue),
        }
        Ok(())
    }

    pub fn set_text(&mut self, id: NodeId, text: UiText) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Label { text: value, .. }
            | Widget::Button { text: value, .. }
            | Widget::Slider { label: value, .. }
            | Widget::Checkbox { label: value, .. }
            | Widget::Select { label: value, .. }
            | Widget::Progress { label: value, .. }
            | Widget::NumberInput { label: value, .. }
            | Widget::Section { title: value, .. }
            | Widget::Binding { label: value, .. } => *value = text,
            Widget::TextInput { placeholder, .. } | Widget::TextArea { placeholder, .. } => {
                *placeholder = text
            }
            _ => return Err(UiError::InvalidValue),
        }
        Ok(())
    }

    /// Puts `new` in a [`Widget::TextInput`] or [`Widget::TextArea`], with the
    /// cursor at its end. ([`set_text`](Self::set_text) sets what an empty
    /// one shows.) Other text than before forgets what could be undone in it.
    pub fn set_field_text(&mut self, id: NodeId, new: &str) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let (Widget::TextInput {
            text,
            cursor,
            anchor,
            max_len,
            ..
        }
        | Widget::TextArea {
            text,
            cursor,
            anchor,
            max_len,
            ..
        }) = &mut node.widget
        else {
            return Err(UiError::InvalidValue);
        };
        let new: String = new.chars().take(*max_len).collect();
        if *text != new {
            node.history.clear();
        }
        *text = new;
        *cursor = text.chars().count();
        *anchor = *cursor;
        node.text_scroll = 0.0;
        Ok(())
    }

    pub fn set_value(&mut self, id: NodeId, value: f32) -> UiResult<f32> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        match &mut node.widget {
            Widget::Slider {
                value: current,
                min,
                max,
                step,
                ..
            } => {
                *current = slider_value(value, *min, *max, *step).ok_or(UiError::InvalidValue)?;
                Ok(*current)
            }
            Widget::Progress {
                value: current,
                max,
                ..
            } => {
                if !value.is_finite() || !max.is_finite() {
                    return Err(UiError::InvalidValue);
                }
                // Without a total any amount goes.
                if *max <= 0.0 {
                    *current = value.max(0.0);
                    return Ok(*current);
                }
                *current = value.clamp(0.0, *max);
                Ok(*current)
            }
            _ => Err(UiError::InvalidValue),
        }
    }

    /// Fills a [`Widget::Progress`] to `fraction` of its length, or shows that
    /// the total is unknown with `None`.
    pub fn set_progress(&mut self, id: NodeId, fraction: Option<f32>) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Progress { value, max, .. } if fraction.is_none_or(f32::is_finite) => {
                *value = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                *max = if fraction.is_some() { 1.0 } else { 0.0 };
                Ok(())
            }
            _ => Err(UiError::InvalidValue),
        }
    }

    /// Shows a checkbox or a choice as standing for several values that
    /// differ, until the person or the program gives it one.
    pub fn set_mixed(&mut self, id: NodeId, mixed: bool) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        if !matches!(node.widget, Widget::Checkbox { .. } | Widget::Select { .. }) {
            return Err(UiError::InvalidValue);
        }
        node.mixed = mixed;
        Ok(())
    }

    pub fn set_checked(&mut self, id: NodeId, checked: bool) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        match &mut node.widget {
            Widget::Checkbox { checked: value, .. } => {
                *value = checked;
                node.mixed = false;
                Ok(())
            }
            _ => Err(UiError::InvalidValue),
        }
    }

    pub fn set_selected(&mut self, id: NodeId, selected: usize) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        match &mut node.widget {
            Widget::Select {
                options,
                selected: value,
                ..
            }
            | Widget::Tabs {
                tabs: options,
                selected: value,
                ..
            } => {
                if options.is_empty() {
                    return Err(UiError::InvalidValue);
                }
                *value = selected.min(options.len() - 1);
                node.mixed = false;
                Ok(())
            }
            Widget::List {
                items,
                selected: value,
                ..
            } => {
                if items.is_empty() {
                    return Err(UiError::InvalidValue);
                }
                *value = selected.min(items.len() - 1);
                Ok(())
            }
            _ => Err(UiError::InvalidValue),
        }
    }

    pub(crate) fn press(
        &mut self,
        id: NodeId,
        pointer: Vec2,
        shift: bool,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        // The click counter already ran for this press.
        let double = self
            .last_click
            .is_some_and(|click| click.id == id && click.clicks >= 2 && click.time == self.time);
        match self.nodes.get(&id).map(|node| &node.widget) {
            Some(Widget::Checkbox { .. } | Widget::Binding { .. } | Widget::Section { .. }) => {
                self.activate(id, frame);
            }
            Some(Widget::Slider { .. }) => {
                self.slider_drag = Some(id);
                self.drag_slider(id, pointer, frame);
            }
            Some(Widget::Select { .. }) => {
                // A click opens the option list (the arrow keys still step
                // through the options without it).
                self.set_open_select(Some(id));
                if self.select_open.is_some() {
                    self.active_tooltip = None;
                    frame.consumed = true;
                }
            }
            Some(Widget::Tabs { tabs, selected, .. }) => {
                if !tabs.is_empty()
                    && let Some(entry) = self.layout.iter().find(|entry| entry.id == id)
                {
                    let part = (pointer.x - entry.rect.x) / entry.rect.width;
                    let index = (part * tabs.len() as f32).floor() as usize;
                    let index = index.min(tabs.len() - 1);
                    if index != *selected {
                        self.choose(id, index, frame);
                    }
                }
            }
            Some(Widget::List { .. }) => {
                if let Some(index) = self.list_index_at(id, pointer) {
                    self.choose(id, index, frame);
                }
            }
            Some(Widget::TextInput { .. }) => {
                let Some(position) = self.text_position_at(id, pointer, measure) else {
                    return;
                };
                let time = self.time;
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::TextInput {
                        text,
                        cursor,
                        anchor,
                        ..
                    } = &mut node.widget
                {
                    if double && !shift {
                        let (start, end) = crate::word_at(text, position);
                        *anchor = start;
                        *cursor = end;
                    } else {
                        *cursor = position;
                        if !shift {
                            *anchor = position;
                        }
                    }
                    node.caret_epoch = time;
                }
                self.text_drag = (!double || shift).then_some(id);
                self.ensure_text_visible(id, measure);
            }
            Some(Widget::NumberInput { .. }) => {
                self.press_number(id, pointer, shift, double, measure, frame)
            }
            Some(Widget::TextArea { .. }) => {
                self.press_area(id, pointer, shift, double, measure);
            }
            Some(Widget::VirtualList { selected, .. }) => {
                if self.nodes[&id].slots.is_none()
                    && let Some(row) = self.virtual_row_at(id, pointer)
                    && *selected != Some(row)
                {
                    if let Some(node) = self.nodes.get_mut(&id)
                        && let Widget::VirtualList { selected, .. } = &mut node.widget
                    {
                        *selected = Some(row);
                    }
                    frame.events.push(UiEvent::Changed {
                        id,
                        value: UiValue::UInt(row as u32),
                    });
                }
            }
            _ => {}
        }
    }

    /// Performs a request from assistive technology through the paths
    /// keyboard and pointer input use (see [`crate::access`]).
    pub(crate) fn access_request(&mut self, request: &crate::AccessRequest, frame: &mut UiFrame) {
        use crate::AccessRequest as R;
        let id = request.target();
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if !node.visible || !node.enabled {
            return;
        }
        if let Some((list, slot)) = self.slot_of(id) {
            // A row stands for a place in its list.
            let row = slot.row;
            if self.modal_allows(list) {
                self.set_focus_internal(Some(list), frame);
                frame.events.push(UiEvent::RowKey {
                    id: list,
                    key: crate::RowKey::Click(row),
                    modifiers: crate::Modifiers::NONE,
                });
            }
            return;
        }
        let focusable = self.takes_focus(node);
        let in_modal = self
            .modal
            .is_none_or(|modal| self.is_descendant_or_self(id, modal));
        if !in_modal {
            return;
        }
        if focusable {
            self.set_focus_internal(Some(id), frame);
        }
        match request {
            R::Focus(_) => {}
            R::Click(_) => self.open_or_activate(id, frame),
            R::Increment(_) => self.adjust_selection(id, 1, frame),
            R::Decrement(_) => self.adjust_selection(id, -1, frame),
            R::SetValue(_, value) => self.set_access_value(id, value, frame),
            R::SelectText(_, anchor, focus) => frame.events.push(UiEvent::TextSelected {
                id,
                anchor: *anchor,
                focus: *focus,
            }),
        }
    }

    fn set_access_value(&mut self, id: NodeId, value: &UiValue, frame: &mut UiFrame) {
        let time = self.time;
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let (changed, action) = match (&mut node.widget, value) {
            (Widget::Slider { .. }, _) => {
                if let Some(new) = value.as_f32() {
                    self.slide_to(id, new, true, frame);
                }
                return;
            }
            (Widget::Splitter { min, max, .. }, _) => {
                if let Some(new) = value.as_f32() {
                    let value = UiValue::Float(new.clamp(*min, max.max(*min)));
                    frame.events.push(UiEvent::Changed { id, value });
                }
                return;
            }
            (Widget::NumberInput { .. }, _) => {
                if let Some(new) = value.as_f64() {
                    let before = self.number(id);
                    if let Ok(now) = self.set_number(id, new)
                        && before != Some(now)
                    {
                        frame.events.push(UiEvent::Changed {
                            id,
                            value: UiValue::Number(now),
                        });
                    }
                }
                return;
            }
            (Widget::Section { .. }, UiValue::Bool(open)) => {
                self.change_section(id, *open, frame);
                return;
            }
            (
                Widget::Checkbox {
                    checked, action, ..
                },
                UiValue::Bool(b),
            ) => {
                *checked = *b;
                (UiValue::Bool(*b), *action)
            }
            (
                Widget::Select { .. } | Widget::Tabs { .. } | Widget::List { .. },
                UiValue::UInt(i),
            ) => {
                self.choose(id, *i as usize, frame);
                return;
            }
            (Widget::VirtualList { rows, selected, .. }, UiValue::UInt(i)) => {
                let row = (*i as i64).min(*rows as i64 - 1);
                let target = match *selected {
                    Some(current) => crate::interact::VirtualMove::By(row - current as i64),
                    None if row == 0 => crate::interact::VirtualMove::First,
                    None => crate::interact::VirtualMove::By(row),
                };
                if selected.is_none() && row > 0 {
                    // From no selection, `By` starts at the first row.
                    *selected = Some(0);
                }
                self.move_virtual_selection(id, target, frame);
                return;
            }
            (
                Widget::TextInput {
                    text,
                    cursor,
                    anchor,
                    max_len,
                    ..
                }
                | Widget::TextArea {
                    text,
                    cursor,
                    anchor,
                    max_len,
                    ..
                },
                UiValue::Text(new),
            ) => {
                let new: String = new.chars().take(*max_len).collect();
                let end = new.chars().count();
                let all = 0..text.len();
                let whole = crate::history::EditKind::Whole;
                (node.history).replace(text, all, &new, whole, (*cursor, *anchor), (end, end));
                (*cursor, *anchor) = (end, end);
                node.caret_epoch = time;
                node.edited = true;
                frame.events.push(UiEvent::TextChanged { id, text: new });
                return;
            }
            _ => return,
        };
        frame.events.push(UiEvent::Changed { id, value: changed });
        if let Some(action) = action {
            frame.events.push(UiEvent::Pressed(action));
        }
    }

    /// What Enter does: opens a choice's list, as a click does, and activates
    /// any other widget.
    pub(crate) fn open_or_activate(&mut self, id: NodeId, frame: &mut UiFrame) {
        self.set_open_select(Some(id));
        if self.select_open.is_none() {
            self.activate(id, frame);
        }
    }

    pub(crate) fn activate(&mut self, id: NodeId, frame: &mut UiFrame) {
        let widget = self.nodes.get(&id).map(|node| node.widget.clone());
        match widget {
            Some(Widget::Button {
                action: Some(action),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            Some(Widget::Checkbox {
                checked, action, ..
            }) => {
                let mut checked = !checked;
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::Checkbox { checked: value, .. } = &mut node.widget
                {
                    checked |= std::mem::take(&mut node.mixed);
                    *value = checked;
                }
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::Bool(checked),
                });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::Slider {
                value, min, max, ..
            }) => {
                // From the end it starts over.
                let next = if value >= max {
                    min
                } else {
                    value + self.slider_key_step(id)
                };
                self.slide_to(id, next, false, frame);
            }
            Some(Widget::Tabs { selected, tabs, .. }) => {
                self.choose(id, (selected + 1) % tabs.len().max(1), frame);
            }
            Some(Widget::List {
                action: Some(action),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            Some(Widget::TextInput { text, action, .. }) => {
                self.set_edited(id, false);
                if let Some(node) = self.nodes.get_mut(&id) {
                    node.history.seal();
                }
                frame.events.push(UiEvent::Submitted { id, text });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::Section { open, .. }) => self.change_section(id, !open, frame),
            Some(Widget::Binding { action, .. }) => {
                let _ = self.begin_rebind(id);
                frame.events.push(UiEvent::RebindRequested { id, action });
                frame.capturing = true;
            }
            Some(
                Widget::Custom { .. }
                | Widget::Splitter { .. }
                | Widget::Button { action: None, .. },
            ) => frame.events.push(UiEvent::Activated { id }),
            Some(Widget::VirtualList {
                action: Some(action),
                selected: Some(_),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            _ => {}
        }
    }

    pub(crate) fn adjust_selection(&mut self, id: NodeId, direction: i32, frame: &mut UiFrame) {
        match self.nodes.get(&id).map(|node| &node.widget) {
            Some(Widget::NumberInput { .. }) => return self.step_number(id, direction, frame),
            Some(Widget::Splitter {
                value,
                min,
                max,
                step,
                ..
            }) => {
                let to = (value + step * direction as f32).clamp(*min, max.max(*min));
                let value = UiValue::Float(to);
                frame.events.push(UiEvent::Changed { id, value });
                return;
            }
            Some(Widget::Section { .. }) => return self.change_section(id, direction > 0, frame),
            _ => {}
        }
        let turn = |selected: usize, count: usize| {
            (selected as i32 + direction).rem_euclid(count.max(1) as i32) as usize
        };
        match self.nodes.get(&id).map(|node| &node.widget) {
            Some(Widget::Slider { value, .. }) => {
                let next = *value + self.slider_key_step(id) * direction as f32;
                self.slide_to(id, next, false, frame);
            }
            Some(
                Widget::Select {
                    selected, options, ..
                }
                | Widget::Tabs {
                    selected,
                    tabs: options,
                    ..
                },
            ) => self.choose(id, turn(*selected, options.len()), frame),
            Some(Widget::List {
                selected, items, ..
            }) => {
                let row = turn(*selected, items.len());
                self.choose(id, row, frame);
                let _ = self.scroll_list_to(id, row);
            }
            _ => {}
        }
    }

    /// Chooses an option, tab or row that there is, and says so.
    pub(crate) fn choose(&mut self, id: NodeId, index: usize, frame: &mut UiFrame) {
        let Some(
            Widget::Select {
                options,
                selected,
                action,
                ..
            }
            | Widget::Tabs {
                tabs: options,
                selected,
                action,
            }
            | Widget::List {
                items: options,
                selected,
                action,
                ..
            },
        ) = self.nodes.get_mut(&id).map(|node| &mut node.widget)
        else {
            return;
        };
        if index >= options.len() {
            return;
        }
        *selected = index;
        frame.events.push(UiEvent::Changed {
            id,
            value: UiValue::UInt(index as u32),
        });
        frame.events.extend(action.map(UiEvent::Pressed));
        self.nodes.get_mut(&id).expect("just found").mixed = false;
    }

    /// How far an arrow key moves a slider.
    fn slider_key_step(&self, id: NodeId) -> f32 {
        let Some(node) = self.nodes.get(&id) else {
            return 0.0;
        };
        match (node.slider.key_step, &node.widget) {
            (Some(step), _) => step,
            (None, Widget::Slider { step, .. }) if *step > 0.0 => *step,
            // Without steps, a twentieth of the way.
            (None, Widget::Slider { min, max, .. }) => (*max - *min) / 20.0,
            _ => 0.0,
        }
    }

    /// Moves a slider within its limits, with `snap` to one of its steps, and
    /// says so when it moved.
    fn slide_to(&mut self, id: NodeId, value: f32, snap: bool, frame: &mut UiFrame) {
        let Some(Widget::Slider {
            value: current,
            min,
            max,
            step,
            action,
            ..
        }) = self.nodes.get_mut(&id).map(|node| &mut node.widget)
        else {
            return;
        };
        let step = if snap { *step } else { 0.0 };
        let next = slider_value(value, *min, *max, step);
        let Some(next) = next.filter(|next| next != current) else {
            return;
        };
        *current = next;
        frame.events.push(UiEvent::Changed {
            id,
            value: UiValue::Float(next),
        });
        frame.events.extend(action.map(UiEvent::Pressed));
        if self.slider_drag != Some(id) {
            frame.events.push(UiEvent::Settled { id });
        }
    }

    pub(crate) fn drag_slider(&mut self, id: NodeId, pointer: Vec2, frame: &mut UiFrame) {
        if let Some(entry) = self.layout.iter().find(|entry| entry.id == id)
            && let Some(node) = self.nodes.get(&id)
            && let Widget::Slider { min, max, .. } = &node.widget
        {
            let part = self.slider_fraction_at(node, entry.rect, pointer.x);
            self.slide_to(id, *min + (*max - *min) * part, true, frame);
        }
    }
}

/// `value` on a slider: within its limits, and on one of its steps if `step`
/// is above 0. `None` for a slider that has no range.
fn slider_value(value: f32, min: f32, max: f32, step: f32) -> Option<f32> {
    if !value.is_finite() || !min.is_finite() || !max.is_finite() || max < min {
        return None;
    }
    let value = value.clamp(min, max);
    if step > 0.0 {
        return Some((min + ((value - min) / step).round() * step).clamp(min, max));
    }
    Some(value)
}
