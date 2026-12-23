//! Taking stacks out of slots and putting them into others, and the tips.
//!
//! What is picked up stays in its slot until it is put down. So nothing is
//! lost when a menu closes in between. Nothing here changes a stack: the game
//! does what a [`UiStackMove`] asks for.
use super::tree::{Kind, Spec};
use super::{UiEntities, UiScreen};
use quasar_components::ui::{UiStack, UiStackMove};
use quasar_ecs::prelude::*;
use quasar_ui::{Modifiers, NodeId, PointerButton, UiInputEvent, UiKey, Vec2};
use std::ops::Range;

/// How long the mouse is on something before its tip shows, in seconds.
const TIP_DELAY: f32 = 0.35;

/// A slot of an entity's [`UiStacks`](quasar_components::ui::UiStacks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotAt {
    pub entity: Entity,
    pub slot: u32,
}

/// A stack on its way: it is drawn at the mouse, not in its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldStack {
    pub from: SlotAt,
    pub count: u32,
    /// How many there were in the slot when last looked at.
    there: u32,
    /// The button that took them is still down.
    pub(super) dragged: bool,
}

/// What is at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Slot(SlotAt),
    Ui,
    Nothing,
}

/// Which tip shows, or soon will.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tip {
    of: Option<(Entity, u32)>,
    time: f32,
}

/// What someone does to a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Touch {
    /// All of it.
    Whole,
    /// Half to take, one to put down.
    Part,
    /// Off to the other slots on the screen.
    Send,
}

impl Touch {
    fn with(modifiers: Modifiers) -> Self {
        if modifiers.shift {
            Self::Send
        } else if modifiers.control || modifiers.super_key {
            Self::Part
        } else {
            Self::Whole
        }
    }
}

fn stack<'a>(entities: &'a UiEntities, at: SlotAt) -> Option<&'a UiStack> {
    entities.stacks(at.entity)?.get(at.slot)
}

impl UiScreen {
    /// The stack someone has picked up and not put down yet.
    pub fn held(&self) -> Option<HeldStack> {
        self.held
    }

    /// Puts what is held back where it came from.
    pub fn let_go(&mut self) {
        self.held = None;
    }

    /// Whether a part of the UI gets input: with a menu open, only what is
    /// in it.
    fn reachable(&self, mut index: usize) -> bool {
        let Some(menu) = self.ui.modal() else {
            return true;
        };
        loop {
            if self.nodes[index] == menu {
                return true;
            }
            match self.specs[index].parent {
                Some(parent) => index = parent,
                None => return false,
            }
        }
    }

    /// The parts at a point that get input, front to back.
    fn under(&self, point: Vec2) -> impl Iterator<Item = usize> + '_ {
        self.all_under(point).filter(|i| self.reachable(*i))
    }

    fn all_under(&self, point: Vec2) -> impl Iterator<Item = usize> + '_ {
        let entries = self.ui.layout_entries().iter().rev();
        entries
            .filter(move |e| e.clip.contains(point) && e.rect.contains(point))
            .filter_map(|e| self.nodes.iter().position(|n| *n == e.id))
    }

    fn hit(&self, point: Vec2) -> Hit {
        for index in self.under(point) {
            match &self.specs[index].kind {
                Kind::Slot(s) => return s.at.map_or(Hit::Ui, Hit::Slot),
                Kind::Panel(p) if p.color[3] <= 0.0 => {}
                _ => return Hit::Ui,
            }
        }
        // Whoever aims at a slot beside the menu doesn't want to throw
        // things away.
        let slot = |i: usize| matches!(self.specs[i].kind, Kind::Slot(_));
        if self.all_under(point).any(slot) {
            return Hit::Ui;
        }
        Hit::Nothing
    }

    /// The slot the keyboard is on.
    pub(super) fn focused_slot(&self) -> Option<SlotAt> {
        match &self.spec(self.ui.focused()?)?.kind {
            Kind::Slot(s) => s.at,
            _ => None,
        }
    }

    pub(super) fn spec(&self, id: NodeId) -> Option<&Spec> {
        let index = self.nodes.iter().position(|n| *n == id)?;
        self.specs.get(index)
    }

    /// Lets go of what is not there any more: put down, or taken away.
    pub(super) fn check_held(&mut self, entities: &UiEntities) {
        let Some(held) = &mut self.held else { return };
        let there = stack(entities, held.from).map_or(0, |s| s.count);
        let gone = held.there.saturating_sub(there);
        held.count = held.count.saturating_sub(gone).min(there);
        held.there = there;
        let from = held.from;
        let count = held.count;
        let shown = (self.specs.iter().enumerate()).any(|(i, s)| {
            matches!(&s.kind, Kind::Slot(s) if s.at == Some(from)) && self.reachable(i)
        });
        if count == 0 || !shown {
            self.held = None;
        }
    }

    fn touch(
        &mut self,
        at: SlotAt,
        how: Touch,
        entities: &UiEntities,
        wishes: &mut Vec<UiStackMove>,
    ) {
        let Some(held) = self.held else {
            let Some(there) = stack(entities, at) else {
                return;
            };
            let count = match how {
                Touch::Whole => there.count,
                Touch::Part => there.count.div_ceil(2),
                Touch::Send => return self.send(at, there.count, wishes),
            };
            self.held = Some(HeldStack {
                from: at,
                count,
                there: there.count,
                dragged: false,
            });
            return;
        };
        if at == held.from {
            let count = if how == Touch::Part {
                held.count - 1
            } else {
                0
            };
            self.held = (count > 0).then_some(HeldStack { count, ..held });
            return;
        }
        let whole = how != Touch::Part;
        wishes.push(UiStackMove {
            from: held.from.entity,
            slot: held.from.slot,
            to: Some(at.entity),
            slots: at.slot..at.slot + 1,
            count: if whole { held.count } else { 1 },
            swap: whole,
        });
        // One of them is still held until it is gone from its slot: the game
        // may not take it there.
        if whole {
            self.held = None;
        }
    }

    /// To the other groups of slots on the screen: those of other
    /// entities first.
    fn send(&self, at: SlotAt, count: u32, wishes: &mut Vec<UiStackMove>) {
        /// The slots of one entity of the UI.
        struct Group {
            by: Entity,
            of: Entity,
            slots: Range<u32>,
        }
        let mut groups: Vec<Group> = Vec::new();
        for (index, spec) in self.specs.iter().enumerate() {
            let Kind::Slot(shown) = &spec.kind else {
                continue;
            };
            let Some(slot) = shown.at.filter(|_| self.reachable(index)) else {
                continue;
            };
            match groups.last_mut() {
                Some(g) if g.by == spec.entity => g.slots.end = slot.slot + 1,
                _ => groups.push(Group {
                    by: spec.entity,
                    of: slot.entity,
                    slots: slot.slot..slot.slot + 1,
                }),
            }
        }
        groups.retain(|g| g.of != at.entity || !g.slots.contains(&at.slot));
        groups.sort_by_key(|g| g.of == at.entity);
        wishes.extend(groups.into_iter().map(|group| UiStackMove {
            from: at.entity,
            slot: at.slot,
            to: Some(group.of),
            slots: group.slots,
            count,
            swap: false,
        }));
    }

    /// Does what `events` do to slots, and takes out those that are only for
    /// them.
    pub(super) fn touch_slots(
        &mut self,
        events: &mut Vec<UiInputEvent>,
        modifiers: Modifiers,
        entities: &UiEntities,
    ) -> Vec<UiStackMove> {
        let mut wishes = Vec::new();
        let mut pointer = self.ui.pointer();
        events.retain(|event| {
            match event {
                UiInputEvent::PointerMoved(to) => pointer = Some(*to),
                UiInputEvent::PointerLeft => pointer = None,
                UiInputEvent::Button { button, pressed } => {
                    let hit = pointer.map_or(Hit::Nothing, |p| self.hit(p));
                    self.click(hit, *button, *pressed, modifiers, entities, &mut wishes);
                }
                UiInputEvent::Key { key, modifiers } => match key {
                    UiKey::Activate => {
                        if let Some(at) = self.focused_slot() {
                            self.touch(at, Touch::with(*modifiers), entities, &mut wishes);
                            return false;
                        }
                    }
                    UiKey::Cancel if self.held.is_some() => {
                        self.held = None;
                        return false;
                    }
                    _ => {}
                },
                _ => {}
            }
            true
        });
        wishes
    }

    fn click(
        &mut self,
        hit: Hit,
        button: PointerButton,
        pressed: bool,
        modifiers: Modifiers,
        entities: &UiEntities,
        wishes: &mut Vec<UiStackMove>,
    ) {
        let how = match button {
            PointerButton::Primary if modifiers.shift => Touch::Send,
            PointerButton::Primary => Touch::Whole,
            PointerButton::Secondary => Touch::Part,
            _ => return,
        };
        let before = self.held;
        let dragged = before.is_some_and(|h| h.dragged);
        // Dragged ones are put down when the button comes up, all of them.
        // Let go of where they were taken, they wait for the next click.
        let how = if dragged { Touch::Whole } else { how };
        if pressed == dragged {
            return;
        }
        match hit {
            Hit::Slot(at) if dragged && before.is_some_and(|h| h.from == at) => {
                if let Some(held) = &mut self.held {
                    held.dragged = false;
                }
            }
            Hit::Slot(at) => {
                self.touch(at, how, entities, wishes);
                if let (None, Some(held)) = (before, &mut self.held) {
                    held.dragged = true;
                }
            }
            Hit::Ui if dragged => self.held = None,
            Hit::Ui => {}
            Hit::Nothing => {
                if let Some(held) = before {
                    let whole = how != Touch::Part;
                    wishes.push(UiStackMove {
                        from: held.from.entity,
                        slot: held.from.slot,
                        to: None,
                        slots: 0..0,
                        count: if whole { held.count } else { 1 },
                        swap: false,
                    });
                    if whole {
                        self.held = None;
                    }
                }
            }
        }
    }

    /// Finds out whose tip to show.
    pub(super) fn update_tip(&mut self, dt: f32) {
        let index = if self.held.is_some() {
            None
        } else if self.keys {
            let focused = self.ui.focused();
            focused.and_then(|id| self.nodes.iter().position(|n| *n == id))
        } else {
            let pointer = self.ui.pointer().filter(|_| self.pointer_over_any);
            pointer.and_then(|p| self.under(p).next())
        };
        // Its own, or that of the panel it is in.
        let mut index = index;
        while let Some(i) = index
            && self.specs[i].tip.is_none()
        {
            index = self.specs[i].parent;
        }
        let of = index.map(|i| (self.specs[i].entity, self.specs[i].part));
        if of == self.tip.of {
            self.tip.time += dt;
        } else {
            // From one tip to the next there is no wait.
            let time = if of.is_some() && self.tip.time >= TIP_DELAY {
                TIP_DELAY
            } else {
                0.0
            };
            self.tip = Tip { of, time };
        }
    }

    /// The part whose tip shows now.
    pub(super) fn tip(&self) -> Option<usize> {
        let of = self.tip.of.filter(|_| self.tip.time >= TIP_DELAY)?;
        let mut specs = self.specs.iter();
        specs.position(|s| (s.entity, s.part) == of)
    }
}
