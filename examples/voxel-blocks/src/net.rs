//! Networked play for the voxel fixture (engine Phase 4).
//!
//! The 20 Hz server ([`crate::server`]) runs behind a `quasar-replicate`
//! endpoint. One client named `player` drives the player; every other
//! client is a bot with its own avatar entity. The server steps tick `t`
//! only once every client's command for `t` has arrived, so a run gives
//! the same results over TCP, UDP or the in-memory link of listen mode.
//!
//! After each tick the server replicates mobs and avatars through
//! [`VoxelCodec`] (this game's own wire format, not Quasar's default) and
//! sends a status line (player position, world hash) to every client.
//!
//! Listen mode ([`ListenGame`]) is singleplayer: the same server and client
//! in one process over [`ListenLink`].

use std::collections::BTreeMap;
use std::io;

use quasar_ecs::prelude::*;
use quasar_math::IVec3;
use quasar_replicate::{
    Change, Channel, Client, Codec, ComponentKind, ConnectionId, Decoded, EndpointConfig, Event,
    Everyone, ListenLink, MemoryTransport, Registry, Replicate, ReplicateError, ReplicationClient,
    ReplicationServer, Server, Transport,
};
use quasar_runtime::prelude::*;
use std::sync::Arc;

use crate::server::{Blocks, Mob, NextInput, ServerSettings, server_app};
use crate::world::Input;

/// The client name that drives the player; all others are bots.
pub const PLAYER: &str = "player";

const COMMAND: u8 = 1;
const REPLICATION: u8 = 2;
const STATUS: u8 = 3;

/// A bot's avatar (a replicated component).
#[derive(Component, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Avatar {
    /// Feet position in blocks.
    pub position: [f64; 3],
    /// Heading in radians.
    pub heading: f32,
}

impl StableHash for Avatar {
    fn stable_hash(&self, h: &mut quasar_sim::StateHasher) {
        self.position.stable_hash(h);
        self.heading.stable_hash(h);
    }
}

/// A bot's command for one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BotInput {
    /// Heading change in radians.
    pub turn: f32,
    /// Walk forward this tick.
    pub walk: bool,
}

/// The pending bot command (a component, not replicated).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct AvatarInput(pub BotInput);

/// Marker for the avatar tick list.
pub struct Avatars;

/// The scripted player: walks, turns, jumps, builds and digs.
pub fn scripted_input(tick: u32) -> Input {
    Input {
        forward: if tick % 90 < 70 { 1.0 } else { 0.0 },
        strafe: if tick % 160 > 140 { 0.5 } else { 0.0 },
        look: [0.02 * ((tick / 45) % 3) as f32 - 0.02, 0.0],
        jump: tick.is_multiple_of(40),
        place: tick % 50 == 25,
        remove: tick % 70 == 35,
        cycle: i32::from(tick.is_multiple_of(200)),
        ..Input::default()
    }
}

/// A scripted bot: wanders with turns drawn from its seed.
pub fn bot_input(seed: u32, tick: u32) -> BotInput {
    let h = (seed.wrapping_mul(0x9e37_79b9) ^ tick.wrapping_mul(0x85eb_ca6b)).rotate_left(13);
    BotInput {
        turn: if h.is_multiple_of(13) { 0.6 } else { 0.0 },
        walk: !h.is_multiple_of(7),
    }
}

fn encode_input(out: &mut Vec<u8>, i: &Input) {
    for v in [i.forward, i.strafe, i.look[0], i.look[1]] {
        out.extend_from_slice(&v.to_bits().to_le_bytes());
    }
    let flags = u8::from(i.jump)
        | u8::from(i.descend) << 1
        | u8::from(i.place) << 2
        | u8::from(i.remove) << 3
        | u8::from(i.toggle_fly) << 4
        | u8::from(i.slot.is_some()) << 5;
    out.push(flags);
    out.push(i.slot.unwrap_or(0) as u8);
    out.extend_from_slice(&i.cycle.to_le_bytes());
}

fn take<const N: usize>(b: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = b.split_at_checked(N)?;
    *b = rest;
    head.try_into().ok()
}

fn f32_at(b: &mut &[u8]) -> Option<f32> {
    Some(f32::from_bits(u32::from_le_bytes(take(b)?)))
}

fn f64_at(b: &mut &[u8]) -> Option<f64> {
    Some(f64::from_bits(u64::from_le_bytes(take(b)?)))
}

fn u32_at(b: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(take(b)?))
}

fn decode_input(b: &mut &[u8]) -> Option<Input> {
    let (forward, strafe, yaw, pitch) = (f32_at(b)?, f32_at(b)?, f32_at(b)?, f32_at(b)?);
    let [flags, slot] = take(b)?;
    let cycle = i32::from_le_bytes(take(b)?);
    Some(Input {
        forward,
        strafe,
        look: [yaw, pitch],
        jump: flags & 1 != 0,
        descend: flags & 2 != 0,
        place: flags & 4 != 0,
        remove: flags & 8 != 0,
        toggle_fly: flags & 16 != 0,
        slot: (flags & 32 != 0).then_some(slot as usize),
        cycle,
    })
}

/// The voxel fixture's replication format: fixed-width little-endian
/// records with exact `f64` positions, instead of Quasar's varint and
/// postcard default. Mobs and avatars have dedicated tags; any other
/// registered component falls back to its default encoding.
#[derive(Clone, Copy, Debug, Default)]
pub struct VoxelCodec;

const SPAWN: u8 = 0;
const DESPAWN: u8 = 1;
const SET_MOB: u8 = 2;
const SET_AVATAR: u8 = 3;
const SET_OTHER: u8 = 4;
const REMOVE: u8 = 5;

impl Codec for VoxelCodec {
    fn begin(&mut self, tick: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&tick.to_le_bytes());
    }

    fn write(&mut self, _: &Registry, change: &Change<'_>, out: &mut Vec<u8>) {
        match change {
            Change::Spawn(id) => {
                out.push(SPAWN);
                out.extend_from_slice(&id.0.to_le_bytes());
            }
            Change::Despawn(id) => {
                out.push(DESPAWN);
                out.extend_from_slice(&id.0.to_le_bytes());
            }
            Change::Set {
                id,
                kind,
                value,
                bytes,
            } => {
                if let Some(mob) = value.downcast_ref::<Mob>() {
                    out.push(SET_MOB);
                    out.extend_from_slice(&id.0.to_le_bytes());
                    for v in mob.position {
                        out.extend_from_slice(&v.to_bits().to_le_bytes());
                    }
                    out.extend_from_slice(&mob.heading.to_bits().to_le_bytes());
                    out.extend_from_slice(&mob.age.to_le_bytes());
                } else if let Some(avatar) = value.downcast_ref::<Avatar>() {
                    out.push(SET_AVATAR);
                    out.extend_from_slice(&id.0.to_le_bytes());
                    for v in avatar.position {
                        out.extend_from_slice(&v.to_bits().to_le_bytes());
                    }
                    out.extend_from_slice(&avatar.heading.to_bits().to_le_bytes());
                } else {
                    out.push(SET_OTHER);
                    out.extend_from_slice(&id.0.to_le_bytes());
                    out.extend_from_slice(&kind.0.to_le_bytes());
                    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    out.extend_from_slice(bytes);
                }
            }
            Change::Remove { id, kind } => {
                out.push(REMOVE);
                out.extend_from_slice(&id.0.to_le_bytes());
                out.extend_from_slice(&kind.0.to_le_bytes());
            }
        }
    }

    fn read(
        &mut self,
        registry: &Registry,
        mut bytes: &[u8],
    ) -> Result<(u32, Vec<Decoded>), ReplicateError> {
        let bad = || ReplicateError("truncated voxel replication message".into());
        let b = &mut bytes;
        let tick = u32_at(b).ok_or_else(bad)?;
        let mut out = Vec::new();
        while let Some([tag]) = take::<1>(b) {
            let id = NetworkId(u32_at(b).ok_or_else(bad)?);
            out.push(match tag {
                SPAWN => Decoded::Spawn(id),
                DESPAWN => Decoded::Despawn(id),
                SET_MOB => {
                    let position = [
                        f64_at(b).ok_or_else(bad)?,
                        f64_at(b).ok_or_else(bad)?,
                        f64_at(b).ok_or_else(bad)?,
                    ];
                    let heading = f32_at(b).ok_or_else(bad)?;
                    let age = u32_at(b).ok_or_else(bad)?;
                    Decoded::Set {
                        id,
                        kind: kind_of::<Mob>(registry)?,
                        value: Box::new(Mob {
                            position,
                            heading,
                            age,
                        }),
                    }
                }
                SET_AVATAR => {
                    let position = [
                        f64_at(b).ok_or_else(bad)?,
                        f64_at(b).ok_or_else(bad)?,
                        f64_at(b).ok_or_else(bad)?,
                    ];
                    let heading = f32_at(b).ok_or_else(bad)?;
                    Decoded::Set {
                        id,
                        kind: kind_of::<Avatar>(registry)?,
                        value: Box::new(Avatar { position, heading }),
                    }
                }
                SET_OTHER => {
                    let kind = ComponentKind(u16::from_le_bytes(take(b).ok_or_else(bad)?));
                    let len = u32_at(b).ok_or_else(bad)? as usize;
                    let (value, rest) = b.split_at_checked(len).ok_or_else(bad)?;
                    *b = rest;
                    let value = registry
                        .decode(kind, value)
                        .ok_or_else(|| ReplicateError(format!("bad value for kind {}", kind.0)))?;
                    Decoded::Set { id, kind, value }
                }
                REMOVE => Decoded::Remove {
                    id,
                    kind: ComponentKind(u16::from_le_bytes(take(b).ok_or_else(bad)?)),
                },
                other => return Err(ReplicateError(format!("unknown voxel tag {other}"))),
            });
        }
        Ok((tick, out))
    }
}

fn kind_of<C: 'static>(registry: &Registry) -> Result<ComponentKind, ReplicateError> {
    registry
        .kind_of::<C>()
        .ok_or_else(|| ReplicateError(format!("{} not registered", std::any::type_name::<C>())))
}

/// The replicated components (server and clients register the same).
pub fn registry() -> Arc<Registry> {
    let mut r = Registry::new();
    r.register::<Mob>();
    r.register::<Avatar>();
    Arc::new(r)
}

/// The server app with bot avatars, ticked after the mobs.
pub fn net_server_app(settings: ServerSettings, role: Role) -> App {
    let mut app = server_app(ServerSettings {
        autoplay: false,
        ..settings
    });
    app.set_role(role)
        .init_resource::<EntityOrder<Avatars>>()
        .hash_component::<Avatar>()
        .add_systems(FixedTick, tick_avatars);
    let step = app.world().resource::<Clock>().step_duration();
    app.set_time_source(TimeSource::Fixed(step));
    app
}

fn tick_avatars(world: &mut World) {
    run_in_order::<Avatars>(world, |world, entity| {
        let (mut avatar, input) = {
            let e = world.entity(entity);
            (
                *e.get::<Avatar>().unwrap(),
                e.get::<AvatarInput>().unwrap().0,
            )
        };
        avatar.heading += input.turn;
        if input.walk {
            let (sin, cos) = (avatar.heading.sin(), avatar.heading.cos());
            let x = avatar.position[0] + f64::from(cos) * 0.2;
            let z = avatar.position[2] + f64::from(sin) * 0.2;
            let terrain = &world.resource::<Blocks>().0.terrain;
            let y = terrain.height(x.floor() as i32, z.floor() as i32) + 1;
            avatar.position = [x, f64::from(y), z];
        }
        *world.get_mut::<Avatar>(entity).unwrap() = avatar;
    });
}

/// One client as the server sees it.
struct Peer {
    conn: ConnectionId,
    name: String,
    avatar: Option<Entity>,
    commands: BTreeMap<u32, Vec<u8>>,
}

/// Counters for a [`NetServer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerNetStats {
    /// Ticks stepped.
    pub ticks: u32,
    /// Replication bytes sent (all clients).
    pub replication_bytes: u64,
    /// Commands received.
    pub commands: u64,
}

/// The voxel server behind a network endpoint.
pub struct NetServer<T: Transport> {
    /// The server app (simulation, determinism journal).
    pub app: App,
    endpoint: Server<T>,
    replication: ReplicationServer<VoxelCodec>,
    expected: usize,
    max_ticks: u32,
    started: bool,
    peers: Vec<Peer>,
    stats: ServerNetStats,
}

impl<T: Transport> NetServer<T> {
    /// A server that starts once `expected` clients have connected and
    /// stops after `max_ticks` ticks.
    pub fn new(
        settings: ServerSettings,
        endpoint: Server<T>,
        role: Role,
        expected: usize,
        max_ticks: u32,
    ) -> Self {
        Self {
            app: net_server_app(settings, role),
            endpoint,
            replication: ReplicationServer::with_codec(registry(), VoxelCodec),
            expected,
            max_ticks,
            started: false,
            peers: Vec::new(),
            stats: ServerNetStats::default(),
        }
    }

    /// The endpoint (for listen mode's link, or diagnostics).
    pub fn endpoint_mut(&mut self) -> &mut Server<T> {
        &mut self.endpoint
    }

    /// Counters.
    pub fn stats(&self) -> ServerNetStats {
        self.stats
    }

    /// Ticks stepped.
    pub fn tick(&self) -> u32 {
        self.stats.ticks
    }

    /// Whether every tick has run.
    pub fn finished(&self) -> bool {
        self.stats.ticks >= self.max_ticks
    }

    /// Updates the endpoint, then [`process`](Self::process)es.
    pub fn update(&mut self, now: u64) -> io::Result<u32> {
        self.endpoint.update(now)?;
        Ok(self.process())
    }

    /// Handles network events and steps every tick whose commands have all
    /// arrived. Returns the ticks stepped.
    pub fn process(&mut self) -> u32 {
        for event in self.endpoint.take_events() {
            match event {
                Event::Connected(conn) if !self.started => self.peers.push(Peer {
                    conn,
                    name: self.endpoint.name(conn).unwrap_or_default().to_string(),
                    avatar: None,
                    commands: BTreeMap::new(),
                }),
                Event::Connected(conn) => self.endpoint.disconnect(conn, "game in progress"),
                Event::Message {
                    connection,
                    payload,
                    ..
                } => {
                    let mut b = payload.as_slice();
                    if let (Some([COMMAND]), Some(tick)) = (take::<1>(&mut b), u32_at(&mut b))
                        && let Some(peer) = self.peers.iter_mut().find(|p| p.conn == connection)
                        && tick > self.stats.ticks
                    {
                        peer.commands.insert(tick, b.to_vec());
                        self.stats.commands += 1;
                    }
                }
                Event::Disconnected(conn, _) => {
                    if let Some(i) = self.peers.iter().position(|p| p.conn == conn) {
                        let peer = self.peers.remove(i);
                        if let Some(avatar) = peer.avatar {
                            self.app.world_mut().despawn(avatar);
                        }
                        self.replication.remove_client(conn);
                    }
                }
                _ => {}
            }
        }
        if !self.started && self.peers.len() >= self.expected {
            self.start();
        }
        let mut stepped = 0;
        while self.started
            && !self.finished()
            && stepped < 8
            && self
                .peers
                .iter()
                .all(|p| p.commands.contains_key(&(self.stats.ticks + 1)))
        {
            self.step();
            stepped += 1;
        }
        stepped
    }

    fn start(&mut self) {
        self.started = true;
        // Name order, so a run never depends on who connected first.
        self.peers.sort_by(|a, b| a.name.cmp(&b.name));
        for peer in &mut self.peers {
            self.replication.add_client(peer.conn);
            if peer.name == PLAYER {
                continue;
            }
            let world = self.app.world_mut();
            let position = {
                let blocks = &world.resource::<Blocks>().0;
                let p = blocks.player.position;
                let (x, z) = (p.x.floor() as i32, p.z.floor() as i32);
                IVec3::new(x, blocks.terrain.height(x, z) + 1, z)
            };
            let id = world.resource_mut::<NetworkIds>().allocate();
            let avatar = world
                .spawn((
                    id,
                    Avatar {
                        position: [
                            f64::from(position.x) + 0.5,
                            f64::from(position.y),
                            f64::from(position.z) + 0.5,
                        ],
                        heading: 0.0,
                    },
                    AvatarInput::default(),
                    InOrder::<Avatars>::new(),
                ))
                .id();
            peer.avatar = Some(avatar);
        }
    }

    fn step(&mut self) {
        let tick = self.stats.ticks + 1;
        let world = self.app.world_mut();
        for peer in &mut self.peers {
            let command = peer.commands.remove(&tick).unwrap_or_default();
            let mut b = command.as_slice();
            match peer.avatar {
                None => world.resource_mut::<NextInput>().0 = decode_input(&mut b),
                Some(avatar) => {
                    let turn = f32_at(&mut b).unwrap_or(0.0);
                    let walk = take::<1>(&mut b).is_some_and(|[w]| w != 0);
                    world.get_mut::<AvatarInput>(avatar).unwrap().0 = BotInput { turn, walk };
                }
            }
        }
        self.app.update();
        self.stats.ticks = tick;
        let world = self.app.world_mut();
        let fresh: Vec<Entity> = world
            .query_filtered::<Entity, (Or<(With<Mob>, With<Avatar>)>, Without<Replicate>)>()
            .iter(world)
            .collect();
        for e in fresh {
            world.entity_mut(e).insert(Replicate);
        }
        for (conn, bytes) in self.replication.update(world, &Everyone) {
            let mut message = vec![REPLICATION];
            message.extend_from_slice(&bytes);
            self.stats.replication_bytes += bytes.len() as u64;
            self.endpoint.send(conn, Channel::Reliable, &message);
        }
        let status = status(world, tick);
        let mut message = vec![STATUS];
        status.encode(&mut message);
        self.endpoint.broadcast(Channel::Reliable, &message);
    }

    /// The server's mobs and avatars by network ID.
    pub fn entities(&mut self) -> Snapshot {
        snapshot(self.app.world_mut())
    }
}

/// What every client hears after each tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    /// The tick just stepped.
    pub tick: u32,
    /// The player's feet position.
    pub player: [f32; 3],
    /// The block world's state hash.
    pub world_hash: u64,
}

impl Status {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.tick.to_le_bytes());
        for v in self.player {
            out.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&self.world_hash.to_le_bytes());
    }

    fn decode(mut b: &[u8]) -> Option<Self> {
        let b = &mut b;
        Some(Self {
            tick: u32_at(b)?,
            player: [f32_at(b)?, f32_at(b)?, f32_at(b)?],
            world_hash: u64::from_le_bytes(take(b)?),
        })
    }
}

fn status(world: &World, tick: u32) -> Status {
    let blocks = &world.resource::<Blocks>().0;
    let p = blocks.player.position;
    Status {
        tick,
        player: [p.x, p.y, p.z],
        world_hash: blocks.state_hash(),
    }
}

/// Mobs and avatars by network ID.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Mobs.
    pub mobs: BTreeMap<u32, Mob>,
    /// Avatars.
    pub avatars: BTreeMap<u32, Avatar>,
}

fn snapshot(world: &mut World) -> Snapshot {
    let mut s = Snapshot::default();
    for (id, mob) in world.query::<(&NetworkId, &Mob)>().iter(world) {
        s.mobs.insert(id.0, *mob);
    }
    for (id, avatar) in world.query::<(&NetworkId, &Avatar)>().iter(world) {
        s.avatars.insert(id.0, *avatar);
    }
    s
}

/// A network client: the player or a bot, with a mirror of the server's
/// mobs and avatars in its own app.
pub struct NetClient<T: Transport> {
    /// The client app; its world holds the replicated entities.
    pub app: App,
    endpoint: Client<T>,
    replication: ReplicationClient<VoxelCodec>,
    bot: Option<u32>,
    sent: u32,
    lead: u32,
    /// Every status heard, in order.
    pub statuses: Vec<Status>,
}

impl<T: Transport> NetClient<T> {
    /// Wraps a connecting endpoint. Its name decides the role: [`PLAYER`]
    /// drives the player, any other name is a bot seeded by `bot_seed`.
    pub fn new(endpoint: Client<T>, name: &str, bot_seed: u32) -> Self {
        let mut app = App::new();
        app.set_role(Role::Client);
        Self {
            app,
            endpoint,
            replication: ReplicationClient::with_codec(registry(), VoxelCodec),
            bot: (name != PLAYER).then_some(bot_seed),
            sent: 0,
            lead: 4,
            statuses: Vec::new(),
        }
    }

    /// The endpoint.
    pub fn endpoint_mut(&mut self) -> &mut Client<T> {
        &mut self.endpoint
    }

    /// The last tick the server reported.
    pub fn last_tick(&self) -> u32 {
        self.statuses.last().map_or(0, |s| s.tick)
    }

    /// Updates the endpoint, then [`process`](Self::process)es.
    pub fn update(&mut self, now: u64) -> Result<(), ReplicateError> {
        self.endpoint
            .update(now)
            .map_err(|e| ReplicateError(e.to_string()))?;
        self.process()
    }

    /// Applies what arrived and sends commands up to a few ticks ahead.
    pub fn process(&mut self) -> Result<(), ReplicateError> {
        for event in self.endpoint.take_events() {
            if let Event::Message { payload, .. } = event {
                match payload.split_first() {
                    Some((&REPLICATION, rest)) => {
                        self.replication.apply(self.app.world_mut(), rest)?;
                    }
                    Some((&STATUS, rest)) => self.statuses.push(
                        Status::decode(rest).ok_or_else(|| ReplicateError("bad status".into()))?,
                    ),
                    _ => {}
                }
            }
        }
        if !self.endpoint.is_connected() {
            return Ok(());
        }
        while self.sent < self.last_tick() + self.lead {
            self.sent += 1;
            let tick = self.sent;
            let mut message = vec![COMMAND];
            message.extend_from_slice(&tick.to_le_bytes());
            match self.bot {
                None => encode_input(&mut message, &scripted_input(tick)),
                Some(seed) => {
                    let input = bot_input(seed, tick);
                    message.extend_from_slice(&input.turn.to_bits().to_le_bytes());
                    message.push(u8::from(input.walk));
                }
            }
            self.endpoint.send(Channel::Reliable, &message);
        }
        Ok(())
    }

    /// The mirrored mobs and avatars.
    pub fn entities(&mut self) -> Snapshot {
        snapshot(self.app.world_mut())
    }
}

/// Singleplayer in listen mode: the server and the player's client in one
/// process over an in-memory link, with the same code as a dedicated
/// server and a remote client.
pub struct ListenGame {
    link: ListenLink,
    /// The server (its app has [`Role::Listen`]).
    pub server: NetServer<MemoryTransport>,
    /// The local player's client.
    pub client: NetClient<MemoryTransport>,
}

impl ListenGame {
    /// A listen server for `ticks` ticks.
    pub fn new(settings: ServerSettings, ticks: u32) -> Self {
        let (link, endpoint, client) = ListenLink::new(PLAYER, EndpointConfig::default(), 50);
        Self {
            link,
            server: NetServer::new(settings, endpoint, Role::Listen, 1, ticks),
            client: NetClient::new(client, PLAYER, 0),
        }
    }

    /// One frame: move packets, step the server, update the client.
    pub fn frame(&mut self) -> Result<(), ReplicateError> {
        self.link
            .pump(
                self.server.endpoint_mut(),
                &mut [self.client.endpoint_mut()],
            )
            .map_err(|e| ReplicateError(e.to_string()))?;
        self.server.process();
        self.client.process()
    }

    /// Runs until the server has stepped every tick and the client has
    /// heard the last one, or `max_frames` pass.
    pub fn run(&mut self, max_frames: usize) -> Result<(), ReplicateError> {
        for _ in 0..max_frames {
            self.frame()?;
            if self.server.finished() && self.client.last_tick() == self.server.tick() {
                return Ok(());
            }
        }
        Err(ReplicateError(format!(
            "listen game stalled at server tick {} client tick {}",
            self.server.tick(),
            self.client.last_tick()
        )))
    }
}
