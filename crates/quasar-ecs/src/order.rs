//! Insertion-ordered entity lists.
//!
//! Archetype ECS storage (Bevy's, and every other library Quasar measured)
//! compacts by swapping, so the order a query visits entities changes when
//! others despawn. A simulation that must repeat exactly cannot allow that:
//! the order of every random draw follows from the order entities update in.
//! [`EntityOrder<M>`] keeps that order explicitly.
//!
//! Add the [`InOrder<M>`] marker to an entity and it is appended to the
//! `EntityOrder<M>` resource; remove the marker (or despawn the entity) and
//! its entry becomes a tombstone. Order never changes, and tombstones are
//! compacted lazily without reordering. `M` is a marker type, so a game can
//! keep several independent orders (a tick list, a per-section list, ...).
//!
//! Iterate the order with a query through [`EntityOrder::iter`] and
//! `Query::iter_many_mut`, or run an entity-major tick with
//! [`run_in_order`], where each entity's whole update sees the changes made
//! by entities earlier in the same pass. For one order in each level of a
//! game there is `LevelOrders` in `quasar-components`.

use crate::__bevy::change_detection::Mut;
use crate::__bevy::component::{Component, Immutable, StorageType};
use crate::__bevy::entity::{Entity, EntityHashMap};
use crate::__bevy::lifecycle::{ComponentHook, HookContext};
use crate::__bevy::world::{DeferredWorld, World};
use crate::derive::Resource;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

/// Tombstones are compacted once there are at least this many and they make
/// up half of the list.
const COMPACT_MIN: usize = 64;

/// An insertion-ordered list of entities, keyed by the marker type `M`.
#[derive(Resource)]
pub struct EntityOrder<M: Send + Sync + 'static> {
    entries: Vec<Option<Entity>>,
    index: EntityHashMap<usize>,
    live: usize,
    /// Every walk over this order holds a clone. It tells this order from
    /// another one that took its place.
    walks: Arc<()>,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Send + Sync + 'static> Default for EntityOrder<M> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            index: EntityHashMap::default(),
            live: 0,
            walks: Arc::new(()),
            _marker: PhantomData,
        }
    }
}

impl<M: Send + Sync + 'static> fmt::Debug for EntityOrder<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntityOrder")
            .field("live", &self.live)
            .field("slots", &self.entries.len())
            .finish()
    }
}

impl<M: Send + Sync + 'static> EntityOrder<M> {
    /// An empty order.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `entity`. Returns `false` (and keeps its position) if it is
    /// already in the order.
    pub fn push(&mut self, entity: Entity) -> bool {
        if self.index.contains_key(&entity) {
            return false;
        }
        self.index.insert(entity, self.entries.len());
        self.entries.push(Some(entity));
        self.live += 1;
        true
    }

    /// Removes `entity`, leaving a tombstone so no other entity moves.
    /// Returns `false` if it was not in the order.
    pub fn remove(&mut self, entity: Entity) -> bool {
        let Some(at) = self.index.remove(&entity) else {
            return false;
        };
        self.entries[at] = None;
        self.live -= 1;
        self.maybe_compact();
        true
    }

    /// Whether `entity` is in the order.
    pub fn contains(&self, entity: Entity) -> bool {
        self.index.contains_key(&entity)
    }

    /// The place of `entity`. Places have gaps, where entities were removed.
    /// During a walk they stay the same; otherwise a removal may close gaps.
    pub fn position(&self, entity: Entity) -> Option<usize> {
        self.index.get(&entity).copied()
    }

    /// The entity at a [`position`](Self::position), if it is still there.
    pub fn get(&self, position: usize) -> Option<Entity> {
        self.entries.get(position).copied().flatten()
    }

    /// Number of entities in the order.
    pub fn len(&self) -> usize {
        self.live
    }

    /// Whether the order is empty.
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Entities in insertion order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = Entity> + '_ {
        self.entries.iter().filter_map(|e| *e)
    }

    /// Entities in insertion order, collected (for use while the world is
    /// mutably borrowed).
    pub fn to_vec(&self) -> Vec<Entity> {
        self.iter().collect()
    }

    /// Removes every entity. A [`run_in_order`] walk ends then: those added
    /// afterwards wait for the next one.
    pub fn clear(&mut self) {
        if self.is_walked() {
            // The walk goes by position, so those stay until it is over.
            self.entries.fill(None);
        } else {
            self.entries.clear();
        }
        self.index.clear();
        self.live = 0;
    }

    /// Removes tombstones now, without changing the order of live entries.
    /// Does nothing during a [`run_in_order`] walk.
    pub fn compact(&mut self) {
        if self.is_walked() || self.live == self.entries.len() {
            return;
        }
        self.entries.retain(Option::is_some);
        for (i, e) in self.entries.iter().enumerate() {
            self.index.insert(e.expect("retained"), i);
        }
    }

    fn is_walked(&self) -> bool {
        Arc::strong_count(&self.walks) > 1
    }

    fn maybe_compact(&mut self) {
        let dead = self.entries.len() - self.live;
        if dead >= COMPACT_MIN && dead * 2 >= self.entries.len() {
            self.compact();
        }
    }
}

/// Marker component that keeps its entity in [`EntityOrder<M>`].
///
/// The `EntityOrder<M>` resource must exist before the first entity gets
/// this marker (`world.init_resource::<EntityOrder<M>>()`).
pub struct InOrder<M: Send + Sync + 'static>(PhantomData<fn() -> M>);

impl<M: Send + Sync + 'static> InOrder<M> {
    /// The marker.
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<M: Send + Sync + 'static> Default for InOrder<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: Send + Sync + 'static> fmt::Debug for InOrder<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InOrder")
    }
}

fn order_mut<'w, M: Send + Sync + 'static>(
    world: &'w mut DeferredWorld,
) -> Mut<'w, EntityOrder<M>> {
    world.get_resource_mut::<EntityOrder<M>>().unwrap_or_else(|| {
        panic!(
            "EntityOrder<{}> resource is missing: call world.init_resource::<EntityOrder<_>>() first",
            std::any::type_name::<M>()
        )
    })
}

fn on_add<M: Send + Sync + 'static>(mut world: DeferredWorld, ctx: HookContext) {
    order_mut::<M>(&mut world).push(ctx.entity);
}

fn on_remove<M: Send + Sync + 'static>(mut world: DeferredWorld, ctx: HookContext) {
    if let Some(mut order) = world.get_resource_mut::<EntityOrder<M>>() {
        order.remove(ctx.entity);
    }
}

impl<M: Send + Sync + 'static> Component for InOrder<M> {
    const STORAGE_TYPE: StorageType = StorageType::Table;
    type Mutability = Immutable;

    fn on_add() -> Option<ComponentHook> {
        Some(on_add::<M>)
    }

    fn on_remove() -> Option<ComponentHook> {
        Some(on_remove::<M>)
    }
}

/// Runs `tick` once per entity of `EntityOrder<M>`, in insertion order, with
/// full world access: entity-major, so an entity sees every change made by
/// the entities before it in the same pass.
///
/// Entities added during the walk are not visited until the next walk, and
/// entities removed during the walk are skipped if the walk has not reached
/// them. The walk ends if the order is removed from the world or replaced by
/// another one.
/// Returns the number of entities visited.
pub fn run_in_order<M: Send + Sync + 'static>(
    world: &mut World,
    tick: impl FnMut(&mut World, Entity),
) -> usize {
    walk_order(
        world,
        |world| world.get_resource_mut::<EntityOrder<M>>(),
        tick,
    )
}

/// [`run_in_order`] for an order that is kept somewhere else than in its own
/// resource. `find` is asked for it before each step; the walk ends if it is
/// gone or another one is there.
pub fn walk_order<M: Send + Sync + 'static>(
    world: &mut World,
    find: impl for<'w> Fn(&'w mut World) -> Option<Mut<'w, EntityOrder<M>>>,
    mut tick: impl FnMut(&mut World, Entity),
) -> usize {
    let Some(order) = find(world) else {
        return 0;
    };
    let walk = order.walks.clone();
    let mut visited = 0;
    for i in 0..order.entries.len() {
        let order = find(world).filter(|o| Arc::ptr_eq(&o.walks, &walk));
        let Some(order) = order else {
            return visited;
        };
        if let Some(entity) = order.get(i) {
            tick(world, entity);
            visited += 1;
        }
    }
    drop(walk);
    if let Some(mut order) = find(world) {
        order.maybe_compact();
    }
    visited
}
