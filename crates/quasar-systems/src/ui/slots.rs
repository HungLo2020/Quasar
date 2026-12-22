//! Taking items out of slots and putting them into others, and the tips.
//!
//! What is picked up stays in its slot until it is put down. So nothing is
//! lost when a menu closes in between, and only a [`MoveItems`] ever changes
//! an inventory.
use super::tree::{Kind, Spec};
use super::{UiEntities, UiScreen};
use quasar_components::items::{DropItems, Inventory, ItemKinds, ItemStack, MoveItems};
use quasar_ecs::prelude::*;
use quasar_ui::{Modifiers, NodeId, PointerButton, UiInputEvent, UiKey, Vec2};
use std::ops::Range;

/// How long the mouse is on something before its tip shows, in seconds.
const TIP_DELAY: f32 = 0.35;

/// A slot of an entity's [`Inventory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotAt {
    pub entity: Entity,
    pub slot: u32,
}

/// Items on their way: they are drawn at the mouse, not in their slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldItems {
    pub from: SlotAt,
    pub count: u32,
    /// The button that took them is still down.
    pub(super) dragged: bool,
}

/// What the slots want done.
#[derive(Debug, Default)]
pub(super) struct Wishes {
    pub moves: Vec<MoveItems>,
    pub drops: Vec<DropItems>,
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

fn stack<'a>(entities: &'a UiEntities, at: SlotAt) -> Option<&'a ItemStack> {
    entities.inventory(at.entity)?.get(at.slot)
}

impl UiScreen {
    /// The items someone has picked up and not put down yet.
    pub fn held(&self) -> Option<HeldItems> {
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

    /// The parts at a point, front to back.
    fn under(&self, point: Vec2) -> impl Iterator<Item = usize> + '_ {
        let entries = self.ui.layout_entries().iter().rev();
        entries
            .filter(move |e| e.clip.contains(point) && e.rect.contains(point))
            .filter_map(|e| self.nodes.iter().position(|n| *n == e.id))
            .filter(|i| self.reachable(*i))
    }

    fn hit(&self, point: Vec2) -> Hit {
        for index in self.under(point) {
            match &self.specs[index].kind {
                Kind::Slot(s) => return s.at.map_or(Hit::Ui, Hit::Slot),
                Kind::Panel(p) if p.color[3] <= 0.0 => {}
                _ => return Hit::Ui,
            }
        }
        Hit::Nothing
    }

    /// The slot of an inventory the keyboard is on.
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

    /// Lets go of what is not there any more.
    pub(super) fn check_held(&mut self, entities: &UiEntities) {
        let Some(held) = &mut self.held else { return };
        let there = stack(entities, held.from).map_or(0, |s| s.count);
        held.count = held.count.min(there);
        let from = held.from;
        let count = held.count;
        let shown = (self.specs.iter().enumerate()).any(|(i, s)| {
            matches!(&s.kind, Kind::Slot(s) if s.at == Some(from)) && self.reachable(i)
        });
        if count == 0 || !shown {
            self.held = None;
        }
    }

    fn touch(&mut self, at: SlotAt, how: Touch, entities: &UiEntities, wishes: &mut Wishes) {
        let Some(held) = self.held else {
            let Some(there) = stack(entities, at) else {
                return;
            };
            let count = match how {
                Touch::Whole => there.count,
                Touch::Part => there.count.div_ceil(2),
                Touch::Send => return self.send(at, there, entities, wishes),
            };
            self.held = Some(HeldItems {
                from: at,
                count,
                dragged: false,
            });
            return;
        };
        let mut put = |slots, count| {
            wishes.moves.push(MoveItems {
                from: held.from.entity,
                slot: held.from.slot,
                to: at.entity,
                slots,
                count,
            });
        };
        let slots = at.slot..at.slot + 1;
        if how != Touch::Part {
            self.held = None;
            if at != held.from {
                put(slots, held.count);
            }
            return;
        }
        if at != held.from {
            let fits = stack(entities, held.from).is_some_and(|s| {
                let to = entities.inventory(at.entity);
                to.is_some_and(|to| to.room(at.slot, s, entities.kinds()) > 0)
            });
            if !fits {
                return;
            }
            put(slots, 1);
        }
        self.held = (held.count > 1).then_some(HeldItems {
            count: held.count - 1,
            ..held
        });
    }

    /// To the other groups of slots on the screen: those of other
    /// inventories first.
    fn send(&self, at: SlotAt, stack: &ItemStack, entities: &UiEntities, wishes: &mut Wishes) {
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
        for group in groups {
            let room = |to: &Inventory, slot| to.room(slot, stack, entities.kinds()) > 0;
            // Something else in the way must not change places with it.
            let to = entities.inventory(group.of);
            if to.is_some_and(|to| group.slots.clone().any(|s| room(to, s))) {
                wishes.moves.push(MoveItems {
                    from: at.entity,
                    slot: at.slot,
                    to: group.of,
                    slots: group.slots,
                    count: stack.count,
                });
            }
        }
    }

    /// Does what `events` do to slots, and takes out those that are only for
    /// them.
    pub(super) fn touch_slots(
        &mut self,
        events: &mut Vec<UiInputEvent>,
        modifiers: Modifiers,
        entities: &UiEntities,
    ) -> Wishes {
        let mut wishes = Wishes::default();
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
        wishes: &mut Wishes,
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
                    let count = if how == Touch::Part { 1 } else { held.count };
                    wishes.drops.push(DropItems {
                        from: held.from.entity,
                        slot: held.from.slot,
                        count,
                    });
                    self.held = (held.count > count).then_some(HeldItems {
                        count: held.count - count,
                        ..held
                    });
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

/// `Input`, after the UI: moves items.
pub(super) fn move_items(
    mut moves: MessageReader<MoveItems>,
    mut inventories: Query<&mut Inventory>,
    kinds: Option<Res<ItemKinds>>,
) {
    let none = ItemKinds::default();
    let kinds = kinds.as_deref().unwrap_or(&none);
    for wish in moves.read() {
        wish.apply(&mut inventories, kinds);
    }
}
