//! Deterministic mode: ordered tick schedules, RNG streams and per-tick state
//! hashing with divergence reports.
//!
//! Add the [`Determinism`] plugin, then register what makes up the
//! simulation state with [`DeterminismExt::hash_component`] and
//! [`DeterminismExt::hash_resource`]. After every tick the runtime hashes
//! that state into the [`TickJournal`]. Two runs (or a run and a recorded
//! journal) are compared with [`TickJournal::first_divergence`], which names
//! the first differing tick and which registered parts differ.

use crate::app::{App, FixedTick, Plugin, PostTick, PreTick, ScheduleMode, TickEnd};
use crate::clock::Clock;
use quasar_core::{OrderedMap, RandomSource, Rng};
use quasar_ecs::entity_disabling::DefaultQueryFilters;
use quasar_ecs::ids::{GameUuid, NetworkId};
use quasar_ecs::prelude::*;
use quasar_ecs::query::FilteredAccess;
use quasar_sim::{StateHash, StateHasher};
use std::fmt;
use std::time::Duration;

/// Values that hash to the same bytes on every run and platform.
pub trait StableHash {
    /// Writes the value into `hasher`.
    fn stable_hash(&self, hasher: &mut StateHasher);
}

macro_rules! int_hash {
    ($($t:ty),*) => {$(
        impl StableHash for $t {
            fn stable_hash(&self, h: &mut StateHasher) {
                h.write(&self.to_le_bytes());
            }
        }
    )*};
}
int_hash!(u8, u16, u32, u64, u128, i8, i16, i32, i64, i128);

impl StableHash for usize {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(*self as u64);
    }
}
impl StableHash for isize {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_i64(*self as i64);
    }
}
impl StableHash for bool {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u8(*self as u8);
    }
}
impl StableHash for f32 {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_f32_bits(*self);
    }
}
impl StableHash for f64 {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_f64_bits(*self);
    }
}
impl StableHash for str {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(self.len() as u64);
        h.write(self.as_bytes());
    }
}
impl StableHash for String {
    fn stable_hash(&self, h: &mut StateHasher) {
        self.as_str().stable_hash(h);
    }
}
impl StableHash for Duration {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write(&self.as_nanos().to_le_bytes());
    }
}
impl StableHash for Entity {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(self.to_bits());
    }
}
impl StableHash for NetworkId {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u32(self.0);
    }
}
impl StableHash for GameUuid {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write(&self.0.to_le_bytes());
    }
}
impl StableHash for Rng {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_rng(self);
    }
}
impl<T: StableHash + ?Sized> StableHash for &T {
    fn stable_hash(&self, h: &mut StateHasher) {
        (**self).stable_hash(h);
    }
}
impl<T: StableHash> StableHash for Option<T> {
    fn stable_hash(&self, h: &mut StateHasher) {
        match self {
            None => h.write_u8(0),
            Some(v) => {
                h.write_u8(1);
                v.stable_hash(h);
            }
        }
    }
}
impl<T: StableHash> StableHash for [T] {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(self.len() as u64);
        for v in self {
            v.stable_hash(h);
        }
    }
}
impl<T: StableHash, const N: usize> StableHash for [T; N] {
    fn stable_hash(&self, h: &mut StateHasher) {
        for v in self {
            v.stable_hash(h);
        }
    }
}
impl<T: StableHash> StableHash for Vec<T> {
    fn stable_hash(&self, h: &mut StateHasher) {
        self.as_slice().stable_hash(h);
    }
}
macro_rules! tuple_hash {
    ($($n:tt $t:ident),+) => {
        impl<$($t: StableHash),+> StableHash for ($($t,)+) {
            fn stable_hash(&self, h: &mut StateHasher) {
                $(self.$n.stable_hash(h);)+
            }
        }
    };
}
tuple_hash!(0 A);
tuple_hash!(0 A, 1 B);
tuple_hash!(0 A, 1 B, 2 C);
tuple_hash!(0 A, 1 B, 2 C, 3 D);
tuple_hash!(0 A, 1 B, 2 C, 3 D, 4 E);
tuple_hash!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F);

/// A per-entity random stream (a component). Seed it from the world seed and
/// a stable game ID with [`entity_seed`], never from the ECS entity handle.
#[derive(Component, Debug, Clone)]
pub struct EntityRng<R: RandomSource>(pub R);

impl<R: RandomSource> StableHash for EntityRng<R> {
    fn stable_hash(&self, h: &mut StateHasher) {
        for w in self.0.state_words() {
            h.write_u64(w);
        }
    }
}

/// Derives a per-entity seed from the world seed and a stable key (a
/// network ID, a UUID's low bits, a slot number).
pub fn entity_seed(world_seed: u64, key: u64) -> u64 {
    let mut s = world_seed ^ key.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    quasar_core::splitmix64(&mut s)
}

/// Named per-system random streams (a resource), each seeded from the world
/// seed and its label so adding a stream never shifts another.
#[derive(Resource, Debug, Clone)]
pub struct RngStreams {
    seed: u64,
    streams: OrderedMap<String, Rng>,
}

impl RngStreams {
    /// Streams derived from `seed`.
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            streams: OrderedMap::new(),
        }
    }

    /// The world seed.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The stream named `label`, created on first use.
    pub fn get(&mut self, label: &str) -> &mut Rng {
        if !self.streams.contains_key(label) {
            self.streams
                .insert(label.to_owned(), Rng::seed_from_label(self.seed, label));
        }
        self.streams.get_mut(label).expect("inserted")
    }
}

impl StableHash for RngStreams {
    fn stable_hash(&self, h: &mut StateHasher) {
        for (label, rng) in self.streams.iter() {
            label.stable_hash(h);
            rng.stable_hash(h);
        }
    }
}

type HashFn = Box<dyn FnMut(&mut World, &mut StateHasher) + Send + Sync>;

/// The registered parts of the simulation state (a resource).
#[derive(Resource, Default)]
pub struct StateParts {
    parts: Vec<(&'static str, HashFn)>,
}

/// One tick's state hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickHash {
    /// The tick (from [`Clock::tick`]).
    pub tick: u64,
    /// Hash of every part together.
    pub total: StateHash,
    /// Hash of each registered part, in registration order.
    pub parts: Vec<(&'static str, StateHash)>,
}

/// Per-tick state hashes (a resource).
#[derive(Resource, Debug, Clone)]
pub struct TickJournal {
    /// Up to twice as many as `limit`, so that the old ones go all at once.
    records: Vec<TickHash>,
    limit: usize,
}

impl Default for TickJournal {
    /// Keeps the last [`TickJournal::LIMIT`] ticks.
    fn default() -> Self {
        Self::with_limit(Self::LIMIT)
    }
}

impl TickJournal {
    /// How many ticks a journal keeps unless told otherwise: an hour at 20
    /// ticks a second.
    pub const LIMIT: usize = 72_000;

    /// Keeps the last `limit` ticks (`usize::MAX`: all of them).
    pub fn with_limit(limit: usize) -> Self {
        Self {
            records: Vec::new(),
            limit,
        }
    }

    /// The recorded ticks, oldest first.
    pub fn records(&self) -> &[TickHash] {
        &self.records[self.records.len().saturating_sub(self.limit)..]
    }

    /// The most recent tick's hash.
    pub fn last(&self) -> Option<&TickHash> {
        self.records().last()
    }

    /// Adds a record (used by the runtime; also for loading a saved journal).
    pub fn push(&mut self, record: TickHash) {
        self.records.push(record);
        if self.records.len() >= self.limit.saturating_mul(2) {
            self.records.drain(..self.records.len() - self.limit);
        }
    }

    /// The first tick where `actual` differs from `self` (the expected run),
    /// comparing ticks both journals recorded.
    pub fn first_divergence(&self, actual: &TickJournal) -> Option<Divergence> {
        let theirs: std::collections::HashMap<u64, &TickHash> =
            actual.records().iter().map(|r| (r.tick, r)).collect();
        for expected in self.records() {
            let Some(got) = theirs.get(&expected.tick) else {
                continue;
            };
            if got.total != expected.total {
                let parts = expected
                    .parts
                    .iter()
                    .filter(|(name, hash)| {
                        got.parts
                            .iter()
                            .find(|(n, _)| n == name)
                            .is_none_or(|(_, h)| h != hash)
                    })
                    .map(|(name, _)| *name)
                    .collect();
                return Some(Divergence {
                    tick: expected.tick,
                    expected: expected.total,
                    actual: got.total,
                    parts,
                });
            }
        }
        None
    }
}

/// Where two runs first differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Divergence {
    /// First differing tick.
    pub tick: u64,
    /// Expected total hash.
    pub expected: StateHash,
    /// Actual total hash.
    pub actual: StateHash,
    /// Registered parts whose hashes differ (component or resource names).
    pub parts: Vec<&'static str>,
}

impl fmt::Display for Divergence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "first divergence at tick {}: expected {}, got {}; differing parts: {}",
            self.tick,
            self.expected,
            self.actual,
            self.parts.join(", ")
        )
    }
}

/// Deterministic mode.
///
/// * `PreTick`, `FixedTick` and `PostTick` become [`ScheduleMode::Ordered`].
/// * Inserts [`RngStreams`] seeded with `seed`, [`StateParts`] and a
///   [`TickJournal`], and hashes the registered state after every tick.
#[derive(Clone, Copy, Debug)]
pub struct Determinism {
    /// The world seed.
    pub seed: u64,
}

impl Plugin for Determinism {
    fn build(&self, app: &mut App) {
        app.set_schedule_mode(PreTick, ScheduleMode::Ordered)
            .set_schedule_mode(FixedTick, ScheduleMode::Ordered)
            .set_schedule_mode(PostTick, ScheduleMode::Ordered)
            .insert_resource(RngStreams::new(self.seed))
            .init_resource::<StateParts>()
            .init_resource::<TickJournal>()
            .add_systems(TickEnd, record_tick_hash);
    }
}

fn hash_parts(world: &mut World) -> (StateHash, Vec<(&'static str, StateHash)>) {
    let mut parts = world.remove_resource::<StateParts>().unwrap_or_default();
    let mut total = StateHasher::new();
    let mut hashes = Vec::with_capacity(parts.parts.len());
    for (name, hash) in &mut parts.parts {
        let mut h = StateHasher::new();
        hash(world, &mut h);
        let part = h.finish();
        total.write(name.as_bytes());
        total.write_u64(part.value());
        hashes.push((*name, part));
    }
    world.insert_resource(parts);
    (total.finish(), hashes)
}

/// Hashes the registered state into the journal.
pub fn record_tick_hash(world: &mut World) {
    let tick = world.resource::<Clock>().tick();
    let (total, parts) = hash_parts(world);
    let mut journal = world.resource_mut::<TickJournal>();
    journal.push(TickHash { tick, total, parts });
}

/// Hashes the whole registered state now, as [`TickHash::total`].
pub fn state_hash(world: &mut World) -> StateHash {
    hash_parts(world).0
}

/// Registration of state parts on [`App`].
pub trait DeterminismExt {
    /// Hashes every entity's `C` each tick, in entity order, also of those
    /// that queries leave out because they rest.
    fn hash_component<C: Component + StableHash>(&mut self) -> &mut Self;
    /// Hashes the resource `R` each tick (if present).
    fn hash_resource<R: Resource + StableHash>(&mut self) -> &mut Self;
    /// Hashes custom state each tick.
    fn hash_state(
        &mut self,
        name: &'static str,
        f: impl FnMut(&mut World, &mut StateHasher) + Send + Sync + 'static,
    ) -> &mut Self;
}

impl DeterminismExt for App {
    fn hash_component<C: Component + StableHash>(&mut self) -> &mut Self {
        let mut state: Option<QueryState<(Entity, &C)>> = None;
        self.hash_state(std::any::type_name::<C>(), move |world, h| {
            let q = state.get_or_insert_with(|| {
                // Asking for whether they rest makes a query leave none out.
                let mut access = FilteredAccess::default();
                if let Some(filters) = world.get_resource::<DefaultQueryFilters>() {
                    for resting in filters.disabling_ids() {
                        access.access_mut().add_archetypal(resting);
                    }
                }
                let mut query = QueryBuilder::new(world);
                query.extend_access(access);
                query.build()
            });
            let mut rows: Vec<(u64, StateHash)> = q
                .iter(world)
                .map(|(e, c)| {
                    let mut ch = StateHasher::new();
                    c.stable_hash(&mut ch);
                    (e.to_bits(), ch.finish())
                })
                .collect();
            rows.sort_unstable_by_key(|r| r.0);
            h.write_u64(rows.len() as u64);
            for (e, c) in rows {
                h.write_u64(e);
                h.write_u64(c.value());
            }
        })
    }

    fn hash_resource<R: Resource + StableHash>(&mut self) -> &mut Self {
        self.hash_state(std::any::type_name::<R>(), |world, h| {
            match world.get_resource::<R>() {
                Some(r) => {
                    h.write_u8(1);
                    r.stable_hash(h);
                }
                None => h.write_u8(0),
            }
        })
    }

    fn hash_state(
        &mut self,
        name: &'static str,
        f: impl FnMut(&mut World, &mut StateHasher) + Send + Sync + 'static,
    ) -> &mut Self {
        self.init_resource::<StateParts>();
        self.world_mut()
            .resource_mut::<StateParts>()
            .parts
            .push((name, Box::new(f)));
        self
    }
}
