//! What the player carries: eight slots, and what an item looks like.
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
#[require(UiStacks)]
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

/// `Input`, after the UI: a stack that is dragged changes places with what is
/// there.
pub fn carry(mut moves: MessageReader<UiStackMove>, mut inventories: Query<&mut Inventory>) {
    for wish in moves.read().filter(|w| w.swap && w.to == Some(w.from)) {
        if let Ok(mut inventory) = inventories.get_mut(wish.from) {
            let (from, to) = (wish.slot as usize, wish.slots.start as usize);
            inventory.stacks.swap(from, to);
        }
    }
}

/// End of `Frame`: what the slots on the screen look like.
pub fn show(
    kinds: Res<ItemKinds>,
    mut inventories: Query<(&Inventory, &mut UiStacks), Changed<Inventory>>,
) {
    for (inventory, mut shown) in &mut inventories {
        let look = |stack: &ItemStack| {
            let kind = kinds.0.get(&stack.item).cloned().unwrap_or_default();
            UiStack {
                image: kind.image,
                area: kind.area,
                smooth: false,
                count: stack.count,
                tip: UiTip::new(kind.name, kind.tip),
            }
        };
        let slots = inventory.stacks.iter();
        shown.0 = slots.map(|s| s.as_ref().map(look)).collect();
    }
}
