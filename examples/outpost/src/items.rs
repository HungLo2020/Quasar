//! Items in slots: a backpack, a chest, a hotbar.
//!
//! An [`Inventory`] keeps stacks of them, and none of its functions lose or
//! copy any: what does not fit comes back. [`ItemKinds`] says what an item
//! looks like and how many fit in a slot.
//!
//! ```
//! use outpost::items::*;
//!
//! let kinds = ItemKinds::from_json(r#"{
//!     "wood": { "name": "Wood", "image": "items/wood.png", "stack": 50 }
//! }"#).unwrap();
//! let mut backpack = Inventory::new(2);
//! let left = backpack.add(ItemStack::new("wood", 120), &kinds);
//! assert_eq!(backpack.count("wood"), 100);
//! assert_eq!(left, Some(ItemStack::new("wood", 20)));
//!
//! let mut chest = Inventory::new(20);
//! backpack.move_to(0, &mut chest, 0..20, 30, false, &kinds);
//! assert_eq!((backpack.count("wood"), chest.count("wood")), (70, 30));
//! ```
use quasar::ecs::prelude::*;
use quasar::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

/// A number of the same item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemStack {
    /// The game's name for it.
    pub item: String,
    pub count: u32,
    /// Anything else to know about these: wear, a name someone gave it.
    /// Items only stack with others that have the same.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub data: serde_json::Value,
}

impl ItemStack {
    pub fn new(item: impl Into<String>, count: u32) -> Self {
        Self {
            item: item.into(),
            count,
            ..Self::default()
        }
    }

    pub fn with_data(mut self, data: serde_json::Value) -> Self {
        self.data = data;
        self
    }

    /// Whether these can be in one stack.
    pub fn same(&self, other: &Self) -> bool {
        self.item == other.item && self.data == other.data
    }

    fn of(&self, count: u32) -> Self {
        Self {
            count,
            ..self.clone()
        }
    }

    fn some(self) -> Option<Self> {
        (self.count > 0).then_some(self)
    }
}

/// What there is to know about an item to show and stack it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ItemKind {
    /// What players call it.
    pub name: String,
    /// More to say about it, shown under its name.
    pub tip: String,
    /// A `.png` in the asset folder. Without one its first letters are shown.
    pub image: String,
    /// The part of `image` it is: left, top, width and height in pixels. All
    /// zero is all of it.
    pub area: [f32; 4],
    /// Blend between the picture's pixels; turn it off for pixel art.
    pub smooth: bool,
    /// How many fit in a slot.
    pub stack: u32,
    /// What it counts as ("fuel", "helmet"), for slots that take only some
    /// things. See [`Inventory::only`].
    pub tags: Vec<String>,
}

impl Default for ItemKind {
    fn default() -> Self {
        Self {
            name: String::new(),
            tip: String::new(),
            image: String::new(),
            area: [0.0; 4],
            smooth: true,
            stack: 99,
            tags: Vec::new(),
        }
    }
}

/// The game's items by name (a resource). An item that is not in it has the
/// usual values of [`ItemKind`].
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ItemKinds(pub BTreeMap<String, ItemKind>);

impl ItemKinds {
    pub fn from_json(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }

    /// Reads a JSON file: an object with an [`ItemKind`] for each name.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|json| Self::from_json(&json))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn get(&self, item: &str) -> Option<&ItemKind> {
        self.0.get(item)
    }

    /// How many of an item fit in a slot.
    pub fn stack(&self, item: &str) -> u32 {
        self.get(item)
            .map_or(ItemKind::default().stack, |k| k.stack.max(1))
    }

    /// What players call an item.
    pub fn name<'a>(&'a self, item: &'a str) -> &'a str {
        match self.get(item) {
            Some(kind) if !kind.name.is_empty() => &kind.name,
            _ => item,
        }
    }

    /// Whether an item has one of these names or tags.
    fn is_one_of(&self, item: &str, names: &[String]) -> bool {
        let tags = self.get(item).map_or(&[][..], |k| &k.tags);
        names.iter().any(|n| n == item || tags.contains(n))
    }
}

/// Slots with items in them.
#[derive(Component, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[require(UiStacks)]
pub struct Inventory {
    /// How many slots there are.
    pub size: u32,
    /// What is in them, from slot 0; `None` is an empty slot. The slots
    /// after the last one listed are empty too.
    pub stacks: Vec<Option<ItemStack>>,
    /// Slots that take only some items, by their names or tags: `{"0":
    /// ["fuel"]}`. An empty list is a slot to take from but not to put into,
    /// such as what a furnace has made.
    pub only: BTreeMap<u32, Vec<String>>,
}

impl Default for Inventory {
    fn default() -> Self {
        Self::new(10)
    }
}

impl Inventory {
    pub fn new(size: u32) -> Self {
        Self {
            size,
            stacks: Vec::new(),
            only: BTreeMap::new(),
        }
    }

    /// With these in its first slots.
    pub fn with(mut self, stacks: impl IntoIterator<Item = ItemStack>) -> Self {
        self.stacks = stacks.into_iter().map(ItemStack::some).collect();
        self.size = self.size.max(self.stacks.len() as u32);
        self
    }

    /// Lets a slot take only items with one of these names or tags.
    pub fn with_only<T: Into<String>>(
        mut self,
        slot: u32,
        names: impl IntoIterator<Item = T>,
    ) -> Self {
        let names = names.into_iter().map(Into::into).collect();
        self.only.insert(slot, names);
        self
    }

    /// What is in a slot.
    pub fn get(&self, slot: u32) -> Option<&ItemStack> {
        let stack = self.stacks.get(slot as usize)?.as_ref();
        stack.filter(|s| s.count > 0)
    }

    /// Slots with something in them.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &ItemStack)> {
        (0..self.stacks.len() as u32).filter_map(|i| Some((i, self.get(i)?)))
    }

    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// How many of an item there are in all slots.
    pub fn count(&self, item: &str) -> u32 {
        let stacks = self.iter().filter(|(_, s)| s.item == item);
        stacks.fold(0, |n, (_, s)| n.saturating_add(s.count))
    }

    /// Whether a slot takes this item at all.
    pub fn takes(&self, slot: u32, item: &str, kinds: &ItemKinds) -> bool {
        let only = self.only.get(&slot);
        slot < self.size && only.is_none_or(|names| kinds.is_one_of(item, names))
    }

    /// How many of `stack` a slot has room for now.
    pub fn room(&self, slot: u32, stack: &ItemStack, kinds: &ItemKinds) -> u32 {
        if !self.takes(slot, &stack.item, kinds) {
            return 0;
        }
        let limit = kinds.stack(&stack.item);
        let room = match self.get(slot) {
            None => limit,
            Some(there) if there.same(stack) => limit.saturating_sub(there.count),
            Some(_) => 0,
        };
        room.min(stack.count)
    }

    /// Whether all of `stack` fits.
    pub fn fits(&self, stack: &ItemStack, kinds: &ItemKinds) -> bool {
        let room = (0..self.size).map(|i| u64::from(self.room(i, stack, kinds)));
        room.sum::<u64>() >= stack.count.into()
    }

    fn set(&mut self, slot: u32, stack: Option<ItemStack>) {
        let slot = slot as usize;
        if self.stacks.len() <= slot && stack.is_some() {
            self.stacks.resize(slot + 1, None);
        }
        if let Some(there) = self.stacks.get_mut(slot) {
            *there = stack.and_then(ItemStack::some);
        }
    }

    /// Puts items in a slot. What does not fit comes back.
    #[must_use = "what does not fit comes back"]
    pub fn put(&mut self, slot: u32, stack: ItemStack, kinds: &ItemKinds) -> Option<ItemStack> {
        let room = self.room(slot, &stack, kinds);
        if room > 0 {
            let there = self.get(slot).map_or(0, |s| s.count);
            self.set(slot, Some(stack.of(there + room)));
        }
        stack.of(stack.count - room).some()
    }

    /// Puts items where there is room: first with others of the same, then
    /// in empty slots. What does not fit comes back.
    #[must_use = "what does not fit comes back"]
    pub fn add(&mut self, stack: ItemStack, kinds: &ItemKinds) -> Option<ItemStack> {
        self.add_to(0..self.size, stack, kinds)
    }

    /// As [`add`](Self::add), in some of the slots.
    #[must_use = "what does not fit comes back"]
    pub fn add_to(
        &mut self,
        slots: Range<u32>,
        stack: ItemStack,
        kinds: &ItemKinds,
    ) -> Option<ItemStack> {
        self.add_except(slots, None, stack, kinds)
    }

    fn add_except(
        &mut self,
        slots: Range<u32>,
        except: Option<u32>,
        stack: ItemStack,
        kinds: &ItemKinds,
    ) -> Option<ItemStack> {
        let slots = slots.start..slots.end.min(self.size);
        let mut left = stack.some()?;
        for empty in [false, true] {
            for slot in slots.clone().filter(|s| Some(*s) != except) {
                if self.get(slot).is_none() == empty {
                    left = self.put(slot, left, kinds)?;
                }
            }
        }
        Some(left)
    }

    /// Takes up to `count` items out of a slot.
    pub fn take(&mut self, slot: u32, count: u32) -> Option<ItemStack> {
        let there = self.get(slot)?.clone();
        let count = count.min(there.count);
        self.set(slot, Some(there.of(there.count - count)));
        there.of(count).some()
    }

    /// Takes `count` of an item out of any slots, or nothing if there are
    /// not that many. Whether it did.
    pub fn remove(&mut self, item: &str, count: u32) -> bool {
        if self.count(item) < count {
            return false;
        }
        let mut left = count;
        for slot in 0..self.stacks.len() as u32 {
            if left > 0 && self.get(slot).is_some_and(|s| s.item == item) {
                left -= self.take(slot, left).map_or(0, |s| s.count);
            }
        }
        true
    }

    /// Moves up to `count` items of `slot` into some slots of another
    /// inventory. With `swap`, a whole stack moved to one slot that has
    /// something else in it changes places with that. Returns how many went.
    pub fn move_to(
        &mut self,
        slot: u32,
        to: &mut Inventory,
        slots: Range<u32>,
        count: u32,
        swap: bool,
        kinds: &ItemKinds,
    ) -> u32 {
        let Some(from) = self.get(slot).cloned() else {
            return 0;
        };
        if swap
            && slots.len() == 1
            && let Some(there) = to.get(slots.start).cloned()
            && self.swaps(slot, &from, to, slots.start, &there, count, kinds)
        {
            self.set(slot, Some(there));
            to.set(slots.start, Some(from.clone()));
            return from.count;
        }
        let count = count.min(from.count);
        let left = to.add_to(slots, from.of(count), kinds);
        let went = count - left.map_or(0, |s| s.count);
        self.set(slot, Some(from.of(from.count - went)));
        went
    }

    /// As [`move_to`](Self::move_to), to other slots of this inventory.
    pub fn move_within(
        &mut self,
        slot: u32,
        slots: Range<u32>,
        count: u32,
        swap: bool,
        kinds: &ItemKinds,
    ) -> u32 {
        let Some(from) = self.get(slot).cloned() else {
            return 0;
        };
        if swap
            && slots.len() == 1
            && slots.start != slot
            && let Some(there) = self.get(slots.start).cloned()
            && self.swaps(slot, &from, self, slots.start, &there, count, kinds)
        {
            self.set(slot, Some(there));
            self.set(slots.start, Some(from.clone()));
            return from.count;
        }
        let count = count.min(from.count);
        let left = self.add_except(slots, Some(slot), from.of(count), kinds);
        let went = count - left.map_or(0, |s| s.count);
        self.set(slot, Some(from.of(from.count - went)));
        went
    }

    #[allow(clippy::too_many_arguments)]
    fn swaps(
        &self,
        slot: u32,
        from: &ItemStack,
        to: &Inventory,
        to_slot: u32,
        there: &ItemStack,
        count: u32,
        kinds: &ItemKinds,
    ) -> bool {
        count >= from.count
            && !from.same(there)
            && to.takes(to_slot, &from.item, kinds)
            && self.takes(slot, &there.item, kinds)
            && from.count <= kinds.stack(&from.item)
            && there.count <= kinds.stack(&there.item)
    }
}

/// `Input`, after the UI: moves what someone drags from slot to slot.
pub fn carry(
    mut moves: MessageReader<UiStackMove>,
    mut inventories: Query<&mut Inventory>,
    kinds: Res<ItemKinds>,
) {
    for wish in moves.read() {
        let (slot, slots, count, swap) = (wish.slot, wish.slots.clone(), wish.count, wish.swap);
        if wish.to == Some(wish.from) {
            if let Ok(mut inventory) = inventories.get_mut(wish.from) {
                inventory.move_within(slot, slots, count, swap, &kinds);
            }
        } else if let Some(to) = wish.to
            && let Ok([mut from, mut to]) = inventories.get_many_mut([wish.from, to])
        {
            from.move_to(slot, &mut to, slots, count, swap, &kinds);
        }
    }
}

/// End of `Frame`: what the slots on the screen look like.
pub fn show(
    kinds: Res<ItemKinds>,
    mut inventories: Query<(&Inventory, &mut UiStacks), Changed<Inventory>>,
) {
    for (inventory, mut shown) in &mut inventories {
        let slots = (0..inventory.size).map(|i| inventory.get(i));
        let look = |stack: &ItemStack| {
            let kind = kinds.get(&stack.item).cloned().unwrap_or_default();
            UiStack {
                count: stack.count,
                tip: UiTip::new(kinds.name(&stack.item), kind.tip),
                image: kind.image,
                area: kind.area,
                smooth: kind.smooth,
            }
        };
        shown.0 = slots.map(|s| s.map(look)).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> ItemKinds {
        ItemKinds::from_json(
            r#"{ "wood": {"stack": 20, "tags": ["fuel"]}, "axe": {"stack": 1}, "ore": {"stack": 50} }"#,
        )
        .unwrap()
    }

    fn stack(item: &str, count: u32) -> ItemStack {
        ItemStack::new(item, count)
    }

    #[test]
    fn stacks_fill_up_and_the_rest_comes_back() {
        let kinds = kinds();
        let mut bag = Inventory::new(3);
        assert_eq!(bag.add(stack("wood", 15), &kinds), None);
        assert_eq!(bag.add(stack("axe", 1), &kinds), None);
        assert_eq!(bag.add(stack("wood", 10), &kinds), None);
        assert_eq!(bag.get(0), Some(&stack("wood", 20)));
        assert_eq!(bag.get(2), Some(&stack("wood", 5)));
        assert!(bag.fits(&stack("wood", 15), &kinds) && !bag.fits(&stack("wood", 16), &kinds));
        assert_eq!(bag.add(stack("wood", 18), &kinds), Some(stack("wood", 3)));
        assert_eq!(bag.add(stack("axe", 1), &kinds), Some(stack("axe", 1)));
        assert!(!bag.remove("wood", 41));
        assert!(bag.remove("wood", 25));
        assert_eq!((bag.count("wood"), bag.get(0)), (15, None));
        assert_eq!(bag.take(2, 99), Some(stack("wood", 15)));
    }

    #[test]
    fn worn_things_do_not_stack() {
        let kinds = kinds();
        let worn = stack("ore", 1).with_data(serde_json::json!({"wear": 3}));
        let mut bag = Inventory::new(1).with([stack("ore", 1)]);
        assert_eq!(bag.add(worn.clone(), &kinds), Some(worn));
    }

    #[test]
    fn whole_stacks_change_places() {
        let kinds = kinds();
        let mut bag = Inventory::new(3).with([stack("wood", 9), stack("axe", 1)]);
        assert_eq!(bag.move_within(0, 1..2, 9, true, &kinds), 9);
        assert_eq!(bag.get(1), Some(&stack("wood", 9)));
        // Half of a stack can't.
        assert_eq!(bag.move_within(1, 0..1, 4, true, &kinds), 0);
        // To itself.
        assert_eq!(bag.move_within(1, 1..2, 9, true, &kinds), 0);
        let mut chest = Inventory::new(1).with([stack("ore", 7)]);
        assert_eq!(bag.move_to(0, &mut chest, 0..1, 1, true, &kinds), 1);
        assert_eq!((bag.count("ore"), chest.count("axe")), (7, 1));
    }

    #[test]
    fn some_slots_take_only_some_things() {
        let kinds = kinds();
        let nothing: [&str; 0] = [];
        let mut furnace = Inventory::new(3)
            .with_only(0, ["fuel"])
            .with_only(1, ["ore"])
            .with_only(2, nothing);
        let mut bag = Inventory::new(2).with([stack("wood", 4), stack("ore", 60)]);
        assert_eq!(bag.move_to(0, &mut furnace, 1..2, 4, true, &kinds), 0);
        assert_eq!(bag.move_to(0, &mut furnace, 0..3, 4, true, &kinds), 4);
        assert_eq!(bag.move_to(1, &mut furnace, 0..3, 60, true, &kinds), 50);
        assert_eq!(furnace.get(2), None);
        // The ore has nowhere to go back to where it would change places.
        furnace.stacks.resize(3, None);
        furnace.stacks[2] = Some(stack("axe", 1));
        assert_eq!(bag.move_to(1, &mut furnace, 2..3, 10, true, &kinds), 0);
        assert_eq!(furnace.move_to(2, &mut bag, 0..2, 1, true, &kinds), 1);
    }

    /// Any moves at all: nothing is lost, copied, or stacked too high.
    #[test]
    fn random_moves_keep_the_total() {
        let kinds = kinds();
        let nothing: [&str; 0] = [];
        let mut all = [
            Inventory::new(6).with([stack("wood", 20), stack("axe", 1), stack("ore", 33)]),
            Inventory::new(4)
                .with([stack("ore", 50), stack("axe", 1), stack("wood", 7)])
                .with_only(3, ["fuel"]),
            Inventory::new(3).with_only(2, nothing),
        ];
        let mut seed = 1_u64;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ((seed >> 33) as u32) % below
        };
        let mut moved = 0;
        for _ in 0..200_000 {
            let (a, b) = (random(3) as usize, random(3) as usize);
            let (slot, first, count) = (random(7), random(7), random(60));
            let slots = first..first + 1 + random(2) * random(6);
            moved += u64::from(if a == b {
                all[a].move_within(slot, slots, count, true, &kinds)
            } else {
                let [a, b] = all.get_disjoint_mut([a, b]).unwrap();
                a.move_to(slot, b, slots, count, true, &kinds)
            });
            let total = |item| all.iter().map(|i| i.count(item)).sum::<u32>();
            assert_eq!([total("wood"), total("axe"), total("ore")], [27, 2, 83]);
            for (_, s) in all.iter().flat_map(Inventory::iter) {
                assert!(s.count <= kinds.stack(&s.item));
            }
        }
        assert!(moved > 100_000, "{moved}");
    }

    #[test]
    fn files_are_short() {
        let json = r#"{"size":4,"stacks":[{"item":"wood","count":3},null],"only":{"1":["fuel"]}}"#;
        let bag: Inventory = serde_json::from_str(json).unwrap();
        assert_eq!(bag.get(0), Some(&stack("wood", 3)));
        assert_eq!(serde_json::to_string(&bag).unwrap(), json);
    }
}
