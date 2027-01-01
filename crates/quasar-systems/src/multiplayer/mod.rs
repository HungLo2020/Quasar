//! Games for several players: one computer runs the game, the others join.
//!
//! What everyone sees is marked with [`Shared`], in the scene file or in
//! code, and the player is a node with [`EachPlayer`]. The same game then
//! runs alone, as a host and as one who joined:
//!
//! ```
//! use quasar_systems::multiplayer::*;
//! use quasar_components::{ComponentsPlugin, Transform};
//! use quasar_input::Key;
//! use quasar_math::Vec3;
//! use quasar_runtime::prelude::*;
//! use serde::{Deserialize, Serialize};
//!
//! /// What a player wants to do in a tick.
//! #[derive(Component, Clone, Default, Serialize, Deserialize)]
//! struct Steering { x: f32, z: f32 }
//!
//! #[derive(Serialize, Deserialize)]
//! struct Paint { color: u8 }
//!
//! // On every computer, for its own player.
//! fn steer(input: Res<Input>, mut mine: Query<&mut Steering, With<Mine>>) {
//!     for mut steering in &mut mine {
//!         steering.x = if input.0.held(Key::KeyD) { 1.0 } else { 0.0 };
//!     }
//! }
//! // At the host for everyone, and at once for one's own player.
//! fn walk(mut players: Query<(&Steering, &mut Transform), Without<Replica>>) {
//!     for (steering, mut at) in &mut players {
//!         at.translation += Vec3::new(steering.x, 0.0, steering.z) * 0.1;
//!     }
//! }
//! // Only at the host.
//! fn paint(mut asked: MessageReader<Asked<Paint>>) {
//!     for asked in asked.read() {
//!         println!("{:?} wants {}", asked.by, asked.what.color);
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins((ComponentsPlugin, MultiplayerPlugin::default()));
//! app.add_player_input::<Steering>()
//!     .add_request::<Paint>()
//!     .add_systems(FixedTick, (steer, walk).chain())
//!     .add_systems(FixedTick, paint.run_if(decides));
//!
//! // A button in the menu.
//! let mut multiplayer = app.world_mut().resource_mut::<Multiplayer>();
//! multiplayer.host_on_port(0).unwrap();
//! println!("others join at {:?}", multiplayer.address());
//! ```
//!
//! # Who does what
//!
//! The host *decides*: its game rules, physics and creatures are the real
//! ones. Systems with rules get [`run_if(decides)`](decides), which is
//! always true for one who plays alone. At the others the entities are
//! copies ([`Replica`]) that follow, a moment later and smoothly. One's own
//! player is not: it moves at once, and is put right if the host saw it
//! otherwise. That happens in small steps, which may push it a little into
//! the ground or a wall: the physics components and the character get out
//! of there by themselves, and a game with collisions of its own has to.
//!
//! Who joined changes nothing by himself. He sends what his player does
//! ([`add_player_input`](MultiplayerAppExt::add_player_input)), and asks for
//! the rest ([`Ask`]). The host looks whether that is allowed.

mod follow;
pub mod friends;
// Without blocks, tiles and landscapes there is no ground to tell of.
#[cfg_attr(
    not(any(feature = "voxel", feature = "tilemap", feature = "terrain")),
    allow(dead_code, unused_variables, unused_mut)
)]
mod ground;
mod host;
mod joined;
mod players;
pub mod wire;

pub use players::Remembered;
pub(crate) use players::{Guest, for_save, remember};
pub use quasar_components::multiplayer::*;
pub use quasar_net::{AnyAddr, AnyTransport};

use crate::scenes::SceneSystems;
use host::Host;
use joined::Joined;
use quasar_components::InLevel;
use quasar_components::position::OriginSystems;
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::component::{ComponentId, Mutable};
use quasar_ecs::prelude::*;
use quasar_ecs::system::SystemParam;
use quasar_net::{Delayed, UdpTransport};
use quasar_reflect::{TypeRegistry, short_name};
use quasar_replicate::EndpointConfig;
use quasar_runtime::{
    AfterTick, App, FrameTime, InputSchedule, Plugin, PreTick, Role, Shutdown, TickEnd,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::TypeId;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

/// Lets a game be played by several, see [the module](self). Add it before
/// the game's own systems, or after: it doesn't matter.
#[derive(Clone, Debug)]
pub struct MultiplayerPlugin {
    /// Only games with the same number can play together. Change it when an
    /// old version of the game would misunderstand a new one.
    pub version: u16,
    pub settings: MultiplayerSettings,
    /// How messages are written: [`wire::UsualMessages`], or a format of the
    /// game's own.
    pub format: Arc<dyn wire::NetFormat>,
}

impl Default for MultiplayerPlugin {
    fn default() -> Self {
        Self {
            version: 0,
            settings: MultiplayerSettings::default(),
            format: Arc::new(wire::UsualMessages),
        }
    }
}

/// How a game is shared.
#[derive(Clone, Debug, PartialEq)]
pub struct MultiplayerSettings {
    /// How near a player has to be to get something, in units. Without it
    /// they get all that is in their level.
    pub reach: Option<f32>,
    /// How many can play, with the host.
    pub most: usize,
    /// How often a second others hear what moved.
    pub per_second: u32,
    /// Plays over a bad line, to try it out.
    pub bad_line: Option<BadLine>,
}

impl Default for MultiplayerSettings {
    fn default() -> Self {
        Self {
            reach: None,
            most: 8,
            per_second: 20,
            bad_line: None,
        }
    }
}

/// What a line far away is like. Everything that arrives here takes `delay`
/// and up to `jitter` longer, and of `lost` (0 to 1) nothing is heard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BadLine {
    pub delay: Duration,
    pub jitter: Duration,
    pub lost: f32,
}

/// The systems that hear from others, in `Input`, and those that tell them,
/// in `AfterTick`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MultiplayerSystems;

impl Plugin for MultiplayerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .init_resource::<Kinds>()
            .init_resource::<Outbox>()
            .init_resource::<NetworkIds>()
            .init_resource::<Uuids>()
            .init_resource::<Remembered>()
            .init_resource::<players::Templates>()
            .init_resource::<players::Game>()
            .insert_resource(Multiplayer {
                name: "Player".into(),
                settings: self.settings.clone(),
                version: self.version,
                format: self.format.clone(),
                side: Side::Alone,
                players: BTreeMap::new(),
                me: PlayerId::HOST,
                port: None,
                problem: None,
                tick: 0,
                role: Role::Standalone,
                left: LastGame::default(),
                clear: false,
                stale: false,
            })
            .add_message::<PlayerJoined>()
            .add_message::<PlayerLeft>()
            .add_message::<MultiplayerEnded>()
            .add_systems(
                InputSchedule,
                (receive, players::note)
                    .chain()
                    .in_set(MultiplayerSystems)
                    .before(SceneSystems),
            )
            .add_systems(PreTick, before_tick.in_set(MultiplayerSystems))
            .add_systems(TickEnd, players::note.after(SceneSystems))
            .add_systems(
                AfterTick,
                after_tick.in_set(MultiplayerSystems).before(OriginSystems),
            )
            .add_systems(Shutdown, |mut m: ResMut<Multiplayer>| m.leave());
        #[cfg(feature = "multiplayer-tools")]
        tools::add(app);
    }
}

/// Someone joined, and has loaded the game (a message, at the host).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct PlayerJoined {
    pub player: PlayerId,
    /// What they call themselves: anyone can use any name.
    pub name: String,
    /// Where they play from, which nobody can choose.
    pub address: AnyAddr,
}

/// Someone is gone (a message, at the host).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct PlayerLeft {
    pub player: PlayerId,
    pub name: String,
    pub address: AnyAddr,
    pub why: String,
}

/// The game we joined is over, or we could not join (a message). What was
/// there stays as it is, to be looked at: close the scene and go back to the
/// menu. A game without [`Scenes`](crate::scenes::Scenes) calls
/// [`Multiplayer::clear_last_game`].
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct MultiplayerEnded {
    pub why: String,
}

/// A run condition: whether the rules of the game are decided here. Always
/// for one who plays alone and for a host, never for who joined.
pub fn decides(role: Option<Res<Role>>) -> bool {
    role.is_none_or(|r| r.is_server())
}

enum Side {
    Alone,
    Host(Box<Host>),
    Joined(Box<Joined>),
}

/// The game with others (a resource): host it, join it, leave it.
#[derive(Resource)]
pub struct Multiplayer {
    /// What others see us as. Set it before joining.
    pub name: String,
    pub settings: MultiplayerSettings,
    version: u16,
    format: Arc<dyn wire::NetFormat>,
    side: Side,
    players: BTreeMap<PlayerId, String>,
    me: PlayerId,
    port: Option<u16>,
    problem: Option<String>,
    tick: u32,
    /// What the app's role is to be.
    role: Role,
    /// What is still here of games that we joined before.
    left: LastGame,
    /// It is to go.
    clear: bool,
    /// What waits to be sent was meant for a game that is over.
    stale: bool,
}

/// What hosts put here, in games that are over.
#[derive(Default)]
struct LastGame(Vec<(NetworkId, Entity)>);

impl LastGame {
    /// Takes it away, but for what the game made its own.
    fn clear(&mut self, world: &mut World) {
        for (id, entity) in self.0.drain(..) {
            if world.get::<NetworkId>(entity) == Some(&id) {
                world.despawn(entity);
            }
        }
    }
}

impl Multiplayer {
    /// Lets others join the game that is played here, over the network. 0
    /// is any free port; [`address`](Self::address) tells which.
    pub fn host_on_port(&mut self, port: u16) -> Result<(), String> {
        let line = UdpTransport::bind(("0.0.0.0", port));
        let line = line.map_err(|e| format!("port {port}: {e}"))?;
        let port = line.local_addr().map_err(|e| e.to_string())?.port();
        let line = self.on_line(line);
        self.host_on(line);
        self.port = Some(port);
        Ok(())
    }

    /// [`host_on_port`](Self::host_on_port) over something else than UDP,
    /// also a connection that the game has already: a
    /// [`Transport`](quasar_net::Transport) of its own that
    /// [`is_reliable`](quasar_net::Transport::is_reliable).
    pub fn host_on(&mut self, line: AnyTransport) {
        self.leave();
        self.problem = None;
        let host = Host::new(line, self.config(), self.format.clone());
        self.side = Side::Host(Box::new(host));
        self.players = BTreeMap::from([(PlayerId::HOST, self.name.clone())]);
        self.role = Role::Listen;
    }

    /// Nobody plays at this computer, it only runs the game for the others.
    /// Call it after hosting.
    pub fn without_me(&mut self) {
        if let Side::Host(host) = &mut self.side {
            // The host's own place is free.
            host.set_most_guests(self.settings.most);
            self.players.remove(&PlayerId::HOST);
            self.role = Role::Server;
        }
    }

    /// Joins the game at an address such as `192.168.1.5:7777`. It takes a
    /// while: [`is_joining`](Self::is_joining).
    pub fn join(&mut self, address: &str) -> Result<(), String> {
        self.try_to_join(address)
            .inspect_err(|e| self.problem = Some(e.clone()))
    }

    fn try_to_join(&mut self, address: &str) -> Result<(), String> {
        let wrong = |e: std::io::Error| format!("{address}: {e}");
        let found = address.to_socket_addrs().map_err(wrong)?;
        let to = best_of(found).ok_or(format!("{address}: nobody is there"))?;
        let any: SocketAddr = if to.is_ipv4() {
            ([0, 0, 0, 0], 0).into()
        } else {
            ([0u16; 8], 0).into()
        };
        let line = UdpTransport::bind(any).map_err(wrong)?;
        let line = self.on_line(line);
        self.join_on(line, to.into());
        Ok(())
    }

    /// [`join`](Self::join) over something else than UDP.
    pub fn join_on(&mut self, line: AnyTransport, host: AnyAddr) {
        self.leave();
        self.problem = None;
        let joined = Joined::new(line, host, &self.name, self.config(), self.format.clone());
        self.side = Side::Joined(Box::new(joined));
        self.role = Role::Client;
    }

    fn on_line(&self, line: UdpTransport) -> AnyTransport {
        match self.settings.bad_line {
            Some(bad) => AnyTransport::new(Delayed::new(line, bad.delay, bad.jitter, bad.lost)),
            None => AnyTransport::new(line),
        }
    }

    fn config(&self) -> EndpointConfig {
        EndpointConfig {
            protocol: 0x5153_0000 ^ (wire::VERSION << 20) ^ u32::from(self.version),
            timeout_ms: 10_000,
            keepalive_ms: 100,
            max_connections: self.settings.most.saturating_sub(1),
            ..EndpointConfig::default()
        }
    }

    /// Ends playing together: a host sends everyone home and plays on, who
    /// joined is out. What the host had put here stays until the game closes
    /// its scene, calls [`clear_last_game`](Self::clear_last_game), or is let
    /// into another one.
    pub fn leave(&mut self) {
        self.stale |= !self.is_alone();
        match std::mem::replace(&mut self.side, Side::Alone) {
            Side::Alone => {}
            Side::Host(mut host) => host.close(),
            Side::Joined(mut joined) => {
                joined.close();
                self.left.0.extend(joined.take_entities());
            }
        }
        self.players.clear();
        self.me = PlayerId::HOST;
        self.port = None;
        self.role = Role::Standalone;
    }

    /// Takes away every entity that is still here from games we joined and
    /// that are over, our own player in them too, before the next tick. Call
    /// it on the way back to the menu, or before hosting.
    ///
    /// Everything else stays: entities the game made itself, and shared
    /// resources. To keep something of the host's, take off its
    /// [`NetworkId`] and [`Replica`]. Joining another game does this by
    /// itself as soon as its host lets us in.
    pub fn clear_last_game(&mut self) {
        self.clear = true;
    }

    /// Whether nobody else can play.
    pub fn is_alone(&self) -> bool {
        matches!(self.side, Side::Alone)
    }

    pub fn is_host(&self) -> bool {
        matches!(self.side, Side::Host(_))
    }

    /// Whether this is a game that someone else hosts, also while it loads.
    pub fn is_joined(&self) -> bool {
        matches!(self.side, Side::Joined(_))
    }

    /// Whether we are on our way into a game. A `LoadingState` waits for it.
    pub fn is_joining(&self) -> bool {
        matches!(&self.side, Side::Joined(j) if !j.is_there())
    }

    /// Why the last game ended or could not be joined, if it did.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Who plays at this computer.
    pub fn me(&self) -> PlayerId {
        self.me
    }

    /// Everyone who plays, with their names. Empty for who plays alone.
    pub fn players(&self) -> &BTreeMap<PlayerId, String> {
        &self.players
    }

    /// At the host: where a player plays from.
    pub fn address_of(&self, player: PlayerId) -> Option<AnyAddr> {
        match &self.side {
            Side::Host(host) => host.address_of(player),
            _ => None,
        }
    }

    /// At the host: who plays from an address, also while they still load
    /// the game. A game whose own connection ended can
    /// [`kick`](Self::kick) them at once.
    pub fn player_at(&self, address: AnyAddr) -> Option<PlayerId> {
        match &self.side {
            Side::Host(host) => host.player_at(address),
            _ => None,
        }
    }

    /// The port that a host listens on.
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// Where others in the same network can join a host.
    pub fn address(&self) -> Option<SocketAddr> {
        // Which of our addresses leads out. Nothing is sent.
        let find = || {
            let probe = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
            probe.connect(("192.0.2.1", 9)).ok()?;
            Some(probe.local_addr().ok()?.ip())
        };
        let port = self.port?;
        let ip = find().unwrap_or(std::net::Ipv4Addr::LOCALHOST.into());
        Some(SocketAddr::new(ip, port))
    }

    /// How long a word takes to a player and back, as a host, or to the
    /// host.
    pub fn delay(&self, player: PlayerId) -> Option<Duration> {
        let ms = match &self.side {
            Side::Alone => return None,
            Side::Host(host) => host.stats(player)?.rtt_ms,
            Side::Joined(joined) => joined.stats()?.rtt_ms,
        };
        Some(Duration::from_secs_f64(ms / 1000.0))
    }

    /// The number of the tick that runs, or ran last.
    pub fn tick(&self) -> u32 {
        self.tick
    }

    /// At the host: which of its [`tick`](Self::tick)s `player` saw when
    /// giving the input that is used now. Others are always seen a little in
    /// the past, so a shot that hit on the player's screen hits where the
    /// target was then. Keep that in a [`HitboxHistory`]:
    ///
    /// ```
    /// use quasar_components::GlobalTransform;
    /// use quasar_ecs::prelude::*;
    /// use quasar_math::Vec3;
    /// use quasar_replicate::{Hitbox, HitboxHistory};
    /// use quasar_systems::multiplayer::{Multiplayer, Owner};
    ///
    /// #[derive(Component)]
    /// struct Shoots { towards: Vec3 }
    /// #[derive(Resource)]
    /// struct Boxes(HitboxHistory<Entity>);
    ///
    /// fn shoot(
    ///     mut boxes: ResMut<Boxes>,
    ///     multiplayer: Res<Multiplayer>,
    ///     players: Query<(Entity, &Owner, &GlobalTransform, Option<&Shoots>)>,
    /// ) {
    ///     for (me, owner, at, shoots) in &players {
    ///         let Some(shoots) = shoots else { continue };
    ///         let (from, seen) = (at.translation(), multiplayer.seen_by(owner.0));
    ///         if let Some(hit) = boxes.0.raycast(seen, from, shoots.towards, 100.0, Some(me)) {
    ///             println!("{me} hit {}", hit.key);
    ///         }
    ///     }
    ///     let all = players.iter().map(|(entity, _, at, _)| {
    ///         Hitbox::centered(entity, at.translation(), Vec3::new(0.4, 0.9, 0.4))
    ///     });
    ///     boxes.0.record(multiplayer.tick(), all.collect());
    /// }
    /// ```
    ///
    /// For the host's own player, and for who plays alone, it is now.
    ///
    /// [`HitboxHistory`]: quasar_replicate::HitboxHistory
    pub fn seen_by(&self, player: PlayerId) -> f64 {
        let seen = match &self.side {
            Side::Host(host) => host.seen_by(player),
            _ => None,
        };
        seen.unwrap_or(self.tick.into())
    }

    /// Bytes a second that were sent and received lately, to and from
    /// everyone.
    pub fn traffic(&self) -> (u64, u64) {
        let all: Vec<_> = match &self.side {
            Side::Alone => Vec::new(),
            Side::Host(host) => host.all_stats().collect(),
            Side::Joined(joined) => joined.stats().into_iter().collect(),
        };
        let sum = |of: fn(&quasar_replicate::LinkStats) -> u64| all.iter().map(of).sum();
        (sum(|s| s.send_rate), sum(|s| s.receive_rate))
    }

    /// Sends someone away.
    pub fn kick(&mut self, player: PlayerId) {
        if let Side::Host(host) = &mut self.side {
            host.kick(player);
        }
    }
}

/// The address of a name to call. [`Multiplayer::host_on_port`] listens on
/// IPv4 only, but `localhost` and others often have an IPv6 address first.
fn best_of(found: impl Iterator<Item = SocketAddr>) -> Option<SocketAddr> {
    found.min_by_key(|a| !a.is_ipv4())
}

/// `Input`: hears from the others.
fn receive(world: &mut World) {
    let now = world.resource::<FrameTime>().elapsed.as_millis() as u64;
    let ended = world.resource_scope(|world, mut m: Mut<Multiplayer>| {
        let m = &mut *m;
        if *world.resource::<Role>() != m.role && m.role_is_ours(*world.resource::<Role>()) {
            world.insert_resource(m.role);
        }
        if std::mem::take(&mut m.stale) {
            world.resource_mut::<Outbox>().0.clear();
        }
        if std::mem::take(&mut m.clear) {
            m.left.clear(world);
        }
        match &mut m.side {
            Side::Alone => {
                world.resource_mut::<Outbox>().0.clear();
                None
            }
            Side::Host(host) => {
                host.receive(world, now, &mut m.players);
                None
            }
            Side::Joined(joined) => joined
                .receive(world, now, &mut m.players, &mut m.me, &mut m.left)
                .err()
                .inspect(|why| {
                    m.leave();
                    m.problem = Some(why.clone());
                    world.insert_resource(Role::Standalone);
                }),
        }
    });
    if let Some(why) = ended {
        world.write_message(MultiplayerEnded { why });
    }
}

impl Multiplayer {
    /// A game that has a role of its own keeps it while it plays alone.
    fn role_is_ours(&self, now: Role) -> bool {
        self.role != Role::Standalone || now == Role::Listen || now == Role::Client
    }
}

/// `PreTick`: what the others do, and where they are.
fn before_tick(world: &mut World) {
    world.resource_scope(|world, mut m: Mut<Multiplayer>| {
        let m = &mut *m;
        m.tick = m.tick.wrapping_add(1);
        match &mut m.side {
            Side::Alone => {}
            Side::Host(host) => host.steer(world, m.tick),
            Side::Joined(joined) => joined.follow(world),
        }
    });
}

/// `AfterTick`: tells the others.
fn after_tick(world: &mut World) {
    let now = world.resource::<FrameTime>().elapsed.as_millis() as u64;
    world.resource_scope(|world, mut m: Mut<Multiplayer>| {
        let m = &mut *m;
        match &mut m.side {
            Side::Alone => {}
            Side::Host(host) => host.tell(world, now, &m.settings),
            Side::Joined(joined) => joined.tell(world, now),
        }
    });
}

// ── What a game adds ───────────────────────────────────────────────────

type Handler = fn(&mut World, PlayerId, &[u8]);

struct InputKind {
    id: ComponentId,
    read: fn(&World, Entity) -> Option<Vec<u8>>,
    write: fn(&mut World, Entity, &[u8]) -> bool,
    /// Nothing is pressed any more.
    rest: fn(&mut World, Entity),
}

/// What the game sends besides components (a resource).
#[derive(Resource, Default)]
struct Kinds {
    inputs: Vec<InputKind>,
    requests: BTreeMap<String, Handler>,
    notices: BTreeMap<String, Handler>,
    /// By name.
    resources: Vec<String>,
}

/// What waits to be sent: a request, or a notice and for whom.
#[derive(Resource, Default)]
struct Outbox(Vec<Sent>);

struct Sent {
    name: String,
    what: Vec<u8>,
    to: Option<PlayerId>,
}

fn level_of(world: &World, entity: Entity) -> InLevel {
    world.get::<InLevel>(entity).copied().unwrap_or_default()
}

fn name_of<T>() -> String {
    short_name(std::any::type_name::<T>())
}

/// What a game shares besides its entities. All of it works the same for
/// one who plays alone.
pub trait MultiplayerAppExt {
    /// `I` is what a player wants to do in a tick, on the entity they steer.
    /// The game fills it on every computer for [`Mine`]; the host gets it
    /// for each tick, once, and in order. It comes from another computer, so
    /// a number in it may be NaN. All of a player's input for a tick has to
    /// fit in [`wire::PACKET`] bytes. It is registered too, so that a scene
    /// can give it to its player.
    fn add_player_input<I>(&mut self) -> &mut Self
    where
        I: Component<Mutability = Mutable> + Default + Serialize + DeserializeOwned;

    /// `T` is something players ask the host for with [`Ask`].
    fn add_request<T>(&mut self) -> &mut Self
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static;

    /// `T` is a message that the host sends with [`Tell`].
    fn add_notice<T>(&mut self) -> &mut Self
    where
        T: Message + Serialize + DeserializeOwned;

    /// Everyone has the host's resource `R`: the weather, the score.
    fn share_resource<R>(&mut self) -> &mut Self
    where
        R: Resource<Mutability = Mutable> + Serialize + DeserializeOwned;
}

impl MultiplayerAppExt for App {
    fn add_player_input<I>(&mut self) -> &mut Self
    where
        I: Component<Mutability = Mutable> + Default + Serialize + DeserializeOwned,
    {
        let mut types = self.world_mut().get_resource_or_init::<TypeRegistry>();
        if types.iter().all(|r| r.type_id() != TypeId::of::<I>()) {
            types.register_component::<I>().with_default::<I>();
        }
        let id = self.world_mut().register_component::<I>();
        let mut kinds = self.world_mut().get_resource_or_init::<Kinds>();
        if kinds.inputs.iter().all(|k| k.id != id) {
            kinds.inputs.push(InputKind {
                id,
                read: |world, entity| postcard::to_allocvec(world.get::<I>(entity)?).ok(),
                write: |world, entity, bytes| {
                    let Ok(input) = postcard::from_bytes::<I>(bytes) else {
                        return false;
                    };
                    world.entity_mut(entity).insert(input);
                    true
                },
                rest: |world, entity| {
                    if let Some(mut input) = world.get_mut::<I>(entity) {
                        *input = I::default();
                    }
                },
            });
        }
        self
    }

    fn add_request<T>(&mut self) -> &mut Self
    where
        T: Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        self.add_message::<Asked<T>>().init_resource::<Outbox>();
        let mut kinds = self.world_mut().get_resource_or_init::<Kinds>();
        kinds.requests.insert(name_of::<T>(), |world, by, bytes| {
            if let Ok(what) = postcard::from_bytes::<T>(bytes) {
                world.write_message(Asked { by, what });
            }
        });
        self
    }

    fn add_notice<T>(&mut self) -> &mut Self
    where
        T: Message + Serialize + DeserializeOwned,
    {
        self.add_message::<T>().init_resource::<Outbox>();
        let mut kinds = self.world_mut().get_resource_or_init::<Kinds>();
        kinds.notices.insert(name_of::<T>(), |world, _, bytes| {
            if let Ok(what) = postcard::from_bytes::<T>(bytes) {
                world.write_message(what);
            }
        });
        self
    }

    fn share_resource<R>(&mut self) -> &mut Self
    where
        R: Resource<Mutability = Mutable> + Serialize + DeserializeOwned,
    {
        let mut types = self.world_mut().get_resource_or_init::<TypeRegistry>();
        types.register_resource::<R>();
        let mut kinds = self.world_mut().get_resource_or_init::<Kinds>();
        let name = name_of::<R>();
        if !kinds.resources.contains(&name) {
            kinds.resources.push(name);
        }
        self
    }
}

/// A player asked for something (a message, where the game is decided). See
/// [`Ask`].
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct Asked<T: Send + Sync + 'static> {
    pub by: PlayerId,
    pub what: T,
}

/// Asks the host for something, and gets there for sure: open that door,
/// buy this, say something. The host reads it as an [`Asked`] message.
///
/// ```
/// use quasar_systems::multiplayer::{Ask, Asked, decides};
/// use quasar_ecs::prelude::*;
/// use serde::{Deserialize, Serialize};
/// #[derive(Serialize, Deserialize)]
/// struct Say { text: String }
///
/// fn chat(mut ask: Ask<Say>) {
///     ask.send(Say { text: "hello".into() });
/// }
/// // With `run_if(decides)`.
/// fn hear(mut asked: MessageReader<Asked<Say>>) {
///     for Asked { by, what } in asked.read() {
///         println!("{by:?}: {}", what.text);
///     }
/// }
/// # let _ = (chat, hear);
/// ```
#[derive(SystemParam)]
pub struct Ask<'w, 's, T: Serialize + Send + Sync + 'static> {
    outbox: ResMut<'w, Outbox>,
    here: MessageWriter<'w, Asked<T>>,
    role: Option<Res<'w, Role>>,
    marker: PhantomData<&'s ()>,
}

impl<T: Serialize + Send + Sync + 'static> Ask<'_, '_, T> {
    pub fn send(&mut self, what: T) {
        if self.role.as_ref().is_none_or(|r| r.is_server()) {
            self.here.write(Asked {
                by: PlayerId::HOST,
                what,
            });
        } else if let Ok(bytes) = postcard::to_allocvec(&what) {
            self.outbox.0.push(Sent {
                name: name_of::<T>(),
                what: bytes,
                to: None,
            });
        }
    }
}

/// Tells players something, and gets there for sure: the round is over,
/// play this sound. They read it as a message of type `T`, and so does the
/// host.
///
/// Things that are, and don't just happen, are better components of a
/// [`Shared`] entity: who joins later gets those too.
#[derive(SystemParam)]
pub struct Tell<'w, 's, T: Message + Serialize> {
    outbox: ResMut<'w, Outbox>,
    here: MessageWriter<'w, T>,
    role: Option<Res<'w, Role>>,
    marker: PhantomData<&'s ()>,
}

impl<T: Message + Serialize> Tell<'_, '_, T> {
    /// Everyone, the host too.
    pub fn everyone(&mut self, what: T) {
        self.put(&what, None);
        self.here.write(what);
    }

    /// Only one.
    pub fn player(&mut self, player: PlayerId, what: T) {
        if player == PlayerId::HOST {
            self.here.write(what);
        } else {
            self.put(&what, Some(player));
        }
    }

    fn put(&mut self, what: &T, to: Option<PlayerId>) {
        let alone = |r: &Res<Role>| matches!(**r, Role::Standalone | Role::Client);
        if self.role.as_ref().is_none_or(alone) {
            return;
        }
        if let Ok(bytes) = postcard::to_allocvec(what) {
            self.outbox.0.push(Sent {
                name: name_of::<T>(),
                what: bytes,
                to,
            });
        }
    }
}

#[cfg(feature = "multiplayer-tools")]
mod tools {
    use super::*;
    use quasar_tools::{ConsoleExt, RemoteExt};
    use serde_json::json;

    /// The console command `multiplayer` and the remote query of that name.
    pub fn add(app: &mut App) {
        let help = "multiplayer [host [<port>] | join <address> | leave | kick <number>]: play with others, or show who does";
        app.add_console_command("multiplayer", help, move |world, args| {
            let mut multiplayer = world.resource_mut::<Multiplayer>();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let number = |text: &str| text.parse::<u32>().map_err(|e| format!("{text}: {e}"));
            match args[..] {
                [] => {}
                ["host"] => multiplayer.host_on_port(0)?,
                ["host", port] => {
                    let port = port.parse().map_err(|e| format!("{port}: {e}"))?;
                    multiplayer.host_on_port(port)?;
                }
                ["join", address] => multiplayer.join(address)?,
                ["leave"] => multiplayer.leave(),
                ["kick", player] => multiplayer.kick(PlayerId(number(player)?)),
                _ => return Err(format!("usage: {help}")),
            }
            Ok(multiplayer.describe())
        })
        .add_remote_query("multiplayer", |world, _| {
            let m = world.resource::<Multiplayer>();
            let players: Vec<_> = m
                .players
                .iter()
                .map(|(player, name)| {
                    let delay = m.delay(*player).map(|d| d.as_millis() as u64);
                    json!({"player": player, "name": name, "delay_ms": delay})
                })
                .collect();
            let (sent, received) = m.traffic();
            Ok(json!({
                "host": m.is_host(),
                "joined": m.is_joined(),
                "joining": m.is_joining(),
                "me": m.me,
                "address": m.address().map(|a| a.to_string()),
                "players": players,
                "sent_per_second": sent,
                "received_per_second": received,
                "problem": m.problem,
            }))
        });
    }

    impl Multiplayer {
        fn describe(&self) -> String {
            let what = match self.address() {
                Some(address) => format!("others join at {address}"),
                None if self.is_host() => "others can join".into(),
                None if self.is_joining() => "joining".into(),
                None if self.is_joined() => "joined".into(),
                None => "nobody else can play".into(),
            };
            let players = self
                .players
                .iter()
                .map(|(p, name)| format!("\n{} {name}", p.0));
            what + &players.collect::<String>()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_called_where_hosts_listen() {
        let all = |texts: &[&str]| {
            let all: Vec<SocketAddr> = texts.iter().map(|t| t.parse().unwrap()).collect();
            best_of(all.into_iter()).map(|a| a.to_string())
        };
        let found = all(&["[::1]:7", "127.0.0.1:7", "127.0.0.2:7"]);
        assert_eq!(found.as_deref(), Some("127.0.0.1:7"));
        assert_eq!(all(&["[::1]:7"]).as_deref(), Some("[::1]:7"));
        assert_eq!(all(&[]), None);
    }
}
