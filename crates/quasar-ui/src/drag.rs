//! Drag and drop: picking a node up, carrying it and putting it down, with
//! the pointer or with keys. What that means is up to the game.
use crate::math::{Rect, Vec2};
use crate::pointer::{DragPayload, DragState, DropTarget, Modifiers, PointerButton};
use crate::widget::*;
use crate::{Ui, UiError, UiNode, UiResult};

/// Distance in logical units the pointer must travel with a button held on
/// a drag source before a drag starts.
pub const DRAG_THRESHOLD: f32 = 4.0;

/// A press on a drag source that may become a drag.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Press {
    pub id: NodeId,
    pub button: PointerButton,
    pub at: Vec2,
    pub modifiers: Modifiers,
}

/// Whether a click with it picks something up and puts it down.
fn clicks(button: PointerButton) -> bool {
    matches!(button, PointerButton::Primary | PointerButton::Secondary)
}

impl Ui {
    /// Makes a node a drag source carrying `payload` (`None` stops it).
    pub fn set_drag_source(&mut self, id: NodeId, payload: Option<DragPayload>) -> UiResult<()> {
        self.node_mut(id)?.drag_source = payload;
        Ok(())
    }

    /// Makes a node a drop target (`None` stops it).
    pub fn set_drop_target(&mut self, id: NodeId, target: Option<DropTarget>) -> UiResult<()> {
        self.node_mut(id)?.drop_target = target;
        Ok(())
    }

    /// Lets people drag without holding a button, which also makes drag and
    /// drop work with a keyboard or a controller. Off by default.
    ///
    /// A click with the primary or secondary button on a drag source picks it
    /// up, and the next click puts it down. So does Enter: Tab and the arrows
    /// go to the drag sources, and to the targets that accept the payload
    /// while something is carried. Enter with Ctrl stands for the secondary
    /// button. Escape lets go.
    ///
    /// A source whose widget does something itself when it is clicked, such
    /// as a button, can only be dragged with a button held down.
    pub fn set_click_to_carry(&mut self, on: bool) {
        self.click_to_carry = on;
    }

    pub fn click_to_carry(&self) -> bool {
        self.click_to_carry
    }

    /// Picks up a drag source for the person, as a click on it would
    /// ([`DragState::carried`]), instead of what is dragged now. Sends no
    /// events. After a [`UiEvent::Dropped`] it keeps the drag going, for
    /// someone who puts down one thing of several.
    pub fn pick_up(&mut self, source: NodeId) -> UiResult<()> {
        let node = self.nodes.get(&source).ok_or(UiError::UnknownNode)?;
        let payload = node.drag_source.ok_or(UiError::InvalidValue)?;
        self.begin_drag(source, payload, PointerButton::Primary, true);
        Ok(())
    }

    /// The drag in progress.
    pub fn drag(&self) -> Option<&DragState> {
        self.drag.as_ref()
    }

    /// Ends a drag without a drop, as Escape does.
    pub fn cancel_drag(&mut self) -> Option<UiEvent> {
        self.drag_candidate = None;
        self.drag.take().map(|drag| cancelled(&drag))
    }

    /// Whether a node can have the keyboard focus.
    pub(crate) fn takes_focus(&self, node: &UiNode) -> bool {
        node.widget.focusable()
            || self.click_to_carry && (node.drag_source.is_some() || node.drop_target.is_some())
    }

    /// Whether Tab and the arrows go to a node of the focus order now.
    pub(crate) fn is_focus_stop(&self, id: NodeId) -> bool {
        let Some(node) = self.nodes.get(&id).filter(|_| self.click_to_carry) else {
            return true;
        };
        match &self.drag {
            Some(drag) => accepts(node, drag.payload),
            None => node.widget.focusable() || node.drag_source.is_some(),
        }
    }

    /// Once something was put down in the focused target, the focus goes to
    /// it, or else to the first thing to pick up there.
    pub(crate) fn focus_what_was_dropped(&mut self) {
        if !self.click_to_carry || self.drag.is_some() {
            return;
        }
        let dropped = self.dropped.take();
        let Some(focus) = self.focus.filter(|id| !self.is_focus_stop(*id)) else {
            return;
        };
        let dropped = dropped
            .filter(|id| self.focus_order.contains(id) && self.is_descendant_or_self(*id, focus));
        if let Some(id) = dropped.or_else(|| self.first_focusable_in(focus)) {
            self.focus = Some(id);
            self.focus_dropped = true;
        }
    }

    fn drop_target_at(&self, pointer: Vec2, payload: DragPayload) -> Option<NodeId> {
        self.layout
            .iter()
            .rev()
            .find(|entry| {
                entry.clip.contains(pointer)
                    && entry.rect.contains(pointer)
                    && self
                        .nodes
                        .get(&entry.id)
                        .is_some_and(|node| node.visible && accepts(node, payload))
                    && self.modal_allows(entry.id)
            })
            .map(|entry| entry.id)
    }

    /// The accepting target that has the focus or that the focused node is
    /// in.
    fn focused_target(&self, payload: DragPayload) -> Option<NodeId> {
        let up = |id: &NodeId| self.nodes.get(id)?.parent;
        std::iter::successors(self.focus, up)
            .find(|id| self.nodes.get(id).is_some_and(|n| accepts(n, payload)))
    }

    fn begin_drag(
        &mut self,
        source: NodeId,
        payload: DragPayload,
        button: PointerButton,
        carried: bool,
    ) {
        // The press becomes a drag: built-in widgets must not also activate
        // on release.
        self.pointer_capture = None;
        self.slider_drag = None;
        self.text_drag = None;
        self.drag_candidate = None;
        let middle = self.entry_rect(source).unwrap_or(Rect::ZERO).center();
        self.drag = Some(DragState {
            source,
            payload,
            button,
            path: Vec::new(),
            over: None,
            pointer: self.last_pointer.unwrap_or(middle),
            carried,
        });
    }

    /// Picks up the node `id` with Enter, if it is there for that.
    pub(crate) fn pick_up_with_key(
        &mut self,
        id: NodeId,
        modifiers: Modifiers,
        frame: &mut UiFrame,
    ) -> bool {
        let Some(node) = self.nodes.get(&id) else {
            return false;
        };
        let payload = (node.drag_source)
            .filter(|_| self.click_to_carry && self.drag.is_none() && !node.widget.focusable());
        let Some(payload) = payload else {
            return false;
        };
        let button = key_button(modifiers);
        self.begin_drag(id, payload, button, true);
        frame.events.push(UiEvent::DragStarted {
            source: id,
            payload,
            button,
            modifiers,
        });
        true
    }

    /// Puts down what is carried, or lets go of it, if `input` says so.
    /// Returns what is left of the input when it did.
    pub(crate) fn put_down(&mut self, input: &UiInput, frame: &mut UiFrame) -> Option<UiInput> {
        let drag = self.drag.take_if(|drag| drag.carried)?;
        if !self.can_go_on(&drag) {
            self.drag = Some(drag);
            return None;
        }
        let pointer = input.pointer.filter(|pointer| pointer.finite());
        let pressed = PointerButton::ALL
            .into_iter()
            .find(|button| clicks(*button) && input.button(*button).pressed);
        let modifiers = input.active_modifiers();
        let mut left = input.clone();
        let (button, target, position) = if input.cancel {
            left.cancel = false;
            frame.events.push(cancelled(&drag));
            frame.consumed = true;
            frame.consumed_keyboard = true;
            return Some(left);
        } else if let (Some(button), Some(pointer)) = (pressed, pointer) {
            let state = crate::ButtonState {
                pressed: false,
                ..input.button(button)
            };
            left = left.with_button(button, state);
            self.pointer_active = true;
            frame.consumed_pointer = true;
            let target = self.drop_target_at(pointer, drag.payload);
            (button, target, pointer)
        } else if input.activate {
            left.activate = false;
            frame.consumed_keyboard = true;
            let target = self.focused_target(drag.payload);
            let rect = target.and_then(|id| self.entry_rect(id));
            let position = rect.map_or(drag.pointer, |rect| rect.center());
            (key_button(modifiers), target, position)
        } else {
            self.drag = Some(drag);
            return None;
        };
        frame.consumed = true;
        if target.is_none() && input.activate {
            // Keys can't point at nothing.
            frame.events.push(cancelled(&drag));
            return Some(left);
        }
        if target.is_some() {
            self.set_focus_internal(target, frame);
            self.dropped = Some(drag.source);
        }
        frame.events.push(UiEvent::Dropped {
            source: drag.source,
            target,
            payload: drag.payload,
            button,
            path: drag.path,
            position,
            modifiers,
            carried: true,
        });
        Some(left)
    }

    /// Starts, updates and ends drags.
    pub(crate) fn drag_and_drop(&mut self, input: &UiInput, frame: &mut UiFrame) {
        let pointer = input.pointer.filter(|pointer| pointer.finite());
        let modifiers = input.active_modifiers();
        self.start_drag(input, pointer, frame);
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        frame.consumed = true;
        frame.consumed_pointer = true;
        if input.cancel || !self.can_go_on(&drag) {
            frame.events.push(cancelled(&drag));
            return;
        }
        let over = if let Some(pointer) = pointer.filter(|_| !drag.carried || self.pointer_active) {
            drag.pointer = pointer;
            self.drop_target_at(pointer, drag.payload)
        } else if drag.carried {
            let size = self.entry_rect(drag.source).unwrap_or(Rect::ZERO);
            if let Some(rect) = self.focus.and_then(|id| self.entry_rect(id)) {
                // Beside it, so that both can be seen.
                let aside = Vec2::new(size.width * 0.3, size.height * -0.3);
                drag.pointer = rect.center() + aside;
            }
            self.focused_target(drag.payload)
        } else {
            None
        };
        if over != drag.over {
            if let Some(old) = drag.over {
                frame.events.push(UiEvent::DragLeft {
                    target: old,
                    payload: drag.payload,
                });
            }
            if let Some(new) = over {
                frame.events.push(UiEvent::DragEntered {
                    target: new,
                    payload: drag.payload,
                });
                if !drag.path.contains(&new) {
                    drag.path.push(new);
                }
            }
            drag.over = over;
        }
        let state = input.button(drag.button);
        if !drag.carried && (state.released || !state.down) {
            // Let go of where it was taken, it waits for the next click.
            let still_there = pointer.is_some_and(|pointer| {
                let rect = self.entry_rect(drag.source);
                rect.is_some_and(|rect| rect.contains(pointer))
            });
            if still_there && self.can_carry(drag.source, drag.button) {
                drag.carried = true;
            } else {
                frame.events.push(UiEvent::Dropped {
                    source: drag.source,
                    target: drag.over,
                    payload: drag.payload,
                    button: drag.button,
                    path: drag.path,
                    position: drag.pointer,
                    modifiers,
                    carried: false,
                });
                return;
            }
        }
        self.drag = Some(drag);
    }

    /// Whether the source of a drag is still there and gets input.
    fn can_go_on(&self, drag: &DragState) -> bool {
        let source = self.nodes.get(&drag.source);
        source.is_some_and(|n| n.drag_source.is_some() || !self.click_to_carry)
            && self.modal_allows(drag.source)
    }

    /// Whether a click with `button` picks up `source`.
    fn can_carry(&self, source: NodeId, button: PointerButton) -> bool {
        let node = self.nodes.get(&source);
        self.click_to_carry && clicks(button) && node.is_some_and(|n| !n.widget.focusable())
    }

    /// Makes a drag of a press on a drag source, once the pointer has moved or
    /// the button is up again.
    fn start_drag(&mut self, input: &UiInput, pointer: Option<Vec2>, frame: &mut UiFrame) {
        let Some(press) = self.drag_candidate else {
            return;
        };
        let (source, button) = (press.id, press.button);
        let state = input.button(button);
        let payload = self.nodes.get(&source).and_then(|node| node.drag_source);
        let (Some(payload), Some(pointer)) = (payload, pointer) else {
            self.drag_candidate = None;
            return;
        };
        let moved = (pointer.x - press.at.x).hypot(pointer.y - press.at.y);
        let moved = moved >= DRAG_THRESHOLD * self.scale;
        let carried = !state.down;
        if state.down && !moved {
            return;
        }
        self.drag_candidate = None;
        if carried && (moved || !self.can_carry(source, button)) {
            return;
        }
        self.begin_drag(source, payload, button, carried);
        if carried {
            self.pointer_active = true;
            self.set_focus_internal(Some(source), frame);
        }
        frame.events.push(UiEvent::DragStarted {
            source,
            payload,
            button,
            modifiers: press.modifiers,
        });
    }
}

fn accepts(node: &UiNode, payload: DragPayload) -> bool {
    let target = node.drop_target.as_ref();
    node.enabled && target.is_some_and(|target| target.accepts(payload))
}

fn cancelled(drag: &DragState) -> UiEvent {
    UiEvent::DragCancelled {
        source: drag.source,
        payload: drag.payload,
    }
}

/// The button that Enter with these modifiers stands for.
fn key_button(modifiers: Modifiers) -> PointerButton {
    if modifiers.control || modifiers.super_key {
        PointerButton::Secondary
    } else {
        PointerButton::Primary
    }
}
