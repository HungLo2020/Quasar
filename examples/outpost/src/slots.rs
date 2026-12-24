//! Slots on the screen, and the rules for dragging stacks between them.
//!
//! Quasar's `UiDrag` and `UiDrop` say what was picked up and where it was put
//! down. What that does to a stack is decided here:
//!
//! - The left button takes a stack, the right one half of it.
//! - A stack put on others of the same joins them. On something else, a whole
//!   stack changes places with it.
//! - The right button puts down one and keeps the rest at the mouse.
//! - With Shift a stack goes to the other slots on the screen.
//! - Outside the menu, things are thrown away.
//!
//! What is picked up stays in its [`Inventory`] until it is put down, so
//! nothing is lost when the menu closes in between.
use crate::items::{Inventory, ItemKinds, ItemStack};
use quasar::ecs::prelude::*;
use quasar::prelude::*;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Width and height of a slot, in points.
pub const SLOT_SIZE: f32 = 56.0;
/// Behind what is in a slot.
pub const SLOT_COLOR: [f32; 4] = [0.2, 0.22, 0.28, 0.9];
/// The kind of the things that are dragged.
const ITEM: &str = "item";

/// Slots of an [`Inventory`], in the `UiPanel` beside it: a backpack, a
/// chest, a hotbar.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slots {
    /// The name of the entity with the inventory.
    pub of: String,
    /// That entity itself, instead of its name: the chest just opened.
    #[serde(skip)]
    pub entity: Option<Entity>,
    /// The first slot to show.
    pub first: u32,
    /// How many; 0 is all from the first.
    pub count: u32,
    /// The one in the player's hand has a line around it.
    #[serde(skip)]
    pub selected: Option<u32>,
    pub color: [f32; 4],
}

impl Default for Slots {
    fn default() -> Self {
        Self {
            of: String::new(),
            entity: None,
            first: 0,
            count: 0,
            selected: None,
            color: SLOT_COLOR,
        }
    }
}

impl Slots {
    /// The slots shown, in an inventory of `size`.
    fn range(&self, size: u32) -> Range<u32> {
        let end = match self.count {
            0 => size,
            count => size.min(self.first + count),
        };
        self.first.min(end)..end
    }
}

/// One slot, below its [`Slots`].
#[derive(Component, Clone, Copy, Debug)]
pub struct Slot {
    pub inventory: Entity,
    pub slot: u32,
    /// The part that is dragged.
    pub item: Entity,
    /// What stays when half is taken.
    rest: Entity,
}

/// The stack that a part of a slot shows.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct Shows(pub Option<ItemStack>);

/// How many the player has picked up, and from which [`Slot`] (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hand(pub Option<(Entity, u32)>);

/// Someone dragged this out of the menu (a message).
#[derive(Message, Clone, Debug)]
pub struct Thrown(pub ItemStack);

/// The picture of a stack and how many it is, for a panel of the size of a
/// slot.
pub fn item_look(stack: &ItemStack, kinds: &ItemKinds) -> (impl Bundle, impl Bundle) {
    let kind = kinds.get(&stack.item).cloned().unwrap_or_default();
    let picture = UiPicture {
        area: kind.area,
        smooth: kind.smooth,
        ..UiPicture::new(kind.image)
    };
    let size = SLOT_SIZE * 0.76;
    let middle = UiPlace::at(UiAnchor::Center).with_size(size, size);
    let count = match stack.count {
        1 => String::new(),
        n => n.to_string(),
    };
    let corner = UiPlace::at(UiAnchor::BottomRight).with_offset(-5.0, -1.0);
    let count = UiLabel::new(count).with_size(16.0).with_shadow();
    ((picture, middle), (count, corner))
}

/// `Frame`: as many slots below each [`Slots`] as it shows.
pub fn add_slots(
    groups: Query<(Entity, &Slots, Option<&Children>)>,
    inventories: Query<(Entity, &Inventory, Option<&Name>)>,
    slots: Query<&Slot>,
    mut commands: Commands,
) {
    for (entity, group, children) in &groups {
        let named = |(_, _, name): &(Entity, &Inventory, Option<&Name>)| {
            name.is_some_and(|n| n.as_str() == group.of)
        };
        let inventory = match group.entity {
            Some(entity) => inventories.get(entity).ok(),
            None => inventories.iter().find(named),
        };
        let wanted = inventory.map(|(e, i, _)| (e, group.range(i.size)));
        let there = children.into_iter().flatten();
        let there: Vec<_> = there.filter_map(|c| slots.get(*c).ok()).collect();
        let is_right = match &wanted {
            Some((of, range)) => {
                let same = |(s, i): (&&Slot, u32)| (s.inventory, s.slot) == (*of, i);
                there.len() == range.len() && there.iter().zip(range.clone()).all(same)
            }
            None => there.is_empty(),
        };
        if is_right {
            continue;
        }
        commands.entity(entity).despawn_related::<Children>();
        for (inventory, slot) in wanted.into_iter().flat_map(|(e, r)| r.map(move |i| (e, i))) {
            add_slot(&mut commands, entity, inventory, slot);
        }
    }
}

fn add_slot(commands: &mut Commands, group: Entity, inventory: Entity, slot: u32) {
    let part = || {
        let panel = UiPanel::invisible(UiLayout::Free);
        (panel, UiPlace::everywhere(), Shows::default())
    };
    let rest = commands.spawn(part()).id();
    let item = commands.spawn((part(), UiDrag::new(ITEM))).id();
    let panel = UiPanel {
        radius: 6.0,
        border_color: [1.0, 1.0, 1.0, 0.95],
        ..UiPanel::invisible(UiLayout::Free)
    };
    let place = UiPlace::default().with_size(SLOT_SIZE, SLOT_SIZE);
    let slot = Slot {
        inventory,
        slot,
        item,
        rest,
    };
    commands
        .spawn((slot, panel, place, UiDrop::of(ITEM), UiTip::default()))
        .insert(ChildOf(group))
        .add_children(&[rest, item]);
}

/// End of `Frame`: what is in the slots. What is in the hand is shown by the
/// part that is dragged.
#[allow(clippy::type_complexity)]
pub fn show(
    hand: Res<Hand>,
    kinds: Res<ItemKinds>,
    inventories: Query<&Inventory>,
    groups: Query<&Slots>,
    mut slots: Query<(Entity, &Slot, &ChildOf, &mut UiPanel, &mut UiTip)>,
    mut parts: Query<(&mut Shows, &mut UiPlace)>,
    mut commands: Commands,
) {
    for (entity, slot, group, mut panel, mut tip) in &mut slots {
        let (Ok(inventory), Ok(group)) =
            (inventories.get(slot.inventory), groups.get(group.parent()))
        else {
            continue;
        };
        let selected = group.selected == Some(slot.slot);
        let look = UiPanel {
            color: group.color,
            border: if selected { 3.0 } else { 0.0 },
            ..panel.clone()
        };
        panel.set_if_neq(look);
        let stack = inventory.get(slot.slot);
        tip.set_if_neq(stack.map_or_else(UiTip::default, |stack| {
            let about = kinds.get(&stack.item).map_or("", |k| &k.tip);
            UiTip::new(kinds.name(&stack.item), about)
        }));
        let there = stack.map_or(0, |s| s.count);
        let taken = match hand.0 {
            Some((from, count)) if from == entity => count.min(there),
            _ => there,
        };
        for (part, count) in [(slot.item, taken), (slot.rest, there - taken)] {
            let Ok((mut shows, mut place)) = parts.get_mut(part) else {
                continue;
            };
            let stack = stack.filter(|_| count > 0).map(|stack| ItemStack {
                count,
                ..stack.clone()
            });
            if place.hidden != stack.is_none() {
                place.hidden = stack.is_none();
            }
            if !shows.set_if_neq(Shows(stack)) {
                continue;
            }
            let mut part = commands.entity(part);
            part.despawn_related::<Children>();
            if let Some(stack) = &shows.0 {
                let (picture, count) = item_look(stack, &kinds);
                part.with_child(picture).with_child(count);
            }
        }
    }
}

/// How many there are in a slot.
fn count(slot: &Slot, inventories: &Query<&mut Inventory>) -> u32 {
    let inventory = inventories.get(slot.inventory).ok();
    let stack = inventory.and_then(|i| i.get(slot.slot));
    stack.map_or(0, |s| s.count)
}

/// Moves up to `count` items to some slots of an inventory, and returns how
/// many went.
fn go(
    from: &Slot,
    (to, slots): (Entity, Range<u32>),
    count: u32,
    swap: bool,
    inventories: &mut Query<&mut Inventory>,
    kinds: &ItemKinds,
) -> u32 {
    let slot = from.slot;
    if to == from.inventory {
        let inventory = inventories.get_mut(to);
        inventory.map_or(0, |mut i| i.move_within(slot, slots, count, swap, kinds))
    } else {
        let both = inventories.get_many_mut([from.inventory, to]);
        both.map_or(0, |[mut from, mut to]| {
            from.move_to(slot, &mut to, slots, count, swap, kinds)
        })
    }
}

/// The other slots in the menu, by their inventories: those of other ones
/// than `from` first, from top to bottom.
fn others(
    from: &Slot,
    screen: &UiScreen,
    groups: &Query<(Entity, &Children), With<Slots>>,
    slots: &Query<&Slot>,
    parents: &Query<&ChildOf>,
) -> Vec<(Entity, Range<u32>)> {
    let mut found: Vec<(bool, f32, Entity, Range<u32>)> = Vec::new();
    for (entity, children) in groups {
        let in_menu = |menu| parents.iter_ancestors(entity).any(|e| e == menu);
        let shown: Vec<_> = children.iter().filter_map(|c| slots.get(c).ok()).collect();
        if let (Some(first), Some(last)) = (shown.first(), shown.last())
            && let Some(rect) = screen.rect(entity)
            && screen.menu().is_none_or(in_menu)
        {
            let (of, range) = (first.inventory, first.slot..last.slot + 1);
            if of != from.inventory || !range.contains(&from.slot) {
                found.push((of == from.inventory, rect.y, of, range));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    found
        .into_iter()
        .map(|(_, _, of, range)| (of, range))
        .collect()
}

/// `Input`, after the UI: does what someone drags.
#[allow(clippy::too_many_arguments)]
pub fn carry(
    mut drags: MessageReader<UiDragged>,
    kinds: Res<ItemKinds>,
    mut inventories: Query<&mut Inventory>,
    groups: Query<(Entity, &Children), With<Slots>>,
    slots: Query<&Slot>,
    parents: Query<&ChildOf>,
    mut screen: ResMut<UiScreen>,
    mut hand: ResMut<Hand>,
    mut thrown: MessageWriter<Thrown>,
) {
    for drag in drags.read().filter(|d| d.kind == ITEM) {
        let Ok(place) = parents.get(drag.entity).map(ChildOf::parent) else {
            hand.0 = None;
            continue;
        };
        let Ok(from) = slots.get(place).copied() else {
            continue;
        };
        let there = count(&from, &inventories);
        match drag.step {
            UiDragStep::PickedUp if drag.shift => {
                for to in others(&from, &screen, &groups, &slots, &parents) {
                    let left = count(&from, &inventories);
                    go(&from, to, left, false, &mut inventories, &kinds);
                }
                screen.let_go();
            }
            UiDragStep::PickedUp if drag.secondary => hand.0 = Some((place, there.div_ceil(2))),
            UiDragStep::PickedUp => hand.0 = Some((place, there)),
            UiDragStep::LetGo => hand.0 = None,
            UiDragStep::PutDown { on, at, carried } => {
                let Some((_, held)) = hand.0.take() else {
                    continue;
                };
                let held = held.min(there);
                // Those that are dragged with the right button all go.
                let one = carried && drag.secondary;
                let count = if one { held.min(1) } else { held };
                let to = on.and_then(|on| slots.get(on).ok().copied());
                let went = match to {
                    // Back where they came from.
                    Some(to) if (to.inventory, to.slot) == (from.inventory, from.slot) => count,
                    Some(to) => {
                        let to = (to.inventory, to.slot..to.slot + 1);
                        go(&from, to, count, !one, &mut inventories, &kinds)
                    }
                    // Beside the menu.
                    None if screen.at(at[0], at[1]).is_none() => {
                        let mut inventory = inventories.get_mut(from.inventory);
                        let taken = inventory
                            .as_mut()
                            .ok()
                            .and_then(|i| i.take(from.slot, count));
                        thrown.write_batch(taken.map(Thrown));
                        count
                    }
                    None => continue,
                };
                if one && held > went && screen.pick_up(drag.entity) {
                    hand.0 = Some((place, held - went));
                }
            }
        }
    }
}
