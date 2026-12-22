//! The side that runs the game.
use super::ground::{self, Grounds};
use super::wire::{self, FromHost, FromPlayer, Input, Moved, MovedFrom, Moves, NetFormat, Thing};
use super::{Kinds, MultiplayerSettings, Outbox, PlayerJoined, PlayerLeft, players};
use crate::saves::record::{self, Record};
use crate::scenes::{Opened, Scenes};
use quasar_components::multiplayer::{EachPlayer, Owner, PlayerId, Shared};
use quasar_components::{GlobalTransform, InLevel, Level, Motion, Origins, Resting, Transform};
use quasar_core::{FxHashMap, FxHashSet};
use quasar_ecs::archetype::ArchetypeId;
use quasar_ecs::change_detection::Tick;
use quasar_ecs::component::ComponentId;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::DVec3;
use quasar_net::AnyTransport;
use quasar_reflect::{TypeRegistry, reflect_get, reflect_resource};
use quasar_replicate::{Channel, ConnectionId, EndpointConfig, Event, LinkStats, Server};
use quasar_runtime::Clock;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Components that never travel: they are the host's business, or every
/// computer works them out for itself.
const AT_HOME: [&str; 11] = [
    "Agent",
    "Force",
    "Keep",
    "NetworkId",
    "OnlyIn",
    "Persistent",
    "Replicated",
    "SceneId",
    "Shared",
    "SynchedData",
    "Velocity",
];
/// Where something is travels on its own.
const PLACES: [&str; 2] = ["Transform", "WorldPosition"];

/// For how many ticks news of a movement are sent again after it ended, in
/// case they get lost.
const AGAIN: u32 = 30;
/// After how many ticks everything is told again, moved or not.
const ROUND_TRIP: u32 = 256;
/// So many unconfirmed pieces may be on their way to a player before new
/// things wait.
const CROWDED: usize = 200;
/// More inputs than this don't wait in line.
const LONGEST_LINE: usize = 20;
/// Without news for so many ticks, a player lets go of everything.
const PATIENCE: u32 = 15;

/// Components with their names.
type Parts = Arc<[(ComponentId, Arc<str>)]>;

pub(super) struct Host {
    format: Arc<dyn NetFormat>,
    server: Server<AnyTransport>,
    peers: BTreeMap<ConnectionId, Peer>,
    next_player: u32,
    /// Goes up when other scenes open: what players know is over then.
    round: u32,
    open: Vec<Opened>,
    /// Ticks since hosting began.
    tick: u32,
    last_run: Tick,
    things: FxHashMap<Entity, Known>,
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
    name: String,
    /// It has the scenes of this round open.
    ready: bool,
    /// It was told everything there is.
    complete: bool,
    /// The [`Shared`] entities it has.
    known: FxHashSet<NetworkId>,
    /// The blocks and tiles it has.
    ground: FxHashMap<NetworkId, ground::Known>,
    line: VecDeque<(u32, Input)>,
    newest: u32,
    used: u32,
    starving: u32,
}

/// What was last said about an entity.
struct Known {
    archetype: ArchetypeId,
    /// By name: the hash of its value.
    said: FxHashMap<Arc<str>, u64>,
    moved: u32,
    jumps: u8,
    on: Option<Entity>,
}

/// A [`Shared`] entity that is on its own.
pub(super) struct Root {
    entity: Entity,
    pub id: NetworkId,
    shared: Shared,
    level: InLevel,
    place: DVec3,
    owner: Option<PlayerId>,
    /// With everything below it.
    pub all: Vec<(Entity, NetworkId)>,
    /// It hangs on something that players don't know: they have it on its
    /// own.
    loose: bool,
    /// The ships and other things made of blocks among them.
    #[cfg(feature = "voxel")]
    grids: Vec<Entity>,
}

impl Root {
    /// How far a place in its level is from it, or from the hull of a ship.
    fn distance(&self, world: &World, place: DVec3) -> f64 {
        let away = self.place.distance(place);
        #[cfg(feature = "voxel")]
        {
            let eye = ground::eye(world, self.level, place);
            let hulls = self.grids.iter();
            let hulls = hulls.filter_map(|g| crate::voxel::distance_to(world, *g, eye));
            hulls.map(f64::from).fold(away, f64::min)
        }
        #[cfg(not(feature = "voxel"))]
        {
            let _ = world;
            away
        }
    }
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

pub(super) fn level_name(world: &World, level: InLevel) -> &str {
    let level = level.entity().and_then(|l| world.get::<Level>(l));
    level.map_or("", |l| &l.name)
}

impl Host {
    pub fn new(line: AnyTransport, config: EndpointConfig, format: Arc<dyn NetFormat>) -> Self {
        Self {
            format,
            server: Server::new(line, config),
            peers: BTreeMap::new(),
            next_player: PlayerId::HOST.0 + 1,
            round: 0,
            open: Vec::new(),
            tick: 0,
            last_run: Tick::new(0),
            things: FxHashMap::default(),
            trees: FxHashMap::default(),
            parts: FxHashMap::default(),
            types: 0,
            resources: FxHashMap::default(),
            grounds: Grounds::default(),
        }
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

    pub fn stats(&self, player: PlayerId) -> Option<LinkStats> {
        self.server.stats(self.peer(player)?)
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
                Event::Connected(conn) => self.welcome(conn),
                Event::Disconnected(conn, why) => {
                    let Some(peer) = self.peers.remove(&conn) else {
                        continue;
                    };
                    players::take(world, peer.player, &peer.name);
                    if names.remove(&peer.player).is_some() {
                        world.write_message(PlayerLeft {
                            player: peer.player,
                            name: peer.name,
                            why,
                        });
                    }
                    self.say_names(names);
                }
                Event::Message {
                    connection,
                    payload,
                    ..
                } => self.hear(world, connection, &payload, names),
                Event::StageChanged(..) => {}
            }
        }
    }

    fn welcome(&mut self, conn: ConnectionId) {
        let player = PlayerId(self.next_player);
        self.next_player += 1;
        let name = self.server.name(conn).unwrap_or_default();
        // As others see it on their screens.
        let name: String = name.chars().filter(|c| !c.is_control()).take(32).collect();
        let peer = Peer {
            player,
            name,
            ready: false,
            complete: false,
            known: FxHashSet::default(),
            ground: FxHashMap::default(),
            line: VecDeque::new(),
            newest: 0,
            used: 0,
            starving: 0,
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
                let Some(inputs) = inputs else { return };
                for (i, input) in inputs.ticks.into_iter().enumerate() {
                    let tick = inputs.first.wrapping_add(i as u32);
                    if tick > peer.newest {
                        peer.newest = tick;
                        peer.line.push_back((tick, input));
                    }
                }
                shorten(&mut peer.line);
            }
            Some((&wire::SAID, rest)) => match self.format.read_from_player(rest) {
                Some(FromPlayer::Ready { round }) if round == self.round && !peer.ready => {
                    peer.ready = true;
                    let name = peer.name.clone();
                    players::make(world, player, &name);
                    if names.insert(player, name.clone()).is_none() {
                        world.write_message(PlayerJoined { player, name });
                    }
                    self.say_names(names);
                }
                Some(FromPlayer::Ask { name, what }) if peer.ready => {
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
    pub fn steer(&mut self, world: &mut World) {
        for peer in self.peers.values_mut().filter(|p| p.ready) {
            let Some((tick, input)) = peer.line.pop_front() else {
                peer.starving += 1;
                if peer.starving == PATIENCE {
                    players::let_go(world, peer.player);
                }
                continue;
            };
            peer.starving = 0;
            peer.used = tick;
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
        self.tick += 1;
        self.look_at_scenes(world);
        self.send_outbox(world);
        if self.peers.is_empty() {
            // Whoever comes next is told everything.
            self.things.clear();
            self.trees.clear();
            self.resources.clear();
            self.grounds.clear();
        } else {
            let roots = find_roots(world);
            let changes = self.find_changes(world, &roots);
            self.grounds.look(world, &roots, self.tick);
            self.send_resources(world);
            let conns: Vec<ConnectionId> = self.peers.keys().copied().collect();
            let mut written = FxHashMap::default();
            for conn in conns {
                if self.peers[&conn].ready {
                    self.tell_one(world, conn, &roots, &changes, &mut written, settings);
                }
            }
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
            let to = all.filter(|(_, p)| p.ready && sent.to.is_none_or(|to| to == p.player));
            let to: Vec<ConnectionId> = to.map(|(c, _)| *c).collect();
            for conn in to {
                self.say(conn, &message);
            }
        }
    }

    fn send_resources(&mut self, world: &World) {
        let names = &world.resource::<Kinds>().resources;
        for name in names {
            let Ok(value) = reflect_resource(world, name) else {
                continue;
            };
            let value = value.to_string();
            let is_new = self.resources.get(name) != Some(&value);
            let peers = self.peers.iter();
            let to = peers.filter(|(_, p)| p.ready && (is_new || !p.complete));
            let to: Vec<ConnectionId> = to.map(|(c, _)| *c).collect();
            for conn in to {
                let message = FromHost::Resource {
                    name: name.clone(),
                    value: value.clone(),
                };
                self.say(conn, &message);
            }
            if is_new {
                self.resources.insert(name.clone(), value);
            }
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
        world: &mut World,
        roots: &[Root],
    ) -> FxHashMap<NetworkId, Vec<Thing>> {
        let this_run = world.increment_change_tick();
        let last_run = std::mem::replace(&mut self.last_run, this_run);
        let types = world.resource::<TypeRegistry>().len();
        if types != self.types {
            self.types = types;
            self.parts.clear();
        }
        let mut changes: FxHashMap<NetworkId, Vec<Thing>> = FxHashMap::default();
        let mut trees = FxHashMap::with_capacity_and_hasher(roots.len(), Default::default());
        for root in roots {
            let mut news = Vec::new();
            let ids = || root.all.iter().map(|(_, id)| *id);
            let ids = match self.trees.remove(&root.id) {
                Some(before) if before.iter().copied().eq(ids()) => before,
                before => {
                    let ids: Vec<NetworkId> = ids().collect();
                    if let Some(before) = before {
                        self.regrow(world, root, &before, &ids, &mut news);
                    }
                    ids
                }
            };
            for (entity, id) in &root.all {
                self.look_at(world, root, *entity, *id, [last_run, this_run], &mut news);
            }
            if !news.is_empty() {
                changes.insert(root.id, news);
            }
            trees.insert(root.id, ids);
        }
        self.trees = trees;
        let there: FxHashSet<Entity> = roots.iter().flat_map(|r| &r.all).map(|(e, _)| *e).collect();
        self.things.retain(|e, _| there.contains(e));
        changes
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
        let known = self.things.entry(entity).or_insert_with(|| Known {
            archetype,
            said: FxHashMap::default(),
            moved: self.tick,
            jumps,
            on,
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
        if entity == root.entity && known.on != on {
            news.push(Thing::Hangs(id, record::write(world, entity).on));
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
        let eyes = eyes.map(|r| (r.level, r.place));
        let away = |r: &Root| match eyes {
            _ if r.owner == Some(peer.player) => -1.0,
            _ if r.shared.everywhere => 0.0,
            Some((level, _)) if level != r.level => f64::INFINITY,
            Some((_, place)) => r.distance(world, place),
            None => 0.0,
        };
        let reach = |r: &Root| match (r.shared.reach > 0.0, settings.reach) {
            (true, _) => f64::from(r.shared.reach),
            (_, Some(reach)) => f64::from(reach),
            _ => f64::MAX,
        };
        let mut near = FxHashSet::with_capacity_and_hasher(peer.known.len(), Default::default());
        let mut new: Vec<(f64, &Root)> = Vec::new();
        for root in roots {
            let away = away(root);
            if peer.known.contains(&root.id) {
                // A little further, so that it doesn't come and go.
                if away <= reach(root) * 1.1 {
                    near.insert(root.id);
                }
            } else if away <= reach(root) {
                new.push((away, root));
            }
        }
        for gone in peer.known.difference(&near) {
            things.push(Thing::Gone(*gone));
        }
        peer.known = near;
        for root in roots.iter().filter(|r| peer.known.contains(&r.id)) {
            things.extend(changes.get(&root.id).into_iter().flatten().cloned());
        }
        new.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut left = CROWDED.saturating_sub(backlog) * quasar_replicate::FRAGMENT / 2;
        let mut all = true;
        for (_, root) in new {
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
            peer.known.insert(root.id);
        }
        let eye = eyes.map(|(level, place)| ground::eye(world, level, place));
        let grounds = &self.grounds;
        let news = grounds.tell(world, &mut peer.ground, &peer.known, eye);
        let of = |(id, text)| Thing::Ground(id, text);
        things.extend(news.texts.into_iter().map(of));
        all &= news.is_there;
        let now_complete = all && !peer.complete;
        peer.complete |= all;
        self.server_say_things(conn, things);
        if now_complete {
            let round = self.round;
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
        let rate = 1.0 / world.resource::<Clock>().step_duration().as_secs_f64();
        let every = (rate / f64::from(settings.per_second.max(1)))
            .round()
            .max(1.0) as u32;
        if !self.tick.is_multiple_of(every) {
            return;
        }
        let peer = &self.peers[&conn];
        let mut from: BTreeMap<u32, MovedFrom> = BTreeMap::new();
        let origins = world.get_resource::<Origins>();
        for root in roots.iter().filter(|r| peer.known.contains(&r.id)) {
            let own = root.owner == Some(peer.player);
            let mut level = None;
            for (i, (entity, id)) in root.all.iter().enumerate() {
                // What is below a player's own things is up to them.
                if own && i > 0 {
                    break;
                }
                let known = &self.things[entity];
                let loose = i == 0 && root.loose;
                let due = loose
                    || self.tick - known.moved <= AGAIN
                    || (id.0 % ROUND_TRIP) / every == (self.tick % ROUND_TRIP) / every;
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
                let key = if open { level } else { u32::MAX };
                let part = from.entry(key).or_insert_with(|| MovedFrom {
                    level,
                    origin: match origins {
                        Some(origins) if open => origins.of(root.level),
                        _ => DVec3::ZERO,
                    },
                    moved: Vec::new(),
                });
                part.moved.push(Moved {
                    id: *id,
                    at,
                    jumps: known.jumps,
                });
            }
        }
        let moves = Moves {
            round: self.round,
            tick: self.tick,
            used: peer.used,
            from: from.into_values().collect(),
        };
        for packet in self.format.write_moves(&moves) {
            let packet = wire::packet(wire::MOVES, &packet);
            self.server.send(conn, Channel::Unreliable, &packet);
        }
    }
}

/// Lets go of inputs when too many wait, those that change nothing first.
fn shorten(line: &mut VecDeque<(u32, Input)>) {
    /// This many are there to have one for every tick.
    const COMFORT: usize = 3;
    while line.len() > COMFORT {
        let same = (1..line.len()).find(|i| line[*i].1 == line[*i - 1].1);
        match same {
            Some(i) => {
                line.remove(i - 1);
            }
            None if line.len() > LONGEST_LINE => {
                line.pop_front();
            }
            None => break,
        }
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
    let mut roots = Vec::with_capacity(shared.len());
    for (entity, shared) in shared {
        if is_part(world, entity) {
            continue;
        }
        let mut tree = Vec::new();
        list(world, entity, &mut tree);
        let ids: Vec<(Entity, NetworkId)> =
            tree.into_iter().map(|e| (e, id_of(world, e))).collect();
        let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
        let at = world.get::<GlobalTransform>(entity);
        let at = at.map_or(quasar_math::Vec3::ZERO, |g| g.translation());
        let origins = world.get_resource::<Origins>();
        roots.push(Root {
            entity,
            id: ids[0].1,
            shared,
            level,
            place: origins.map_or(at.as_dvec3(), |o| o.to_world(level, at)),
            owner: world.get::<Owner>(entity).map(|o| o.0),
            all: ids,
            loose: record::is_loose(world, entity),
            #[cfg(feature = "voxel")]
            grids: crate::voxel::grids_in(world, entity),
        });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_loses_only_what_repeats() {
        let of = |n: u8| vec![(NetworkId(1), 0, vec![n])];
        let line = |all: &[u8]| -> VecDeque<(u32, Input)> {
            all.iter()
                .enumerate()
                .map(|(i, n)| (i as u32, of(*n)))
                .collect()
        };
        let left = |line: &VecDeque<(u32, Input)>| -> Vec<(u32, u8)> {
            line.iter().map(|(t, i)| (*t, i[0].2[0])).collect()
        };
        let mut waiting = line(&[0, 0, 0, 1, 0, 0]);
        shorten(&mut waiting);
        assert_eq!(left(&waiting), [(2, 0), (3, 1), (5, 0)]);
        // The press in the middle is kept, however long it takes.
        let mut waiting = line(&[1, 2, 3, 4, 5]);
        shorten(&mut waiting);
        assert_eq!(waiting.len(), 5);
    }
}
