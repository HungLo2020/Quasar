//! Removing nodes, and carrying the user's place over to a new interface.
use crate::math::Vec2;
use crate::widget::*;
use crate::{Ui, UiError, UiResult};

impl Ui {
    /// Removes `id` and everything under it. Removing the focused node (or
    /// an ancestor) leaves a [`crate::FocusAnchor`] where it was, so the keyboard
    /// user's place survives a rebuild. Pointer captures, open selects,
    /// rebinds and the modal that pointed into the removed nodes are dropped.
    /// A drag from one of them ends with [`UiEvent::DragCancelled`] at the
    /// next update.
    pub fn remove(&mut self, id: NodeId) -> UiResult<()> {
        let node = self.nodes.get(&id).ok_or(UiError::UnknownNode)?;
        match node.parent {
            Some(parent) => {
                if let Some(parent) = self.nodes.get_mut(&parent) {
                    parent.children.retain(|c| *c != id);
                }
            }
            None => self.roots.retain(|r| *r != id),
        }
        let mut gone = std::collections::BTreeSet::new();
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            if let Some(node) = self.nodes.get(&next) {
                stack.extend(node.children.iter().copied());
            }
            gone.insert(next);
        }
        self.forget(&gone);
        Ok(())
    }

    /// Removes every node (a rebuild in place). Settings (theme, strings,
    /// navigation, hover policy, pixel grid) stay; the focused node leaves
    /// a [`crate::FocusAnchor`] like [`remove`](Self::remove).
    pub fn clear(&mut self) {
        let gone: std::collections::BTreeSet<NodeId> = self.nodes.keys().copied().collect();
        self.roots.clear();
        self.forget(&gone);
    }

    /// Drops every reference to the `gone` nodes.
    fn forget(&mut self, gone: &std::collections::BTreeSet<NodeId>) {
        if gone.is_empty() {
            return;
        }
        let dead = |id: &NodeId| gone.contains(id);
        if let Some(focus) = self.focus.filter(dead) {
            self.focus_anchor = Some(self.anchor_for(focus, &self.layout, &self.focus_order));
            self.focus = None;
            self.focus_initialized = true;
        }
        for id in gone {
            self.nodes.remove(id);
            self.access.remove(id);
            self.keys.remove(id);
            self.content_sizes.remove(id);
        }
        self.layout.retain(|entry| !dead(&entry.id));
        self.focus_order.retain(|id| !dead(id));
        for slot in [
            &mut self.modal,
            &mut self.pointer_capture,
            &mut self.slider_drag,
            &mut self.slider_editing,
            &mut self.text_drag,
            &mut self.pointer_hover,
            &mut self.tooltip_node,
            &mut self.select_open,
        ] {
            if slot.is_some_and(|id| dead(&id)) {
                *slot = None;
            }
        }
        self.number_edit = self.number_edit.take().filter(|edit| !dead(&edit.id));
        self.number_hold = self.number_hold.filter(|hold| !dead(&hold.id));
        if self.capturing.as_ref().is_some_and(|(id, _)| dead(id)) {
            self.capturing = None;
        }
        if self.scroll_held.is_some_and(|held| dead(&held.node)) {
            self.scroll_held = None;
        }
        for capture in &mut self.button_capture {
            if capture.is_some_and(|(id, _)| dead(&id)) {
                *capture = None;
            }
        }
        if self.active_tooltip.as_ref().is_some_and(|t| dead(&t.node)) {
            self.active_tooltip = None;
        }
        // A drag without its source is cancelled by the next update, which
        // says so.
        if let Some(drag) = &mut self.drag {
            drag.path.retain(|id| !dead(id));
            drag.over = drag.over.filter(|id| !dead(id));
        }
        if self.drag_candidate.is_some_and(|press| dead(&press.id)) {
            self.drag_candidate = None;
        }
        self.dropped = self.dropped.filter(|id| !dead(id));
        if self.last_click.as_ref().is_some_and(|c| dead(&c.id)) {
            self.last_click = None;
        }
    }

    /// Scrolls panels to where those with the same key
    /// ([`set_key`](Self::set_key)) are in `old`, for a UI that is rebuilt
    /// from scratch. Call it before the new tree's first
    /// [`layout`](Self::layout). Returns whether any is scrolled.
    pub fn carry_scroll(&mut self, old: &Self) -> bool {
        let mut any = false;
        for (id, key) in &old.keys {
            let from = old.nodes.get(id).map_or(Vec2::ZERO, |node| node.scroll);
            if from == Vec2::ZERO {
                continue;
            }
            let to = self.node_with_key(key);
            if let Some(node) = to.and_then(|id| self.nodes.get_mut(&id))
                && matches!(
                    node.widget,
                    Widget::Panel {
                        scrollable: true,
                        ..
                    }
                )
            {
                node.scroll = from;
                any = true;
            }
        }
        any
    }

    /// Continues what the person was doing in `old`, for a UI that is
    /// rebuilt from scratch while in use: keyboard focus, the caret and the
    /// text typed but not submitted, buttons held down, drags, hover,
    /// tooltips and the open select. Without it a rebuild between a press
    /// and its release loses the click, and one while typing loses the
    /// text.
    ///
    /// Call it after the new tree's first [`layout`](Self::layout). A node
    /// continues as the node with the same key ([`set_key`](Self::set_key)),
    /// or without a key as the node with the same id if it is the same kind
    /// of widget in the same place.
    pub fn carry_from(&mut self, old: &Self) {
        let rect = |ui: &Self, id| ui.layout.iter().find(|e| e.id == id).map(|e| e.rect);
        let same = |id: NodeId| -> Option<NodeId> {
            let from = old.nodes.get(&id)?;
            let to = match old.keys.get(&id) {
                Some(key) => self.node_with_key(key)?,
                None => Some(id).filter(|id| !self.keys.contains_key(id))?,
            };
            let node = self.nodes.get(&to)?;
            let same_kind =
                std::mem::discriminant(&node.widget) == std::mem::discriminant(&from.widget);
            (same_kind && (old.keys.contains_key(&id) || rect(self, to) == rect(old, id)))
                .then_some(to)
        };
        let focus = old.focus.and_then(same);
        let pointer_capture = old.pointer_capture.and_then(same);
        let slider_drag = old.slider_drag.and_then(same);
        let slider_editing = old.slider_editing.and_then(same);
        let text_drag = old.text_drag.and_then(same);
        let scroll_held = old.scroll_held.and_then(|mut held| {
            held.node = same(held.node)?;
            Some(held)
        });
        let pointer_hover = old.pointer_hover.and_then(same);
        let tooltip_node = old.tooltip_node.and_then(same);
        let select_open = old.select_open.and_then(same);
        let number_edit = old.number_edit.clone().and_then(|mut edit| {
            edit.id = same(edit.id)?;
            Some(edit)
        });
        let number_hold = old.number_hold.and_then(|mut hold| {
            hold.id = same(hold.id)?;
            Some(hold)
        });
        let button_capture = old
            .button_capture
            .map(|c| c.and_then(|(id, at)| Some((same(id)?, at))));
        let last_click = old.last_click.and_then(|mut click| {
            click.id = same(click.id)?;
            Some(click)
        });
        let active_tooltip = old.active_tooltip.clone().and_then(|mut tip| {
            tip.node = same(tip.node)?;
            Some(tip)
        });
        let drag = old.drag.clone().and_then(|mut drag| {
            drag.source = same(drag.source)?;
            drag.path = drag.path.into_iter().filter_map(same).collect();
            drag.over = drag.over.and_then(same);
            Some(drag)
        });
        let drag_candidate = old.drag_candidate.and_then(|mut press| {
            press.id = same(press.id)?;
            Some(press)
        });
        let dropped = old.dropped.and_then(same);
        let states: Vec<(NodeId, NodeId)> = old
            .nodes
            .values()
            .filter(|n| n.edited || n.state != WidgetState::default())
            .filter_map(|n| Some((n.id, same(n.id)?)))
            .collect();

        let histories: Vec<(NodeId, NodeId)> = old
            .nodes
            .values()
            .filter(|n| !n.history.is_empty())
            .filter_map(|n| Some((n.id, same(n.id)?)))
            .collect();

        for (from, to) in states {
            let from = &old.nodes[&from];
            let node = self.nodes.get_mut(&to).expect("just found");
            node.state = from.state;
            if from.edited
                && let Some((old_text, old_cursor, old_anchor)) = typed_text(&from.widget)
                && let Some((text, cursor, anchor)) = typed_text_mut(&mut node.widget)
            {
                old_text.clone_into(text);
                (*cursor, *anchor) = (old_cursor, old_anchor);
                node.edited = true;
            }
        }
        // What can be undone stays with a field whose text is the same.
        for (from, to) in histories {
            let node = self.nodes.get_mut(&to).expect("just found");
            let same_text = matches!(
                (typed_text(&old.nodes[&from].widget), typed_text(&node.widget)),
                (Some((old, ..)), Some((new, ..))) if old == new
            );
            // What was typed while a password was shown must not stay.
            let secret = matches!(node.widget, Widget::TextInput { password: true, .. });
            if same_text && !secret {
                node.history.take_over(&old.nodes[&from].history);
            }
        }
        // The caret stays put in a focused field whose text is the same.
        if let (Some(from), Some(to)) = (old.focus, focus)
            && let Some(from) = old.nodes.get(&from)
            && let Some((old_text, old_cursor, old_anchor)) = typed_text(&from.widget)
            && let Some(node) = self.nodes.get_mut(&to)
            && let Some((text, cursor, anchor)) = typed_text_mut(&mut node.widget)
            && text == old_text
        {
            (*cursor, *anchor) = (old_cursor, old_anchor);
            node.text_scroll = from.text_scroll;
            if matches!(node.widget, Widget::TextArea { .. }) {
                node.scroll = from.scroll;
            }
            node.caret_epoch = from.caret_epoch;
            node.preedit.clone_from(&from.preedit);
            node.preedit_cursor = from.preedit_cursor;
        }
        if focus.is_some() {
            self.focus = focus;
            self.focus_anchor = None;
        }
        self.focus_initialized |= old.focus_initialized;
        self.pointer_capture = pointer_capture;
        self.slider_drag = slider_drag;
        self.slider_editing = slider_editing;
        self.scroll_held = scroll_held;
        self.text_drag = text_drag;
        self.pointer_hover = pointer_hover;
        self.tooltip_node = tooltip_node;
        self.tooltip_time = old.tooltip_time;
        self.active_tooltip = active_tooltip;
        self.set_open_select(select_open);
        self.select_scroll = old.select_scroll;
        self.number_edit = number_edit;
        self.number_hold = number_hold;
        self.button_capture = button_capture;
        self.last_click = last_click;
        self.drag = drag;
        self.drag_candidate = drag_candidate;
        self.dropped = dropped;
        self.last_pointer = old.last_pointer;
        self.pointer_active = old.pointer_active;
        self.held_buttons = old.held_buttons;
        self.last_modifiers = old.last_modifiers;
        self.time = old.time;
    }
}

/// The text a [`Widget::TextInput`] or [`Widget::TextArea`] holds, with its
/// cursor and anchor.
pub(crate) fn typed_text(widget: &Widget) -> Option<(&String, usize, usize)> {
    match widget {
        Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        }
        | Widget::TextArea {
            text,
            cursor,
            anchor,
            ..
        } => Some((text, *cursor, *anchor)),
        _ => None,
    }
}

pub(crate) fn typed_text_mut(widget: &mut Widget) -> Option<(&mut String, &mut usize, &mut usize)> {
    match widget {
        Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        }
        | Widget::TextArea {
            text,
            cursor,
            anchor,
            ..
        } => Some((text, cursor, anchor)),
        _ => None,
    }
}
