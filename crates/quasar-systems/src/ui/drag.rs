//! Drag and drop between entities. `quasar-ui` does the dragging; here its
//! events become messages.
use super::UiScreen;
use quasar_components::ui::{UiDragStep, UiDragged};
use quasar_ecs::prelude::*;
use quasar_ui::{Modifiers, NodeId, PointerButton, UiEvent};

impl UiScreen {
    /// What someone is dragging: the entity with the
    /// [`UiDrag`](quasar_components::ui::UiDrag).
    pub fn dragged(&self) -> Option<Entity> {
        let source = self.ui.drag()?.source;
        self.entity(source)
    }

    /// Picks something up for the player, as a click does, without a message.
    /// To keep it at the mouse when only a part of it was put down, call this
    /// after [`UiDragStep::PutDown`]. Returns whether it is there and has a
    /// [`UiDrag`](quasar_components::ui::UiDrag).
    pub fn pick_up(&mut self, entity: Entity) -> bool {
        let done = self
            .node(entity)
            .is_some_and(|id| self.ui.pick_up(id).is_ok());
        if done {
            self.note_drag();
        }
        done
    }

    /// Puts what is dragged back in its place, without a message.
    pub fn let_go(&mut self) {
        self.ui.cancel_drag();
        self.dragged = None;
    }

    pub(super) fn focus_is_draggable(&self) -> bool {
        let focused = self.ui.focused().and_then(|id| self.ui.node(id));
        focused.is_some_and(|node| node.drag_source.is_some())
    }

    fn note_drag(&mut self) {
        self.dragged = self.ui.drag().and_then(|drag| {
            let kind = self.drag_kinds.name(drag.payload.kind).to_owned();
            Some((Entity::try_from_bits(drag.payload.id)?, kind))
        });
    }

    /// The message for an event of a drag.
    pub(super) fn drag_message(&mut self, event: &UiEvent) -> Option<UiDragged> {
        let secondary = |button: &PointerButton| *button == PointerButton::Secondary;
        let entity = |id: &NodeId| self.entity(*id);
        let (payload, step, secondary, modifiers) = match event {
            UiEvent::DragStarted {
                payload,
                button,
                modifiers,
                ..
            } => (payload, UiDragStep::PickedUp, secondary(button), *modifiers),
            UiEvent::Dropped {
                target,
                payload,
                button,
                position,
                modifiers,
                carried,
                ..
            } => {
                let step = UiDragStep::PutDown {
                    on: target.as_ref().and_then(entity),
                    at: [position.x, position.y],
                    carried: *carried,
                };
                (payload, step, secondary(button), *modifiers)
            }
            UiEvent::DragCancelled { payload, .. } => {
                (payload, UiDragStep::LetGo, false, Modifiers::NONE)
            }
            _ => return None,
        };
        let entity = Entity::try_from_bits(payload.id)?;
        let kind = self.drag_kinds.name(payload.kind).to_owned();
        self.dragged = (step == UiDragStep::PickedUp).then(|| (entity, kind.clone()));
        Some(UiDragged {
            entity,
            kind,
            step,
            secondary,
            shift: modifiers.shift,
        })
    }

    /// The message for something dragged that is no longer on the screen.
    pub(super) fn lost_drag(&mut self) -> Option<UiDragged> {
        let gone = self.dragged.take_if(|_| self.ui.drag().is_none());
        gone.map(|(entity, kind)| UiDragged {
            entity,
            kind,
            step: UiDragStep::LetGo,
            secondary: false,
            shift: false,
        })
    }
}
