//! Fixed-capacity slot pools.
//!
//! Engines in the Quake and IW family keep game entities in a fixed array
//! (`g_entities`) whose index (`entnum`) is part of scripts, snapshots and
//! saves, and scan it in physical slot order. [`SlotPool<M>`] gives ECS
//! entities the same stable small indices: each pooled entity carries a
//! [`Slot<M>`] component, the pool maps slot numbers to entities, and
//! [`SlotPool::iter`] visits them in slot order.
//!
//! Allocation follows the classic `G_Spawn` policy: the lowest free slot at
//! or above [`SlotPolicy::first_dynamic`] that was not freed within the last
//! [`SlotPolicy::reuse_delay`] time units, falling back to any free slot if
//! every slot is that fresh. Time is whatever unit the game passes to
//! [`SlotPool::set_time`] (for example milliseconds of level time).

use quasar_ecs::bundle::Bundle;
use quasar_ecs::component::{Immutable, StorageType};
use quasar_ecs::lifecycle::{ComponentHook, HookContext};
use quasar_ecs::prelude::*;
use quasar_ecs::world::DeferredWorld;
use std::fmt;
use std::marker::PhantomData;

/// How a pool hands out slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SlotPolicy {
    /// Slots below this index are only filled explicitly (for example the
    /// client slots `0..MAX_CLIENTS`).
    pub first_dynamic: u32,
    /// A slot freed less than this long ago is skipped while an older free
    /// slot exists.
    pub reuse_delay: u64,
    /// The delay is ignored while the pool's time is below this value (Q3
    /// and IW relax it during the first seconds of a level).
    pub delay_after: u64,
}

/// Returned when no slot is free (or an explicit slot is taken or out of
/// range).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotsFull {
    /// The pool's capacity.
    pub capacity: u32,
}

impl fmt::Display for SlotsFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no free slot in a pool of {}", self.capacity)
    }
}

impl std::error::Error for SlotsFull {}

/// A fixed array of slots, keyed by the marker type `M`.
#[derive(Resource)]
pub struct SlotPool<M: Send + Sync + 'static> {
    slots: Vec<Option<Entity>>,
    freed_at: Vec<Option<u64>>,
    policy: SlotPolicy,
    now: u64,
    live: u32,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Send + Sync + 'static> fmt::Debug for SlotPool<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotPool")
            .field("capacity", &self.slots.len())
            .field("live", &self.live)
            .field("policy", &self.policy)
            .finish()
    }
}

impl<M: Send + Sync + 'static> SlotPool<M> {
    /// A pool of `capacity` slots.
    pub fn new(capacity: u32, policy: SlotPolicy) -> Self {
        Self {
            slots: vec![None; capacity as usize],
            freed_at: vec![None; capacity as usize],
            policy,
            now: 0,
            live: 0,
            _marker: PhantomData,
        }
    }

    /// Number of slots.
    pub fn capacity(&self) -> u32 {
        self.slots.len() as u32
    }

    /// Number of occupied slots.
    pub fn len(&self) -> u32 {
        self.live
    }

    /// Whether no slot is occupied.
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// The allocation policy.
    pub fn policy(&self) -> SlotPolicy {
        self.policy
    }

    /// Sets the pool's notion of time (used by the reuse delay).
    pub fn set_time(&mut self, now: u64) {
        self.now = now;
    }

    /// The pool's notion of time.
    pub fn time(&self) -> u64 {
        self.now
    }

    /// The entity in `slot`.
    pub fn get(&self, slot: u32) -> Option<Entity> {
        self.slots.get(slot as usize).copied().flatten()
    }

    /// When `slot` was last freed, if ever.
    pub fn freed_at(&self, slot: u32) -> Option<u64> {
        self.freed_at.get(slot as usize).copied().flatten()
    }

    /// Occupied slots in slot order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (u32, Entity)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.map(|e| (i as u32, e)))
    }

    /// Entities in slot order.
    pub fn entities(&self) -> Vec<Entity> {
        self.iter().map(|(_, e)| e).collect()
    }

    /// The slot the next dynamic spawn would take.
    pub fn next_free(&self) -> Option<u32> {
        let start = self.policy.first_dynamic as usize;
        let delay_on = self.policy.reuse_delay > 0 && self.now >= self.policy.delay_after;
        let fresh = |i: usize| {
            delay_on
                && self.freed_at[i]
                    .is_some_and(|t| self.now.saturating_sub(t) < self.policy.reuse_delay)
        };
        (start..self.slots.len())
            .find(|&i| self.slots[i].is_none() && !fresh(i))
            .or_else(|| (start..self.slots.len()).find(|&i| self.slots[i].is_none()))
            .map(|i| i as u32)
    }
}

/// The slot number of a pooled entity. Insert it only through
/// [`spawn_in_slot`] or [`spawn_at_slot`]; removing it (or despawning the
/// entity) frees the slot.
pub struct Slot<M: Send + Sync + 'static> {
    index: u32,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Send + Sync + 'static> Slot<M> {
    /// The slot number.
    pub fn index(&self) -> u32 {
        self.index
    }
}

impl<M: Send + Sync + 'static> Clone for Slot<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M: Send + Sync + 'static> Copy for Slot<M> {}

impl<M: Send + Sync + 'static> fmt::Debug for Slot<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Slot({})", self.index)
    }
}

fn pool_mut<'w, M: Send + Sync + 'static>(
    world: &'w mut DeferredWorld,
) -> quasar_ecs::change_detection::Mut<'w, SlotPool<M>> {
    world.get_resource_mut::<SlotPool<M>>().unwrap_or_else(|| {
        panic!(
            "SlotPool<{}> resource is missing",
            std::any::type_name::<M>()
        )
    })
}

fn on_insert<M: Send + Sync + 'static>(mut world: DeferredWorld, ctx: HookContext) {
    let slot = world
        .get::<Slot<M>>(ctx.entity)
        .expect("hook entity has Slot")
        .index as usize;
    let mut pool = pool_mut::<M>(&mut world);
    match pool.slots.get(slot) {
        Some(None) => {}
        Some(Some(other)) if *other == ctx.entity => return,
        _ => panic!("slot {slot} is taken or out of range; use spawn_in_slot/spawn_at_slot"),
    }
    pool.slots[slot] = Some(ctx.entity);
    pool.live += 1;
}

fn on_discard<M: Send + Sync + 'static>(mut world: DeferredWorld, ctx: HookContext) {
    let slot = world
        .get::<Slot<M>>(ctx.entity)
        .expect("hook entity has Slot")
        .index as usize;
    if let Some(mut pool) = world.get_resource_mut::<SlotPool<M>>()
        && pool.slots.get(slot) == Some(&Some(ctx.entity))
    {
        pool.slots[slot] = None;
        pool.freed_at[slot] = Some(pool.now);
        pool.live -= 1;
    }
}

impl<M: Send + Sync + 'static> Component for Slot<M> {
    const STORAGE_TYPE: StorageType = StorageType::Table;
    type Mutability = Immutable;
    fn on_insert() -> Option<ComponentHook> {
        Some(on_insert::<M>)
    }
    fn on_discard() -> Option<ComponentHook> {
        Some(on_discard::<M>)
    }
}

/// Spawns `bundle` in the pool's next free slot (see [`SlotPool::next_free`]).
pub fn spawn_in_slot<M: Send + Sync + 'static>(
    world: &mut World,
    bundle: impl Bundle,
) -> Result<(Entity, u32), SlotsFull> {
    let pool = world.resource::<SlotPool<M>>();
    let capacity = pool.capacity();
    let slot = pool.next_free().ok_or(SlotsFull { capacity })?;
    spawn_at_slot::<M>(world, slot, bundle).map(|e| (e, slot))
}

/// Spawns `bundle` in a specific slot (for example a client slot below
/// [`SlotPolicy::first_dynamic`]). Fails if the slot is taken or out of range.
pub fn spawn_at_slot<M: Send + Sync + 'static>(
    world: &mut World,
    slot: u32,
    bundle: impl Bundle,
) -> Result<Entity, SlotsFull> {
    let pool = world.resource::<SlotPool<M>>();
    let capacity = pool.capacity();
    if slot >= capacity || pool.get(slot).is_some() {
        return Err(SlotsFull { capacity });
    }
    Ok(world
        .spawn((
            bundle,
            Slot::<M> {
                index: slot,
                _marker: PhantomData,
            },
        ))
        .id())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct GEntity;

    #[derive(Component)]
    struct Name2(&'static str);

    fn world(capacity: u32, policy: SlotPolicy) -> World {
        let mut w = World::new();
        w.insert_resource(SlotPool::<GEntity>::new(capacity, policy));
        w
    }

    #[test]
    fn lowest_free_slot_and_slot_order() {
        let mut w = world(
            8,
            SlotPolicy {
                first_dynamic: 2,
                ..Default::default()
            },
        );
        let (a, sa) = spawn_in_slot::<GEntity>(&mut w, Name2("a")).unwrap();
        let (_b, sb) = spawn_in_slot::<GEntity>(&mut w, Name2("b")).unwrap();
        let c = spawn_at_slot::<GEntity>(&mut w, 0, Name2("client")).unwrap();
        assert_eq!((sa, sb), (2, 3));
        assert!(spawn_at_slot::<GEntity>(&mut w, 0, Name2("dup")).is_err());
        w.despawn(a);
        let (_d, sd) = spawn_in_slot::<GEntity>(&mut w, Name2("d")).unwrap();
        assert_eq!(sd, 2, "lowest free slot reused");
        let names: Vec<&str> = w
            .resource::<SlotPool<GEntity>>()
            .entities()
            .iter()
            .map(|e| w.get::<Name2>(*e).unwrap().0)
            .collect();
        assert_eq!(names, vec!["client", "d", "b"]);
        assert_eq!(w.get::<Slot<GEntity>>(c).unwrap().index(), 0);
        assert_eq!(w.resource::<SlotPool<GEntity>>().len(), 3);
    }

    #[test]
    fn reuse_delay_prefers_old_slots_then_relaxes() {
        let policy = SlotPolicy {
            first_dynamic: 0,
            reuse_delay: 1000,
            delay_after: 2000,
        };
        let mut w = world(3, policy);
        let es: Vec<Entity> = (0..3)
            .map(|_| spawn_in_slot::<GEntity>(&mut w, ()).unwrap().0)
            .collect();
        // Early in the level the delay is relaxed.
        w.resource_mut::<SlotPool<GEntity>>().set_time(500);
        w.despawn(es[0]);
        assert_eq!(spawn_in_slot::<GEntity>(&mut w, ()).unwrap().1, 0);
        // Later, a slot freed 100 units ago is skipped while an older one exists.
        w.resource_mut::<SlotPool<GEntity>>().set_time(5000);
        w.despawn(es[1]);
        w.resource_mut::<SlotPool<GEntity>>().set_time(5900);
        w.despawn(es[2]);
        w.resource_mut::<SlotPool<GEntity>>().set_time(6000);
        assert_eq!(w.resource::<SlotPool<GEntity>>().next_free(), Some(1));
        spawn_in_slot::<GEntity>(&mut w, ()).unwrap();
        // Only the fresh slot is left: it is used anyway.
        assert_eq!(spawn_in_slot::<GEntity>(&mut w, ()).unwrap().1, 2);
        assert!(spawn_in_slot::<GEntity>(&mut w, ()).is_err());
    }

    #[test]
    fn removing_slot_component_frees_it() {
        let mut w = world(2, SlotPolicy::default());
        let (a, _) = spawn_in_slot::<GEntity>(&mut w, ()).unwrap();
        w.entity_mut(a).remove::<Slot<GEntity>>();
        assert_eq!(w.resource::<SlotPool<GEntity>>().get(0), None);
        assert_eq!(w.resource::<SlotPool<GEntity>>().freed_at(0), Some(0));
    }
}
