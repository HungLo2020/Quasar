//! What the player carries: eight slots, how they look in the bar, and what
//! dragging does.
use crate::{BAR, Player};
use quasar::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// What there is to know about an item.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemKind {
    pub name: String,
    pub tip: String,
    /// A picture, and the part of it in pixels: left, top, width and height.
    pub image: String,
    pub area: [f32; 4],
}

/// The items by name, from `assets/items.json` (a resource).
#[derive(Resource, Clone, Debug, Default, Deserialize)]
#[serde(transparent)]
pub struct ItemKinds(pub BTreeMap<String, ItemKind>);

impl ItemKinds {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }
}

/// A number of the same item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemStack {
    pub item: String,
    pub count: u32,
}

/// Slots with items in them. There is one for each kind of item, so
/// everything fits.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Inventory {
    pub stacks: Vec<Option<ItemStack>>,
}

impl Inventory {
    /// What is in a slot.
    pub fn get(&self, slot: u32) -> Option<&ItemStack> {
        self.stacks.get(slot as usize)?.as_ref()
    }

    pub fn count(&self, item: &str) -> u32 {
        let stacks = self.stacks.iter().flatten();
        stacks.filter(|s| s.item == item).map(|s| s.count).sum()
    }

    /// Adds one of an item: with the others, or in an empty slot.
    pub fn add(&mut self, item: &str) {
        let same = |s: &Option<ItemStack>| s.as_ref().is_some_and(|s| s.item == item);
        let slot = self.stacks.iter().position(same);
        let Some(slot) = slot.or_else(|| self.stacks.iter().position(Option::is_none)) else {
            return;
        };
        let count = self.stacks[slot].as_ref().map_or(0, |s| s.count) + 1;
        let item = item.to_owned();
        self.stacks[slot] = Some(ItemStack { item, count });
    }

    /// Takes one item out of a slot.
    pub fn take(&mut self, slot: u32) {
        if let Some(stack) = self.stacks.get_mut(slot as usize) {
            *stack = stack.take().filter(|s| s.count > 1).map(|s| ItemStack {
                count: s.count - 1,
                ..s
            });
        }
    }
}

/// A slot in the bar, and what of it is dragged.
#[derive(Component, Clone, Copy, Debug)]
pub struct Slot {
    pub index: u32,
    item: Entity,
}

/// The stack that a slot shows.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct Shows(Option<ItemStack>);

/// `Startup`: puts the slots in the bar.
pub fn add_slots(bars: Query<(Entity, &Name), With<UiPanel>>, mut commands: Commands) {
    for (bar, _) in bars.iter().filter(|(_, n)| n.as_str() == "hotbar") {
        for index in 0..BAR {
            let item = (
                UiPanel::invisible(UiLayout::Free),
                UiPlace::everywhere(),
                UiDrag::new("item"),
                Shows::default(),
            );
            let item = commands.spawn(item).id();
            let panel = UiPanel {
                color: [0.2, 0.22, 0.28, 0.9],
                radius: 6.0,
                border_color: [1.0, 1.0, 1.0, 0.95],
                ..UiPanel::invisible(UiLayout::Free)
            };
            let place = UiPlace::default().with_size(56.0, 56.0);
            let slot = (Slot { index, item }, panel, place, UiTip::default());
            commands
                .spawn((slot, UiDrop::of("item"), ChildOf(bar)))
                .add_child(item);
        }
    }
}

/// `Input`, after the UI: a stack that is dragged to another slot changes
/// places with what is there.
pub fn carry(
    mut drags: MessageReader<UiDragged>,
    slots: Query<&Slot>,
    mut inventories: Query<&mut Inventory>,
) {
    for drag in drags.read() {
        if let UiDragStep::PutDown { on: Some(on), .. } = drag.step
            && let Some(from) = slots.iter().find(|s| s.item == drag.entity)
            && let Ok(to) = slots.get(on)
        {
            for mut inventory in &mut inventories {
                let (from, to) = (from.index as usize, to.index as usize);
                inventory.stacks.resize(BAR as usize, None);
                inventory.stacks.swap(from, to);
            }
        }
    }
}

/// End of `Frame`: what is in the slots on the screen.
pub fn show(
    kinds: Res<ItemKinds>,
    players: Query<(&Player, &Inventory)>,
    mut slots: Query<(&Slot, &mut UiPanel, &mut UiTip)>,
    mut items: Query<(&mut Shows, &mut UiPlace)>,
    mut commands: Commands,
) {
    let Some((player, inventory)) = players.iter().next() else {
        return;
    };
    for (slot, mut panel, mut tip) in &mut slots {
        let border = if player.slot == slot.index { 3.0 } else { 0.0 };
        if panel.border != border {
            panel.border = border;
        }
        let stack = inventory.get(slot.index).cloned();
        let Ok((mut shows, mut place)) = items.get_mut(slot.item) else {
            continue;
        };
        if !shows.set_if_neq(Shows(stack.clone())) {
            continue;
        }
        place.hidden = stack.is_none();
        *tip = UiTip::default();
        let mut item = commands.entity(slot.item);
        item.despawn_related::<Children>();
        let Some(stack) = stack else { continue };
        let kind = kinds.0.get(&stack.item).cloned().unwrap_or_default();
        *tip = UiTip::new(kind.name, kind.tip);
        let picture = UiPicture {
            area: kind.area,
            smooth: false,
            ..UiPicture::new(kind.image)
        };
        let middle = UiPlace::at(UiAnchor::Center).with_size(42.0, 42.0);
        let corner = UiPlace::at(UiAnchor::BottomRight).with_offset(-5.0, -1.0);
        let count = match stack.count {
            1 => String::new(),
            n => n.to_string(),
        };
        let count = UiLabel::new(count).with_size(16.0).with_shadow();
        item.with_child((picture, middle))
            .with_child((count, corner));
    }
}
