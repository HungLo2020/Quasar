//! Server-authoritative replication of ECS entities.
//!
//! The server marks entities with [`Replicate`] and a [`NetworkId`] and
//! registers the component types clients may see ([`Registry`]). Each tick
//! [`ReplicationServer::update`] works out, per client, which entities are
//! relevant ([`Interest`]), what changed since that client was last told
//! (component values compared as encoded bytes), and writes spawns,
//! component sets and removals, and despawns through a [`Codec`] into one
//! message per client, highest priority first, within the client's byte
//! budget. Entities left out keep accumulating priority, so nothing starves.
//! Send the messages on a reliable channel;
//! [`ReplicationClient::apply`] mirrors them into the client's world.
//!
//! The core produces [`Change`]s and a codec writes the bytes, so a game can
//! keep its own wire protocol (MattMC's packets, for example) while the
//! engine decides what to send. [`QuasarCodec`] is the default.
use quasar_ecs::ids::{NetworkId, NetworkIds};
use quasar_ecs::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::{Any, TypeId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub use crate::endpoint::ConnectionId;

/// Marks a server entity for replication (it also needs a [`NetworkId`]).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Replicate;

/// How urgently an entity's changes go out (default 1).
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ReplicationPriority(pub f32);

/// Marks a client entity created by replication.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Replica;

/// A registered component type, by registration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ComponentKind(pub u16);

/// A decoded value on its way into a world.
pub type Value = Box<dyn Any + Send + Sync>;

type ReadFn = fn(&World, Entity) -> Option<(Value, Vec<u8>)>;

struct Kind {
    name: &'static str,
    type_id: TypeId,
    read: ReadFn,
    decode: fn(&[u8]) -> Option<Value>,
    insert: fn(&mut World, Entity, Value) -> bool,
    remove: fn(&mut World, Entity),
}

/// Replicated component types. Server and client must register the same
/// types in the same order.
#[derive(Default)]
pub struct Registry {
    kinds: Vec<Kind>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<C>(&mut self) -> ComponentKind
    where
        C: Component + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        if let Some(kind) = self.kind_of::<C>() {
            return kind;
        }
        self.kinds.push(Kind {
            name: std::any::type_name::<C>(),
            type_id: TypeId::of::<C>(),
            read: |world, entity| {
                let c = world.get::<C>(entity)?;
                let bytes = postcard::to_allocvec(c).ok()?;
                Some((Box::new(c.clone()), bytes))
            },
            decode: |bytes| {
                postcard::from_bytes::<C>(bytes)
                    .ok()
                    .map(|c| Box::new(c) as Value)
            },
            insert: |world, entity, value| match value.downcast::<C>() {
                Ok(c) => {
                    world.entity_mut(entity).insert(*c);
                    true
                }
                Err(_) => false,
            },
            remove: |world, entity| {
                world.entity_mut(entity).remove::<C>();
            },
        });
        ComponentKind(self.kinds.len() as u16 - 1)
    }

    pub fn kind_of<C: 'static>(&self) -> Option<ComponentKind> {
        self.kinds
            .iter()
            .position(|k| k.type_id == TypeId::of::<C>())
            .map(|i| ComponentKind(i as u16))
    }

    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    pub fn name(&self, kind: ComponentKind) -> Option<&'static str> {
        self.kinds.get(kind.0 as usize).map(|k| k.name)
    }

    /// Decodes the default encoding (postcard) of a value.
    pub fn decode(&self, kind: ComponentKind, bytes: &[u8]) -> Option<Value> {
        (self.kinds.get(kind.0 as usize)?.decode)(bytes)
    }
}

/// One change for one client.
pub enum Change<'a> {
    Spawn(NetworkId),
    Despawn(NetworkId),
    Set {
        id: NetworkId,
        kind: ComponentKind,
        /// The component, for codecs with their own formats.
        value: &'a (dyn Any + Send + Sync),
        /// Its default encoding.
        bytes: &'a [u8],
    },
    Remove {
        id: NetworkId,
        kind: ComponentKind,
    },
}

/// A change read back by a codec.
pub enum Decoded {
    Spawn(NetworkId),
    Despawn(NetworkId),
    Set {
        id: NetworkId,
        kind: ComponentKind,
        value: Value,
    },
    Remove {
        id: NetworkId,
        kind: ComponentKind,
    },
}

/// Replication errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicateError(pub String);

impl std::fmt::Display for ReplicateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ReplicateError {}

fn err(msg: impl Into<String>) -> ReplicateError {
    ReplicateError(msg.into())
}

/// Writes changes as bytes and reads them back.
pub trait Codec {
    /// Starts a message for `tick`.
    fn begin(&mut self, tick: u32, out: &mut Vec<u8>);
    fn write(&mut self, registry: &Registry, change: &Change<'_>, out: &mut Vec<u8>);
    fn read(
        &mut self,
        registry: &Registry,
        bytes: &[u8],
    ) -> Result<(u32, Vec<Decoded>), ReplicateError>;
}

/// Quasar's default codec: a tag byte, LEB128 ids and lengths, and each
/// component's postcard encoding.
#[derive(Clone, Copy, Debug, Default)]
pub struct QuasarCodec;

fn varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn read_varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let (b, rest) = bytes.split_first()?;
        *bytes = rest;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

impl Codec for QuasarCodec {
    fn begin(&mut self, tick: u32, out: &mut Vec<u8>) {
        varint(out, u64::from(tick));
    }
    fn write(&mut self, _: &Registry, change: &Change<'_>, out: &mut Vec<u8>) {
        match change {
            Change::Spawn(id) => {
                out.push(0);
                varint(out, u64::from(id.0));
            }
            Change::Despawn(id) => {
                out.push(1);
                varint(out, u64::from(id.0));
            }
            Change::Set {
                id, kind, bytes, ..
            } => {
                out.push(2);
                varint(out, u64::from(id.0));
                varint(out, u64::from(kind.0));
                varint(out, bytes.len() as u64);
                out.extend_from_slice(bytes);
            }
            Change::Remove { id, kind } => {
                out.push(3);
                varint(out, u64::from(id.0));
                varint(out, u64::from(kind.0));
            }
        }
    }
    fn read(
        &mut self,
        registry: &Registry,
        mut bytes: &[u8],
    ) -> Result<(u32, Vec<Decoded>), ReplicateError> {
        let b = &mut bytes;
        let tick = read_varint(b).ok_or_else(|| err("truncated tick"))? as u32;
        let mut out = Vec::new();
        while let Some((&tag, rest)) = b.split_first() {
            *b = rest;
            let id = NetworkId(read_varint(b).ok_or_else(|| err("truncated id"))? as u32);
            out.push(match tag {
                0 => Decoded::Spawn(id),
                1 => Decoded::Despawn(id),
                2 | 3 => {
                    let kind =
                        ComponentKind(read_varint(b).ok_or_else(|| err("truncated kind"))? as u16);
                    if tag == 3 {
                        Decoded::Remove { id, kind }
                    } else {
                        let len = read_varint(b).ok_or_else(|| err("truncated length"))? as usize;
                        if b.len() < len {
                            return Err(err("truncated value"));
                        }
                        let (value, rest) = b.split_at(len);
                        *b = rest;
                        let value = registry
                            .decode(kind, value)
                            .ok_or_else(|| err(format!("bad value for kind {}", kind.0)))?;
                        Decoded::Set { id, kind, value }
                    }
                }
                other => return Err(err(format!("unknown change tag {other}"))),
            });
        }
        Ok((tick, out))
    }
}

/// Which entities a client should know about.
pub trait Interest {
    fn relevant(&self, client: ConnectionId, world: &World, entity: Entity) -> bool;
}

/// Every replicated entity is relevant to every client.
#[derive(Clone, Copy, Debug, Default)]
pub struct Everyone;

impl Interest for Everyone {
    fn relevant(&self, _: ConnectionId, _: &World, _: Entity) -> bool {
        true
    }
}

impl<F: Fn(ConnectionId, &World, Entity) -> bool> Interest for F {
    fn relevant(&self, client: ConnectionId, world: &World, entity: Entity) -> bool {
        self(client, world, entity)
    }
}

/// What one client has been told.
#[derive(Default)]
struct View {
    known: BTreeMap<NetworkId, BTreeMap<ComponentKind, Vec<u8>>>,
    priority: BTreeMap<NetworkId, f32>,
    stats: ViewStats,
}

/// Per-client counters from the last update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewStats {
    /// Entities the client knows.
    pub known: usize,
    /// Bytes of the last message (0 when nothing changed).
    pub bytes: usize,
    /// Entities with changes left for later ticks by the budget.
    pub deferred: usize,
    pub spawns: usize,
    pub sets: usize,
    pub despawns: usize,
}

struct Current {
    entity: Entity,
    priority: f32,
    values: Vec<(ComponentKind, Value, Vec<u8>)>,
}

/// The server side of replication.
pub struct ReplicationServer<C: Codec = QuasarCodec> {
    registry: Arc<Registry>,
    codec: C,
    views: BTreeMap<ConnectionId, View>,
    /// Most bytes per client per update (at least one entity always goes).
    pub budget: usize,
    tick: u32,
}

impl ReplicationServer<QuasarCodec> {
    pub fn new(registry: Arc<Registry>) -> Self {
        Self::with_codec(registry, QuasarCodec)
    }
}

impl<C: Codec> ReplicationServer<C> {
    pub fn with_codec(registry: Arc<Registry>, codec: C) -> Self {
        Self {
            registry,
            codec,
            views: BTreeMap::new(),
            budget: 64 * 1024,
            tick: 0,
        }
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    /// Starts replicating to `client` (a late joiner gets everything).
    pub fn add_client(&mut self, client: ConnectionId) {
        self.views.entry(client).or_default();
    }

    pub fn remove_client(&mut self, client: ConnectionId) {
        self.views.remove(&client);
    }

    pub fn clients(&self) -> Vec<ConnectionId> {
        self.views.keys().copied().collect()
    }

    pub fn stats(&self, client: ConnectionId) -> Option<ViewStats> {
        self.views.get(&client).map(|v| v.stats)
    }

    /// One message per client with anything to say; send each reliably.
    pub fn update(
        &mut self,
        world: &mut World,
        interest: &impl Interest,
    ) -> Vec<(ConnectionId, Vec<u8>)> {
        self.tick = self.tick.wrapping_add(1);
        let mut query = world
            .query_filtered::<(Entity, &NetworkId, Option<&ReplicationPriority>), With<Replicate>>(
            );
        let entities: Vec<(Entity, NetworkId, f32)> = query
            .iter(world)
            .map(|(e, id, p)| (e, *id, p.map_or(1.0, |p| p.0)))
            .collect();
        let mut current: BTreeMap<NetworkId, Current> = BTreeMap::new();
        for (entity, id, priority) in entities {
            let values = self
                .registry
                .kinds
                .iter()
                .enumerate()
                .filter_map(|(i, k)| {
                    (k.read)(world, entity).map(|(v, b)| (ComponentKind(i as u16), v, b))
                })
                .collect();
            current.insert(
                id,
                Current {
                    entity,
                    priority,
                    values,
                },
            );
        }
        let mut out = Vec::new();
        let registry = self.registry.clone();
        for (&client, view) in &mut self.views {
            let mut msg = Vec::new();
            self.codec.begin(self.tick, &mut msg);
            let header = msg.len();
            let mut stats = ViewStats::default();
            let relevant: BTreeSet<NetworkId> = current
                .iter()
                .filter(|(_, c)| interest.relevant(client, world, c.entity))
                .map(|(id, _)| *id)
                .collect();
            // Leaves first: they are small and free the client's memory.
            let gone: Vec<NetworkId> = view
                .known
                .keys()
                .filter(|id| !relevant.contains(id))
                .copied()
                .collect();
            for id in gone {
                self.codec.write(&registry, &Change::Despawn(id), &mut msg);
                view.known.remove(&id);
                view.priority.remove(&id);
                stats.despawns += 1;
            }
            // Entities with changes, by accumulated priority.
            let mut dirty = Vec::new();
            for id in &relevant {
                let c = &current[id];
                let known = view.known.get(id);
                let changed = match known {
                    None => true,
                    Some(k) => {
                        k.len() != c.values.len()
                            || c.values.iter().any(|(kind, _, b)| k.get(kind) != Some(b))
                    }
                };
                if changed {
                    let boost = if known.is_none() { 4.0 } else { 1.0 };
                    let p = view.priority.entry(*id).or_insert(0.0);
                    *p += c.priority * boost;
                    dirty.push((*p, *id));
                } else {
                    view.priority.remove(id);
                }
            }
            dirty.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut written = 0;
            for (_, id) in &dirty {
                let mark = msg.len();
                let c = &current[id];
                let known = view.known.get(id).cloned();
                if known.is_none() {
                    self.codec.write(&registry, &Change::Spawn(*id), &mut msg);
                }
                let mut sets = 0;
                for (kind, value, bytes) in &c.values {
                    if known.as_ref().and_then(|k| k.get(kind)) != Some(bytes) {
                        self.codec.write(
                            &registry,
                            &Change::Set {
                                id: *id,
                                kind: *kind,
                                value: value.as_ref(),
                                bytes,
                            },
                            &mut msg,
                        );
                        sets += 1;
                    }
                }
                if let Some(k) = &known {
                    for kind in k.keys() {
                        if !c.values.iter().any(|(v, _, _)| v == kind) {
                            self.codec.write(
                                &registry,
                                &Change::Remove {
                                    id: *id,
                                    kind: *kind,
                                },
                                &mut msg,
                            );
                        }
                    }
                }
                if msg.len() - header > self.budget && written > 0 {
                    msg.truncate(mark);
                    break;
                }
                written += 1;
                stats.sets += sets;
                stats.spawns += usize::from(known.is_none());
                view.known.insert(
                    *id,
                    c.values.iter().map(|(k, _, b)| (*k, b.clone())).collect(),
                );
                view.priority.remove(id);
            }
            stats.deferred = dirty.len() - written;
            stats.known = view.known.len();
            if msg.len() > header {
                stats.bytes = msg.len();
                out.push((client, msg));
            }
            view.stats = stats;
        }
        out
    }
}

/// Counts from one applied message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyStats {
    pub spawned: usize,
    pub despawned: usize,
    pub set: usize,
    pub removed: usize,
}

/// The client side: mirrors replicated entities into a world.
pub struct ReplicationClient<C: Codec = QuasarCodec> {
    registry: Arc<Registry>,
    codec: C,
    entities: BTreeMap<NetworkId, Entity>,
    /// The server tick of the last applied message.
    pub tick: u32,
}

impl ReplicationClient<QuasarCodec> {
    pub fn new(registry: Arc<Registry>) -> Self {
        Self::with_codec(registry, QuasarCodec)
    }
}

impl<C: Codec> ReplicationClient<C> {
    pub fn with_codec(registry: Arc<Registry>, codec: C) -> Self {
        Self {
            registry,
            codec,
            entities: BTreeMap::new(),
            tick: 0,
        }
    }

    /// The client entity mirroring server entity `id`.
    pub fn entity(&self, id: NetworkId) -> Option<Entity> {
        self.entities.get(&id).copied()
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// Applies one server message. Needs a `NetworkIds` resource.
    pub fn apply(&mut self, world: &mut World, bytes: &[u8]) -> Result<ApplyStats, ReplicateError> {
        let (tick, changes) = self.codec.read(&self.registry, bytes)?;
        self.tick = tick;
        if !world.contains_resource::<NetworkIds>() {
            world.init_resource::<NetworkIds>();
        }
        let mut stats = ApplyStats::default();
        for change in changes {
            match change {
                Decoded::Spawn(id) => {
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        self.entities.entry(id)
                    {
                        slot.insert(world.spawn((id, Replica)).id());
                        stats.spawned += 1;
                    }
                }
                Decoded::Despawn(id) => {
                    if let Some(e) = self.entities.remove(&id) {
                        world.despawn(e);
                        stats.despawned += 1;
                    }
                }
                Decoded::Set { id, kind, value } => {
                    let e = self
                        .entities
                        .get(&id)
                        .ok_or_else(|| err(format!("set on unknown entity {}", id.0)))?;
                    let k = self
                        .registry
                        .kinds
                        .get(kind.0 as usize)
                        .ok_or_else(|| err("unknown kind"))?;
                    if !(k.insert)(world, *e, value) {
                        return Err(err("value of the wrong type"));
                    }
                    stats.set += 1;
                }
                Decoded::Remove { id, kind } => {
                    if let (Some(e), Some(k)) = (
                        self.entities.get(&id),
                        self.registry.kinds.get(kind.0 as usize),
                    ) {
                        (k.remove)(world, *e);
                        stats.removed += 1;
                    }
                }
            }
        }
        Ok(stats)
    }
}
