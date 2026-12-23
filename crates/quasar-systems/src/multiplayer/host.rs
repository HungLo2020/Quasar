//! The side that runs the game.
use super::follow::to_place;
use super::ground::{self, Grounds, ToldGround};
use super::wire::{
    self, FromHost, FromPlayer, Input, Moved, MovedFrom, Moves, NetFormat, Place, Thing,
};
use super::{Kinds, MultiplayerSettings, Outbox, PlayerJoined, PlayerLeft, level_of, players};
use crate::saves::record::{self, Above, Record};
use crate::scenes::{Opened, Scenes};
use quasar_components::level::{level_name, places};
use quasar_components::multiplayer::{EachPlayer, Owner, PlayerId, Shared};
use quasar_components::physics::CharacterState;
use quasar_components::{
    GlobalTransform, InLevel, Level, Motion, Origins, Resting, Sitting, Transform,
};
use quasar_core::{FxHashMap, FxHashSet};
use quasar_ecs::archetype::ArchetypeId;
use quasar_ecs::change_detection::Tick;
use quasar_ecs::component::ComponentId;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::DVec3;
use quasar_net::{AnyAddr, AnyTransport};
use quasar_reflect::{TypeRegistry, reflect_get, reflect_resource};
use quasar_replicate::{
    Channel, ConnectionId, EndpointConfig, Event, InputLine, Known, LinkStats, Look, Server,
};
use quasar_runtime::Clock;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Components that never travel: they are the host's business, or every
/// computer works them out for itself.
const AT_HOME: [&str; 9] = [
    "Agent",
    "Force",
    "Keep",
    "NetworkId",
    "OnlyIn",
    "Persistent",
    "SceneId",
    "Shared",
    "Velocity",
];
/// Where something is travels on its own.
const PLACES: [&str; 2] = ["Transform", "WorldPosition"];

/// So many unconfirmed pieces may be on their way to a player before new
/// things wait.
const CROWDED: usize = 200;
/// Without news for so many ticks, a player lets go of everything.
const PATIENCE: u32 = 15;

/// Components with their names.
type Parts = Arc<[(ComponentId, Arc<str>)]>;

pub(super) struct Host {
    format: Arc<dyn NetFormat>,
    server: Server<AnyTransport>,
    peers: BTreeMap<ConnectionId, Peer>,
    next_player: u32,
    /// Someone came or left since everyone was told who plays.
    new_names: bool,
    /// Goes up when other scenes open: what players know is over then.
    round: u32,
    open: Vec<Opened>,
    tick: u32,
    last_run: Tick,
    /// What is shared. Its trees are looked for again when `shape` says so.
    roots: Vec<Root>,
    shape: Option<Shape>,
    things: FxHashMap<Entity, Said>,
    trees: FxHashMap<NetworkId, Vec<NetworkId>>,
    /// The components to share of each archetype.
    parts: FxHashMap<ArchetypeId, Parts>,
    /// How many types there were when `parts` was made.
    types: usize,
    resources: FxHashMap<String, String>,
    grounds: Grounds,
}

struct Peer {
    player: PlayerId,
    address: AnyAddr,
    name: String,
    /// It has the scenes of this round open.
    ready: bool,
    /// It plays: it was ready once.
    is_in: bool,
    /// It was told all shared resources.
    has_resources: bool,
    /// It was told everything there is.
    complete: bool,
    /// The [`Shared`] entities it has.
    known: Known<NetworkId>,
    /// The blocks and tiles it has.
    ground: FxHashMap<NetworkId, ToldGround>,
    line: InputLine<Input>,
}

/// What was last said about an entity.
struct Said {
    archetype: ArchetypeId,
    /// By name: the hash of its value.
    said: FxHashMap<Arc<str>, u64>,
    moved: u32,
    jumps: u8,
    on: Option<Entity>,
    /// The same as players know it, for what is on its own.
    above: Option<Above>,
}

/// A [`Shared`] entity that is on its own.
pub(super) struct Root {
    entity: Entity,
    pub id: NetworkId,
    shared: Shared,
    level: InLevel,
    /// The level that stands for its place.
    on: InLevel,
    place: DVec3,
    owner: Option<PlayerId>,
    /// With everything below it.
    pub all: Vec<(Entity, NetworkId)>,
    /// It hangs on something that players don't know: they have it on its
    /// own.
    loose: bool,
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Whether the place of an entity is one in its level, and not below
/// something that moves.
pub(super) fn is_in_the_open(world: &World, entity: Entity) -> bool {
    world.get::<ChildOf>(entity).is_none_or(|p| {
        let parent = world.entity(p.parent());
        parent.contains::<Level>() || !parent.contains::<Transform>()
    })
}

impl Host {
    pub fn new(line: AnyTransport, config: EndpointConfig, format: Arc<dyn NetFormat>) -> Self {
        Self {
            format,
            server: Server::new(line, config),
            peers: BTreeMap::new(),
            next_player: PlayerId::HOST.0 + 1,
            new_names: false,
            round: 0,
            open: Vec::new(),
            tick: 0,
            last_run: Tick::new(0),
            roots: Vec::new(),
            shape: None,
            things: FxHashMap::default(),
            trees: FxHashMap::default(),
            parts: FxHashMap::default(),
            types: 0,
            resources: FxHashMap::default(),
            grounds: Grounds::default(),
        }
    }

    /// So many can join.
    pub fn set_most_guests(&mut self, most: usize) {
        self.server.set_max_connections(most);
    }

    pub fn close(&mut self) {
        for conn in self.server.connections() {
            self.server.disconnect(conn, "the host left");
        }
    }

    fn peer(&self, player: PlayerId) -> Option<ConnectionId> {
        let mut peers = self.peers.iter();
        peers.find(|(_, p)| p.player == player).map(|(c, _)| *c)
    }

    pub fn address_of(&self, player: PlayerId) -> Option<AnyAddr> {
        Some(self.peers[&self.peer(player)?].address)
    }

    pub fn player_at(&self, address: AnyAddr) -> Option<PlayerId> {
        let mut peers = self.peers.values();
        peers.find(|p| p.address == address).map(|p| p.player)
    }

    pub fn stats(&self, player: PlayerId) -> Option<LinkStats> {
        self.server.stats(self.peer(player)?)
    }

    pub fn seen_by(&self, player: PlayerId) -> Option<f64> {
        Some(self.peers[&self.peer(player)?].line.seen())
    }

    pub fn all_stats(&self) -> impl Iterator<Item = LinkStats> + '_ {
        self.peers.keys().filter_map(|c| self.server.stats(*c))
    }

    pub fn kick(&mut self, player: PlayerId) {
        if let Some(conn) = self.peer(player) {
            self.server.disconnect(conn, "sent away");
        }
    }

    fn say(&mut self, to: ConnectionId, message: &FromHost) {
        let bytes = wire::packet(wire::SAID, &self.format.write_from_host(message));
        self.server.send(to, Channel::Reliable, &bytes);
    }

    // ── Hearing ────────────────────────────────────────────────────────

    pub fn receive(&mut self, world: &mut World, now: u64, names: &mut BTreeMap<PlayerId, String>) {
        if let Err(e) = self.server.update(now) {
            eprintln!("multiplayer: {e}");
        }
        for event in self.server.take_events() {
            match event {
                Event::Connected(conn) => self.welcome(conn, names),
                Event::Disconnected(conn, why) => {
                    let Some(peer) = self.peers.remove(&conn) else {
                        continue;
                    };
                    players::take(world, peer.player, &peer.name);
                    if names.remove(&peer.player).is_some() {
                        self.new_names = true;
                        world.write_message(PlayerLeft {
                            player: peer.player,
                            name: peer.name,
                            address: peer.address,
                            why,
                        });
                    }
                }
                Event::Message {
                    connection,
                    payload,
                    ..
                } => self.hear(world, connection, &payload, names),
                Event::StageChanged(..) => {}
            }
        }
        // Once, however many came and left.
        if std::mem::take(&mut self.new_names) {
            self.say_names(names);
        }
    }

    fn welcome(&mut self, conn: ConnectionId, names: &BTreeMap<PlayerId, String>) {
        // Gone again already.
        let Some(address) = self.server.address(conn).copied() else {
            return;
        };
        let player = PlayerId(self.next_player);
        self.next_player += 1;
        let name = self.server.name(conn).unwrap_or_default();
        // As others see it on their screens.
        let name: String = name.chars().filter(|c| !c.is_control()).take(32).collect();
        // What players had is kept by name, so no two who play have the same.
        let is_taken = |name: &String| {
            names.values().any(|n| n == name) || self.peers.values().any(|p| p.name == *name)
        };
        let others = (2..).map(|number| format!("{name} {number}"));
        let mut names = std::iter::once(name.clone()).chain(others);
        let name = names.find(|name| !is_taken(name)).expect("one is free");
        let peer = Peer {
            player,
            address,
            name,
            ready: false,
            is_in: false,
            has_resources: false,
            complete: false,
            known: Known::default(),
            ground: FxHashMap::default(),
            line: InputLine::default(),
        };
        self.peers.insert(conn, peer);
        self.say(conn, &FromHost::Welcome { you: player });
        if self.round > 0 {
            self.say_scenes(conn);
        }
    }

    fn say_scenes(&mut self, to: ConnectionId) {
        let message = FromHost::Scenes {
            round: self.round,
            open: self.open.clone(),
        };
        self.say(to, &message);
    }

    fn say_names(&mut self, names: &BTreeMap<PlayerId, String>) {
        for conn in self.server.connections() {
            self.say(conn, &FromHost::Players(names.clone()));
        }
    }

    fn hear(
        &mut self,
        world: &mut World,
        conn: ConnectionId,
        bytes: &[u8],
        names: &mut BTreeMap<PlayerId, String>,
    ) {
        let Some(peer) = self.peers.get_mut(&conn) else {
            return;
        };
        let player = peer.player;
        match bytes.split_first() {
            Some((&wire::INPUTS, rest)) => {
                let inputs = self.format.read_inputs(rest);
                let inputs = inputs.filter(|i| i.round == self.round && peer.ready);
                if let Some(inputs) = inputs {
                    peer.line.hear(inputs);
                }
            }
            Some((&wire::SAID, rest)) => match self.format.read_from_player(rest) {
                Some(FromPlayer::Ready { round }) if round == self.round && !peer.ready => {
                    peer.ready = true;
                    peer.is_in = true;
                    let (name, address) = (peer.name.clone(), peer.address);
                    players::make(world, player, &name);
                    if names.insert(player, name.clone()).is_none() {
                        self.new_names = true;
                        let joined = PlayerJoined {
                            player,
                            name,
                            address,
                        };
                        world.write_message(joined);
                    }
                }
                Some(FromPlayer::Ask { name, what }) if peer.is_in => {
                    let handler = world.resource::<Kinds>().requests.get(&name).copied();
                    if let Some(handler) = handler {
                        handler(world, player, &what);
                    }
                }
                Some(_) => {}
                None => self.server.disconnect(conn, "misunderstood"),
            },
            _ => {}
        }
    }

    /// Before a tick: everyone's input for it.
    pub fn steer(&mut self, world: &mut World, tick: u32) {
        self.tick = tick;
        for peer in self.peers.values_mut().filter(|p| p.ready) {
            let Some((_, input)) = peer.line.take() else {
                if peer.line.empty() == PATIENCE {
                    players::let_go(world, peer.player);
                }
                continue;
            };
            for (id, kind, bytes) in input {
                let entity = world.resource::<NetworkIds>().get(id);
                let theirs = |e: &Entity| {
                    world
                        .get::<Owner>(*e)
                        .is_some_and(|owner| owner.0 == peer.player)
                };
                let Some(entity) = entity.filter(theirs) else {
                    continue;
                };
                let kinds = world.resource::<Kinds>();
                if let Some(write) = kinds.inputs.get(usize::from(kind)).map(|k| k.write) {
                    write(world, entity, &bytes);
                }
            }
        }
    }

    // ── Telling ────────────────────────────────────────────────────────

    pub fn tell(&mut self, world: &mut World, now: u64, settings: &MultiplayerSettings) {
        self.look_at_scenes(world);
        self.send_outbox(world);
        if self.peers.is_empty() {
            // Whoever comes next is told everything.
            self.roots.clear();
            self.shape = None;
            self.things.clear();
            self.trees.clear();
            self.resources.clear();
            self.grounds.clear();
        } else {
            let this_run = world.increment_change_tick();
            let since = [std::mem::replace(&mut self.last_run, this_run), this_run];
            let mut roots = std::mem::take(&mut self.roots);
            let is_same = match &mut self.shape {
                Some(shape) => shape.is_same(world, since[0]),
                none => {
                    *none = Some(Shape::new(world));
                    false
                }
            };
            if is_same {
                let places = places(world);
                roots.iter_mut().for_each(|r| r.look(world, &places));
            } else {
                roots = find_roots(world);
            }
            let changes = self.find_changes(world, &roots, is_same, since);
            self.grounds.look(world, &roots, self.tick);
            self.send_resources(world, since);
            let conns: Vec<ConnectionId> = self.peers.keys().copied().collect();
            let mut written = FxHashMap::default();
            for conn in conns {
                if self.peers[&conn].ready {
                    self.tell_one(world, conn, &roots, &changes, &mut written, settings);
                }
            }
            self.roots = roots;
        }
        if let Err(e) = self.server.update(now) {
            eprintln!("multiplayer: {e}");
        }
    }

    /// Everyone goes where the host goes.
    fn look_at_scenes(&mut self, world: &World) {
        let Some(scenes) = world.get_resource::<Scenes>() else {
            self.round = self.round.max(1);
            return;
        };
        if scenes.is_loading() {
            return;
        }
        let open = scenes.opened();
        if self.round > 0 && open == self.open {
            return;
        }
        self.open = open;
        self.round += 1;
        let conns: Vec<ConnectionId> = self.peers.keys().copied().collect();
        for conn in conns {
            let peer = self.peers.get_mut(&conn).expect("just listed");
            peer.ready = false;
            peer.complete = false;
            peer.has_resources = false;
            peer.known.clear();
            peer.ground.clear();
            peer.line.clear();
            self.say_scenes(conn);
        }
    }

    fn send_outbox(&mut self, world: &mut World) {
        let sent = std::mem::take(&mut world.resource_mut::<Outbox>().0);
        for sent in sent {
            let message = FromHost::Note {
                name: sent.name,
                what: sent.what,
            };
            let all = self.peers.iter();
            let to = all.filter(|(_, p)| p.is_in && sent.to.is_none_or(|to| to == p.player));
            let to: Vec<ConnectionId> = to.map(|(c, _)| *c).collect();
            for conn in to {
                self.say(conn, &message);
            }
        }
    }

    fn send_resources(&mut self, world: &World, [last_run, this_run]: [Tick; 2]) {
        let types = world.resource::<TypeRegistry>();
        for name in &world.resource::<Kinds>().resources {
            let known = self.resources.get(name);
            let id = types.get(name);
            let id = id.and_then(|t| world.components().get_id(t.type_id()));
            let ticks = id.and_then(|id| world.get_resource_change_ticks_by_id(id));
            let changed = ticks.is_some_and(|t| t.is_changed(last_run, this_run));
            let is_missing = known.is_none();
            let mut is_new = false;
            if changed || is_missing {
                let Ok(value) = reflect_resource(world, name) else {
                    continue;
                };
                let value = value.to_string();
                is_new = known != Some(&value);
                if is_new {
                    self.resources.insert(name.clone(), value);
                }
            }
            let peers = self.peers.iter();
            let to = peers.filter(|(_, p)| p.ready && (is_new || !p.has_resources));
            let to: Vec<ConnectionId> = to.map(|(c, _)| *c).collect();
            if to.is_empty() {
                continue;
            }
            let message = FromHost::Resource {
                name: name.clone(),
                value: self.resources[name].clone(),
            };
            for conn in to {
                self.say(conn, &message);
            }
        }
        for peer in self.peers.values_mut().filter(|p| p.ready) {
            peer.has_resources = true;
        }
    }

    /// The components to share of an archetype, by name.
    fn parts_of(&mut self, world: &World, entity: Entity) -> Parts {
        let there = world.entity(entity);
        let archetype = there.archetype();
        if let Some(parts) = self.parts.get(&archetype.id()) {
            return parts.clone();
        }
        let types = world.resource::<TypeRegistry>();
        let inputs = &world.resource::<Kinds>().inputs;
        let mut parts: Vec<(ComponentId, Arc<str>)> = types
            .iter()
            .filter(|t| !AT_HOME.contains(&t.name()) && !PLACES.contains(&t.name()))
            .filter_map(|t| {
                let id = world.components().get_id(t.type_id())?;
                let mine = archetype.contains(id) && inputs.iter().all(|i| i.id != id);
                mine.then(|| (id, t.name().into()))
            })
            .collect();
        parts.sort_by(|a, b| a.1.cmp(&b.1));
        let parts: Parts = parts.into();
        self.parts.insert(archetype.id(), parts.clone());
        parts
    }

    /// What changed since the last tick, by [`Shared`] entity.
    fn find_changes(
        &mut self,
        world: &World,
        roots: &[Root],
        is_same: bool,
        since: [Tick; 2],
    ) -> FxHashMap<NetworkId, Vec<Thing>> {
        let types = world.resource::<TypeRegistry>().len();
        if types != self.types {
            self.types = types;
            self.parts.clear();
        }
        let mut changes: FxHashMap<NetworkId, Vec<Thing>> = FxHashMap::default();
        if !is_same {
            self.find_growth(world, roots, &mut changes);
        }
        for root in roots {
            let mut news = Vec::new();
            for (entity, id) in &root.all {
                self.look_at(world, root, *entity, *id, since, &mut news);
            }
            if !news.is_empty() {
                changes.entry(root.id).or_default().append(&mut news);
            }
        }
        changes
    }

    /// What came or went below the [`Shared`] entities.
    fn find_growth(
        &mut self,
        world: &World,
        roots: &[Root],
        changes: &mut FxHashMap<NetworkId, Vec<Thing>>,
    ) {
        let mut trees = FxHashMap::with_capacity_and_hasher(roots.len(), Default::default());
        for root in roots {
            let ids: Vec<NetworkId> = root.all.iter().map(|(_, id)| *id).collect();
            if let Some(before) = self.trees.remove(&root.id).filter(|b| *b != ids) {
                let mut news = Vec::new();
                self.regrow(world, root, &before, &ids, &mut news);
                changes.insert(root.id, news);
            }
            trees.insert(root.id, ids);
        }
        self.trees = trees;
        let there: FxHashSet<Entity> = roots.iter().flat_map(|r| &r.all).map(|(e, _)| *e).collect();
        self.things.retain(|e, _| there.contains(e));
    }

    /// Something below a [`Shared`] entity came or went.
    fn regrow(
        &mut self,
        world: &World,
        root: &Root,
        before: &[NetworkId],
        now: &[NetworkId],
        news: &mut Vec<Thing>,
    ) {
        for gone in before.iter().filter(|id| !now.contains(id)) {
            news.push(Thing::Gone(*gone));
        }
        let mut told: FxHashSet<NetworkId> = before.iter().copied().collect();
        for (entity, id) in &root.all {
            if told.contains(id) {
                continue;
            }
            let on = world.get::<ChildOf>(*entity).map(ChildOf::parent);
            let on = on.and_then(|p| world.get::<NetworkId>(p)).copied();
            let (ids, record) = write(world, *entity, &root.shared, true);
            told.extend(&ids);
            news.push(Thing::Here {
                ids,
                record: Box::new(record),
                on,
            });
        }
    }

    fn look_at(
        &mut self,
        world: &World,
        root: &Root,
        entity: Entity,
        id: NetworkId,
        [last_run, this_run]: [Tick; 2],
        news: &mut Vec<Thing>,
    ) {
        let parts = self.parts_of(world, entity);
        let there = world.entity(entity);
        let archetype = there.archetype().id();
        let jumps = there.get::<Motion>().map_or(0, Motion::jumps);
        let on = there.get::<ChildOf>().map(ChildOf::parent);
        let is_new = !self.things.contains_key(&entity);
        let is_root = entity == root.entity;
        let above = || record::above(world, entity).filter(|_| is_root);
        let known = self.things.entry(entity).or_insert_with(|| Said {
            archetype,
            said: FxHashMap::default(),
            moved: self.tick,
            jumps,
            on,
            above: above(),
        });
        let changed = |id: ComponentId| {
            there
                .get_change_ticks_by_id(id)
                .is_some_and(|t| t.is_changed(last_run, this_run))
        };
        if let Some(id) = world.components().component_id::<Transform>()
            && changed(id)
        {
            known.moved = self.tick;
        }
        if known.jumps != jumps {
            known.jumps = jumps;
            known.moved = self.tick;
        }
        if is_new {
            // Its record says it all.
            return;
        }
        if known.archetype != archetype {
            known.archetype = archetype;
            let old = std::mem::take(&mut known.said);
            for (name, value) in old {
                if parts.iter().any(|(_, n)| *n == name) {
                    known.said.insert(name, value);
                } else {
                    news.push(Thing::Without(id, name.to_string()));
                }
            }
        }
        if is_root && known.on != on {
            // Another level of the same place is nothing new to players.
            let above = above();
            if known.above != above {
                news.push(Thing::Hangs(id, above.clone()));
                known.above = above;
            }
            known.moved = self.tick;
        }
        known.on = on;
        for (component, name) in parts.iter() {
            let first = !known.said.contains_key(name);
            if !changed(*component) && !first || root.shared.except.iter().any(|e| **e == **name) {
                continue;
            }
            let Ok(value) = reflect_get(world, entity, name) else {
                continue;
            };
            let value = value.to_string();
            let is = hash(&value);
            let was = known.said.insert(name.clone(), is);
            // The first time, players have it from the record.
            if was != Some(is) && (was.is_some() || changed(*component)) {
                news.push(Thing::Set(id, name.to_string(), value));
            }
        }
    }

    fn tell_one(
        &mut self,
        world: &World,
        conn: ConnectionId,
        roots: &[Root],
        changes: &FxHashMap<NetworkId, Vec<Thing>>,
        written: &mut FxHashMap<NetworkId, Thing>,
        settings: &MultiplayerSettings,
    ) {
        let backlog = self.server.backlog(conn);
        let peer = self.peers.get_mut(&conn).expect("a ready peer");
        let mut things = Vec::new();
        // Where the player is.
        let mine = |r: &&Root| r.owner == Some(peer.player);
        let is_player = |r: &&Root| world.get::<EachPlayer>(r.entity).is_some();
        let own = roots.iter().filter(mine);
        let eyes = own.clone().find(is_player).or(own.clone().next());
        let eyes = eyes.map(|r| (r.on, r.place));
        let away = |r: &Root| match eyes {
            _ if r.owner == Some(peer.player) => -1.0,
            _ if r.shared.everywhere => 0.0,
            Some((level, _)) if level != r.on => f64::INFINITY,
            Some((_, place)) => r.place.distance(place),
            None => 0.0,
        };
        let reach = |r: &Root| match (r.shared.reach > 0.0, settings.reach) {
            (true, _) => f64::from(r.shared.reach),
            (_, Some(reach)) => f64::from(reach),
            _ => f64::MAX,
        };
        let about = |root: &&Root| (root.id, away(root), reach(root));
        let Look { gone, new } = peer.known.look(roots, about);
        things.extend(gone.into_iter().map(Thing::Gone));
        if !changes.is_empty() {
            for root in roots.iter().filter(|r| peer.known.has(&r.id)) {
                things.extend(changes.get(&root.id).into_iter().flatten().cloned());
            }
        }
        let mut left = CROWDED.saturating_sub(backlog) * quasar_replicate::FRAGMENT / 2;
        let mut all = true;
        for root in new {
            if left == 0 {
                all = false;
                break;
            }
            let thing = written.entry(root.id).or_insert_with(|| {
                let (ids, record) = write(world, root.entity, &root.shared, false);
                let on = world.get::<ChildOf>(root.entity).map(ChildOf::parent);
                let on = on.and_then(|p| world.get::<NetworkId>(p));
                Thing::Here {
                    ids,
                    on: on.copied().filter(|_| record.on.is_none()),
                    record: Box::new(record),
                }
            });
            // About what a component takes.
            left = left.saturating_sub(120 * root.all.len() + 200);
            things.push(thing.clone());
            peer.known.add(root.id);
        }
        let eye = eyes.map(|(level, place)| ground::eye(world, level, place));
        let grounds = &self.grounds;
        let news = grounds.tell(world, &mut peer.ground, &peer.known, eye);
        all &= news.is_there;
        let now_complete = all && !peer.complete;
        peer.complete |= all;
        self.server_say_things(conn, things);
        let round = self.round;
        for (id, changes) in news.changes {
            self.say(conn, &FromHost::Ground { round, id, changes });
        }
        if now_complete {
            self.say(conn, &FromHost::AllThere { round });
        }
        self.tell_moves(world, conn, roots, settings);
    }

    fn server_say_things(&mut self, conn: ConnectionId, things: Vec<Thing>) {
        if !things.is_empty() {
            let message = FromHost::Things {
                round: self.round,
                things,
            };
            self.say(conn, &message);
        }
    }

    fn tell_moves(
        &mut self,
        world: &World,
        conn: ConnectionId,
        roots: &[Root],
        settings: &MultiplayerSettings,
    ) {
        let rate = 1.0 / world.resource::<Clock>().tick_interval().as_secs_f64();
        let every = (rate / f64::from(settings.per_second.max(1)))
            .round()
            .max(1.0) as u32;
        if !self.tick.is_multiple_of(every) {
            return;
        }
        let peer = &self.peers[&conn];
        let mut from: BTreeMap<Option<InLevel>, MovedFrom> = BTreeMap::new();
        let origins = world.get_resource::<Origins>();
        for root in roots.iter().filter(|r| peer.known.has(&r.id)) {
            let own = root.owner == Some(peer.player);
            let mut level = None;
            for (i, (entity, id)) in root.all.iter().enumerate() {
                // What is below a player's own things is up to them.
                if own && i > 0 {
                    break;
                }
                let known = &self.things[entity];
                let loose = i == 0 && root.loose;
                let due = loose || Moves::is_due(id.0, known.moved, self.tick, every);
                let Some(at) = world.get::<Transform>(*entity).filter(|_| due || own) else {
                    continue;
                };
                let at = match world.get::<GlobalTransform>(*entity).filter(|_| loose) {
                    Some(global) => {
                        let (scale, rotation, translation) =
                            global.0.to_scale_rotation_translation();
                        Transform {
                            translation,
                            rotation,
                            scale,
                        }
                    }
                    None => *at,
                };
                let open = loose || is_in_the_open(world, *entity);
                let level =
                    *level.get_or_insert_with(|| wire::level_number(level_name(world, root.level)));
                // Below something, places are small numbers.
                let key = open.then_some(root.level);
                let part = from.entry(key).or_insert_with(|| MovedFrom {
                    level,
                    origin: match origins {
                        Some(origins) if open => origins.of(root.level),
                        _ => DVec3::ZERO,
                    },
                    moved: Vec::new(),
                });
                let mut at = to_place(&at);
                let ground = (own && open).then(|| ground_of(world, *entity, &peer.known));
                let ground = ground.flatten();
                if let Some((_, ground)) = &ground {
                    at = ground.inside(&at);
                }
                // A body that blew up is nowhere, so there is nothing to tell.
                if at.is_sound() {
                    part.moved.push(Moved {
                        id: id.0,
                        at,
                        jumps: known.jumps,
                        on: ground.map(|(id, _)| id.0),
                    });
                }
            }
        }
        let moves = Moves {
            round: self.round,
            tick: self.tick,
            used: peer.line.used(),
            from: from.into_values().collect(),
        };
        for packet in self.format.write_moves(&moves) {
            let packet = wire::packet(wire::MOVES, &packet);
            self.server.send(conn, Channel::Unreliable, &packet);
        }
    }
}

/// What a player stands on or sits in, if that can move and they have it too.
fn ground_of(
    world: &World,
    player: Entity,
    known: &Known<NetworkId>,
) -> Option<(NetworkId, Place)> {
    let seat = world.get::<Sitting>(player).map(|s| s.0);
    let on = seat.or_else(|| world.get::<CharacterState>(player)?.on)?;
    let id = *world.get::<NetworkId>(on)?;
    let mut above = Some(on);
    let is_known = std::iter::from_fn(|| {
        let e = above?;
        above = world.get::<ChildOf>(e).map(ChildOf::parent);
        Some(e)
    })
    .any(|e| world.get::<NetworkId>(e).is_some_and(|id| known.has(id)));
    let place = is_known.then(|| super::follow::body(world, on))??;
    Some((id, place))
}

type All<T> = QueryState<(), (With<T>, Allow<Resting>)>;
/// Something is shared, or hangs elsewhere.
type Hung = Or<(
    Changed<Shared>,
    Changed<Children>,
    Changed<ChildOf>,
    Added<Level>,
)>;

/// Tells whether the [`Shared`] entities and what is below them are the same as
/// before.
struct Shape {
    changed: QueryState<(), (Hung, Allow<Resting>)>,
    shared: All<Shared>,
    children: All<Children>,
    child_of: All<ChildOf>,
    level: All<Level>,
    /// How many there were of each. What is gone doesn't change any more, but
    /// there are fewer.
    counts: [usize; 4],
}

impl Shape {
    fn new(world: &mut World) -> Self {
        let mut shape = Self {
            changed: world.query_filtered(),
            shared: world.query_filtered(),
            children: world.query_filtered(),
            child_of: world.query_filtered(),
            level: world.query_filtered(),
            counts: [0; 4],
        };
        shape.counts = shape.count(world);
        shape
    }

    fn count(&mut self, world: &World) -> [usize; 4] {
        [
            self.shared.iter(world).count(),
            self.children.iter(world).count(),
            self.child_of.iter(world).count(),
            self.level.iter(world).count(),
        ]
    }

    fn is_same(&mut self, world: &mut World, last_run: Tick) -> bool {
        let counts = self.count(world);
        let before = std::mem::replace(&mut self.counts, counts);
        let changed = &mut self.changed;
        let changes = |world: &mut World| changed.iter(world).next().is_some();
        before == counts && !world.last_change_tick_scope(last_run, changes)
    }
}

impl Root {
    /// Looks where it is and whose. `places` are those of all levels.
    fn look(&mut self, world: &World, places: &std::collections::HashMap<InLevel, InLevel>) {
        self.level = level_of(world, self.entity);
        self.on = places.get(&self.level).copied().unwrap_or_default();
        let at = world.get::<GlobalTransform>(self.entity);
        let at = at.map_or(quasar_math::Vec3::ZERO, |g| g.translation());
        let origins = world.get_resource::<Origins>();
        self.place = origins.map_or(at.as_dvec3(), |o| o.to_world(self.level, at));
        self.owner = world.get::<Owner>(self.entity).map(|o| o.0);
        self.loose = record::is_loose(world, self.entity);
    }
}

/// The [`Shared`] entities, each with what is below it. All get an ID.
fn find_roots(world: &mut World) -> Vec<Root> {
    let mut all = world.query_filtered::<(Entity, &Shared), Allow<Resting>>();
    let mut shared: Vec<(Entity, Shared)> = all.iter(world).map(|(e, s)| (e, s.clone())).collect();
    shared.sort_by_key(|(e, _)| *e);
    let is_part = |world: &World, entity: Entity| {
        let mut above = world.get::<ChildOf>(entity).map(ChildOf::parent);
        while let Some(parent) = above {
            if world.get::<Level>(parent).is_some() {
                return false;
            }
            if world.get::<Shared>(parent).is_some() {
                return true;
            }
            above = world.get::<ChildOf>(parent).map(ChildOf::parent);
        }
        false
    };
    let places = places(world);
    let mut roots = Vec::with_capacity(shared.len());
    for (entity, shared) in shared {
        if is_part(world, entity) {
            continue;
        }
        let mut tree = Vec::new();
        list(world, entity, &mut tree);
        let ids: Vec<(Entity, NetworkId)> =
            tree.into_iter().map(|e| (e, id_of(world, e))).collect();
        let mut root = Root {
            entity,
            id: ids[0].1,
            shared,
            level: InLevel::default(),
            on: InLevel::default(),
            place: DVec3::ZERO,
            owner: None,
            all: ids,
            loose: false,
        };
        root.look(world, &places);
        roots.push(root);
    }
    roots
}

/// An entity and what is below it, in the order of their records.
fn list(world: &World, entity: Entity, out: &mut Vec<Entity>) {
    out.push(entity);
    for child in world.get::<Children>(entity).into_iter().flatten() {
        if world.get::<Level>(*child).is_none() {
            list(world, *child, out);
        }
    }
}

fn id_of(world: &mut World, entity: Entity) -> NetworkId {
    if let Some(id) = world.get::<NetworkId>(entity) {
        return *id;
    }
    let id = world.get_resource_or_init::<NetworkIds>().allocate();
    world.entity_mut(entity).insert(id);
    id
}

/// The record of a shared entity, and the IDs of what is in it.
fn write(world: &World, entity: Entity, shared: &Shared, part: bool) -> (Vec<NetworkId>, Record) {
    let mut tree = Vec::new();
    list(world, entity, &mut tree);
    let id = |e: &Entity| world.get::<NetworkId>(*e).copied();
    let ids = tree.iter().filter_map(id).collect();
    let mut record = if part {
        record::write_part(world, entity)
    } else {
        record::write(world, entity)
    };
    clean(&mut record, shared);
    (ids, record)
}

/// Takes out what stays at home.
fn clean(record: &mut Record, shared: &Shared) {
    let away = |name: &str| AT_HOME.contains(&name) || shared.except.iter().any(|e| e == name);
    record.components.retain(|name, _| !away(name));
    record.without.retain(|name| !away(name));
    record.children.iter_mut().for_each(|c| clean(c, shared));
}
