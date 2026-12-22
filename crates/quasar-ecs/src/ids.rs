//! Game IDs that outlive ECS entity handles.
//!
//! ECS entity handles recycle their index (with a new generation) as soon as
//! an entity despawns. Games that put IDs on the wire or in save files need
//! IDs that are never reused within a session: Minecraft's sequential entity
//! IDs and UUIDs, for example. [`NetworkId`] and [`GameUuid`] are such IDs,
//! with lookup maps kept up to date by component hooks.

use crate::__bevy::component::{Component, Immutable, StorageType};
use crate::__bevy::entity::Entity;
use crate::__bevy::lifecycle::{ComponentHook, HookContext};
use crate::__bevy::world::DeferredWorld;
use crate::derive::Resource;
use std::collections::HashMap;

/// A sequential integer ID, allocated by [`NetworkIds::allocate`] and never
/// reused within a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NetworkId(pub u32);

/// Allocator and lookup map for [`NetworkId`].
#[derive(Resource, Debug)]
pub struct NetworkIds {
    next: u32,
    map: HashMap<u32, Entity>,
    duplicates: Vec<(NetworkId, Entity)>,
}

impl Default for NetworkIds {
    /// The first allocated ID is 1, as with Minecraft's
    /// `ENTITY_COUNTER.incrementAndGet()`.
    fn default() -> Self {
        Self::starting_at(1)
    }
}

impl NetworkIds {
    /// An allocator whose first ID is `first`.
    pub fn starting_at(first: u32) -> Self {
        Self {
            next: first,
            map: HashMap::new(),
            duplicates: Vec::new(),
        }
    }

    /// Returns the next ID. IDs are never handed out twice.
    ///
    /// # Panics
    /// When the 32-bit ID space is exhausted.
    pub fn allocate(&mut self) -> NetworkId {
        let id = self.next;
        self.next = self.next.checked_add(1).expect("NetworkId space exhausted");
        NetworkId(id)
    }

    /// The ID the next [`allocate`](Self::allocate) call returns.
    pub fn peek(&self) -> NetworkId {
        NetworkId(self.next)
    }

    /// The live entity carrying `id`.
    pub fn get(&self, id: NetworkId) -> Option<Entity> {
        self.map.get(&id.0).copied()
    }

    /// Number of live entities with an ID.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether no live entity has an ID.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// IDs that were inserted while another live entity already held them
    /// (the lookup keeps the first holder). Empty in a correct game.
    pub fn duplicates(&self) -> &[(NetworkId, Entity)] {
        &self.duplicates
    }
}

/// An ID that an entity keeps for good, in saves too: a UUID, or a number
/// from [`Uuids::allocate`]. A component that means another entity (the
/// rider's horse) holds its `GameUuid`; [`Uuids::get`] finds the entity while
/// it is there.
///
/// In readable files it is a text of hexadecimal digits: `"1f"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GameUuid(pub u128);

#[cfg(feature = "serde")]
mod serde_uuid {
    use super::GameUuid;
    use serde::de::{Error, Unexpected, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    impl Serialize for GameUuid {
        fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            if to.is_human_readable() {
                to.collect_str(&format_args!("{:x}", self.0))
            } else {
                to.serialize_u128(self.0)
            }
        }
    }

    struct Digits;

    impl Visitor<'_> for Digits {
        type Value = GameUuid;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an ID of hexadecimal digits")
        }

        fn visit_str<E: Error>(self, text: &str) -> Result<GameUuid, E> {
            // UUIDs from elsewhere have dashes.
            let digits = text.replace('-', "");
            let id = u128::from_str_radix(&digits, 16);
            id.map(GameUuid)
                .map_err(|_| E::invalid_value(Unexpected::Str(text), &self))
        }

        fn visit_u64<E: Error>(self, id: u64) -> Result<GameUuid, E> {
            Ok(GameUuid(id.into()))
        }

        fn visit_u128<E: Error>(self, id: u128) -> Result<GameUuid, E> {
            Ok(GameUuid(id))
        }
    }

    impl<'de> Deserialize<'de> for GameUuid {
        fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            if from.is_human_readable() {
                from.deserialize_any(Digits)
            } else {
                from.deserialize_u128(Digits)
            }
        }
    }
}

impl GameUuid {
    /// From Java's `(mostSignificantBits, leastSignificantBits)` pair.
    pub fn from_java(most: i64, least: i64) -> Self {
        Self(((most as u64 as u128) << 64) | least as u64 as u128)
    }

    /// Java's `(mostSignificantBits, leastSignificantBits)` pair.
    pub fn to_java(self) -> (i64, i64) {
        ((self.0 >> 64) as u64 as i64, self.0 as u64 as i64)
    }
}

/// Lookup map for [`GameUuid`].
#[derive(Resource, Debug, Default)]
pub struct Uuids {
    /// The last one handed out, or a higher one that was seen.
    last: u64,
    map: HashMap<u128, Entity>,
    duplicates: Vec<(GameUuid, Entity)>,
}

impl Uuids {
    /// A new ID: 1, 2, 3 and so on, above all that were in use since this
    /// was made. A game that saves keeps [`last`](Self::last) with the rest.
    pub fn allocate(&mut self) -> GameUuid {
        self.last += 1;
        GameUuid(self.last.into())
    }

    /// The highest ID that was given out.
    pub fn last(&self) -> u64 {
        self.last
    }

    /// Gives no ID up to `last` out again.
    pub fn skip_to(&mut self, last: u64) {
        self.last = self.last.max(last);
    }

    /// The live entity carrying `uuid`.
    pub fn get(&self, uuid: GameUuid) -> Option<Entity> {
        self.map.get(&uuid.0).copied()
    }

    /// Whether a live entity has `uuid`; games check this before spawning to
    /// reject duplicates, as Minecraft does.
    pub fn contains(&self, uuid: GameUuid) -> bool {
        self.map.contains_key(&uuid.0)
    }

    /// Number of live entities with a UUID.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether no live entity has a UUID.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// UUIDs inserted while another live entity held them.
    pub fn duplicates(&self) -> &[(GameUuid, Entity)] {
        &self.duplicates
    }
}

fn add_network_id(mut world: DeferredWorld, ctx: HookContext) {
    let id = *world
        .get::<NetworkId>(ctx.entity)
        .expect("hook entity has NetworkId");
    let mut ids = world
        .get_resource_mut::<NetworkIds>()
        .expect("NetworkIds resource is missing: call world.init_resource::<NetworkIds>() first");
    match ids.map.get(&id.0) {
        Some(holder) if *holder != ctx.entity => ids.duplicates.push((id, ctx.entity)),
        _ => {
            ids.map.insert(id.0, ctx.entity);
            if id.0 >= ids.next {
                ids.next = id.0.saturating_add(1);
            }
        }
    }
}

fn remove_network_id(mut world: DeferredWorld, ctx: HookContext) {
    let id = *world
        .get::<NetworkId>(ctx.entity)
        .expect("hook entity has NetworkId");
    if let Some(mut ids) = world.get_resource_mut::<NetworkIds>()
        && ids.map.get(&id.0) == Some(&ctx.entity)
    {
        ids.map.remove(&id.0);
    }
}

impl Component for NetworkId {
    const STORAGE_TYPE: StorageType = StorageType::Table;
    type Mutability = Immutable;
    fn on_insert() -> Option<ComponentHook> {
        Some(add_network_id)
    }
    fn on_discard() -> Option<ComponentHook> {
        Some(remove_network_id)
    }
}

fn add_uuid(mut world: DeferredWorld, ctx: HookContext) {
    let id = *world
        .get::<GameUuid>(ctx.entity)
        .expect("hook entity has GameUuid");
    let mut ids = world
        .get_resource_mut::<Uuids>()
        .expect("Uuids resource is missing: call world.init_resource::<Uuids>() first");
    // Those that are UUIDs are never handed out.
    if let Ok(id) = u64::try_from(id.0) {
        ids.last = ids.last.max(id);
    }
    match ids.map.get(&id.0) {
        Some(holder) if *holder != ctx.entity => ids.duplicates.push((id, ctx.entity)),
        _ => {
            ids.map.insert(id.0, ctx.entity);
        }
    }
}

fn remove_uuid(mut world: DeferredWorld, ctx: HookContext) {
    let id = *world
        .get::<GameUuid>(ctx.entity)
        .expect("hook entity has GameUuid");
    if let Some(mut ids) = world.get_resource_mut::<Uuids>()
        && ids.map.get(&id.0) == Some(&ctx.entity)
    {
        ids.map.remove(&id.0);
    }
}

impl Component for GameUuid {
    const STORAGE_TYPE: StorageType = StorageType::Table;
    type Mutability = Immutable;
    fn on_insert() -> Option<ComponentHook> {
        Some(add_uuid)
    }
    fn on_discard() -> Option<ComponentHook> {
        Some(remove_uuid)
    }
}
