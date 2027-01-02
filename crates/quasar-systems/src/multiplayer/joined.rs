//! The side of one who joined.
use super::follow::{Following, Predicted};
use super::host::is_in_the_open;
use super::wire::{self, FromHost, FromPlayer, Input, Inputs, Moves, NetFormat, Thing};
use super::{Kinds, LastGame, Outbox};
use crate::saves::record::Placer;
use crate::scenes::Scenes;
use quasar_components::level::level_name;
use quasar_components::multiplayer::{
    EachPlayer, Elsewhere, LeastDelay, Mine, Owner, PlayerId, Replica, Shared,
};
use quasar_components::{Resting, Transform};
use quasar_core::{FxHashMap, FxHashSet};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_net::{AnyAddr, AnyTransport};
use quasar_reflect::{TypeRegistry, reflect_remove, reflect_set_resource};
use quasar_replicate::{Channel, Client, EndpointConfig, Event, Followed, HostClock, LinkStats};
use quasar_scene::ecs::SceneId;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// What another player sees and hears with is not for us.
const SENSES: [&str; 7] = [
    "Camera",
    "KeepsAwake",
    "MovingOrigin",
    "SoundListener",
    "TileViewer",
    "VoxelViewer",
    "WorldPosition",
];

/// What a host said that no host would say.
const MISUNDERSTOOD: &str = "misunderstood the host";

/// So many of the last inputs are sent again and again.
const REPEATS: usize = 12;

pub(super) struct Joined {
    format: Arc<dyn NetFormat>,
    client: Client<AnyTransport>,
    stage: Joining,
    round: u32,
    me: Option<PlayerId>,
    /// The trees of [`Shared`] entities, by the first one.
    trees: FxHashMap<NetworkId, Vec<NetworkId>>,
    ids: FxHashMap<NetworkId, Entity>,
    clock: HostClock,
    /// Our own ticks.
    tick: u32,
    inputs: VecDeque<Input>,
    used: u32,
    problems: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joining {
    /// On the way to the host.
    Calling,
    /// The scenes are loading.
    Loading,
    /// They are there, and wait for what is in them.
    Filling,
    There,
}

impl Joined {
    pub fn new(
        line: AnyTransport,
        host: AnyAddr,
        name: &str,
        config: EndpointConfig,
        format: Arc<dyn NetFormat>,
    ) -> Self {
        Self {
            format,
            client: Client::new(line, host, name, config),
            stage: Joining::Calling,
            round: 0,
            me: None,
            trees: FxHashMap::default(),
            ids: FxHashMap::default(),
            clock: HostClock::default(),
            tick: 0,
            inputs: VecDeque::new(),
            used: 0,
            problems: Vec::new(),
        }
    }

    pub fn close(&mut self) {
        self.client.disconnect();
    }

    /// What the host put here, in the order of its numbers.
    pub fn take_entities(&mut self) -> Vec<(NetworkId, Entity)> {
        let mut all: Vec<_> = self.ids.drain().collect();
        all.sort_unstable();
        all
    }

    pub fn is_there(&self) -> bool {
        self.stage == Joining::There
    }

    pub fn stats(&self) -> Option<LinkStats> {
        self.client.stats()
    }

    fn say(&mut self, message: &FromPlayer) {
        let packet = wire::packet(wire::SAID, &self.format.write_from_player(message));
        self.client.send(Channel::Reliable, &packet);
    }

    pub fn receive(
        &mut self,
        world: &mut World,
        now: u64,
        names: &mut BTreeMap<PlayerId, String>,
        me: &mut PlayerId,
        before: &mut LastGame,
    ) -> Result<(), String> {
        self.client.update(now).map_err(|e| e.to_string())?;
        for event in self.client.take_events() {
            match event {
                Event::Disconnected(_, why) if why == "timed out" => {
                    return Err(match self.stage {
                        Joining::Calling => "nobody answers there".into(),
                        _ => "the host doesn't answer any more".into(),
                    });
                }
                Event::Disconnected(_, why) => return Err(why),
                Event::Message { payload, .. } => match payload.split_first() {
                    Some((&wire::MOVES, rest)) => {
                        if let Some(moves) = self.format.read_moves(rest) {
                            self.moves(world, moves);
                        }
                    }
                    Some((&wire::SAID, rest)) => {
                        let said = self.format.read_from_host(rest);
                        let said = said.ok_or(MISUNDERSTOOD)?;
                        self.hear(world, said, names, me, before)?;
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        super::ground::catch_up(world);
        self.look_at_scenes(world)
    }

    fn hear(
        &mut self,
        world: &mut World,
        said: FromHost,
        names: &mut BTreeMap<PlayerId, String>,
        me: &mut PlayerId,
        before: &mut LastGame,
    ) -> Result<(), String> {
        match said {
            FromHost::Welcome { you } => {
                self.me = Some(you);
                *me = you;
            }
            FromHost::Players(all) => *names = all,
            FromHost::Scenes { round, open } => {
                // Another host numbers other things the same.
                before.clear(world);
                self.forget(world);
                self.round = round;
                self.stage = Joining::Loading;
                if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
                    if open.is_empty() {
                        scenes.close_all();
                    }
                    scenes.reopen(&open);
                } else if !open.is_empty() {
                    return Err("this game has no scenes".into());
                }
            }
            FromHost::Things { round, things } if round == self.round => {
                self.place(world, things)?;
            }
            FromHost::Ground { round, id, changes } if round == self.round => {
                if let Some(entity) = self.entity(world, id) {
                    super::ground::change(world, entity, changes);
                }
            }
            FromHost::AllThere { round } if round == self.round => {
                self.stage = Joining::There;
                self.clear_out(world);
                if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
                    scenes.wait_for("others", 1, 1);
                }
            }
            FromHost::Things { .. } | FromHost::Ground { .. } | FromHost::AllThere { .. } => {}
            FromHost::Resource { name, value } => {
                let known = world.resource::<Kinds>().resources.contains(&name);
                let value = serde_json::from_str(&value);
                if let (true, Ok(value)) = (known, value) {
                    let done = reflect_set_resource(world, &name, value);
                    self.note_problem(done.err().map(|e| e.to_string()));
                }
            }
            FromHost::Note { name, what } => {
                let handler = world.resource::<Kinds>().notices.get(&name).copied();
                if let Some(handler) = handler {
                    handler(world, PlayerId::HOST, &what);
                }
            }
        }
        Ok(())
    }

    fn note_problem(&mut self, problem: Option<String>) {
        if let Some(problem) = problem
            && !self.problems.contains(&problem)
        {
            eprintln!("multiplayer: {problem}");
            self.problems.push(problem);
        }
    }

    /// Everything of the host is gone.
    fn forget(&mut self, world: &mut World) {
        for entity in self.ids.values() {
            if let Ok(entity) = world.get_entity_mut(*entity) {
                entity.despawn();
            }
        }
        self.ids.clear();
        self.trees.clear();
        self.inputs.clear();
        self.clock = HostClock::default();
    }

    /// Tells the host when its scenes are open here.
    fn look_at_scenes(&mut self, world: &mut World) -> Result<(), String> {
        if self.stage != Joining::Loading && self.stage != Joining::Filling {
            return Ok(());
        }
        let mut is_there = true;
        if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
            if scenes.is_settling() {
                scenes.wait_for("others", 0, 1);
            } else {
                is_there = !scenes.is_loading();
            }
            if scenes.has_failed() {
                return Err("a scene of the host is missing here".into());
            }
        }
        if self.stage == Joining::Loading && is_there {
            self.stage = Joining::Filling;
            // What the host has moves there, and not here as well.
            let mut shared = world
                .query_filtered::<Entity, (Or<(With<Shared>, With<EachPlayer>)>, Allow<Resting>)>();
            let shared: Vec<Entity> = shared.iter(world).collect();
            for entity in shared {
                mark(world, entity);
            }
            // The host has its own numbers for everything.
            let mut named =
                world.query_filtered::<Entity, (With<GameUuid>, With<SceneId>, Allow<Resting>)>();
            let named: Vec<Entity> = named.iter(world).collect();
            for entity in named {
                world.entity_mut(entity).remove::<GameUuid>();
            }
            let round = self.round;
            self.say(&FromPlayer::Ready { round });
        }
        Ok(())
    }

    /// Takes away what the scenes have and the host has not any more, or
    /// not near us.
    fn clear_out(&mut self, world: &mut World) {
        let mut left = world.query_filtered::<Entity, (
            Or<(With<Shared>, With<EachPlayer>)>,
            With<SceneId>,
            Without<NetworkId>,
            Allow<Resting>,
        )>();
        let left: Vec<Entity> = left.iter(world).collect();
        for entity in left {
            if let Ok(entity) = world.get_entity_mut(entity) {
                entity.despawn();
            }
        }
    }

    /// The entity with that number, unless the game took it away here.
    fn entity(&self, world: &World, id: NetworkId) -> Option<Entity> {
        let entity = self.ids.get(&id).copied();
        entity.filter(|e| world.get_entity(*e).is_ok())
    }

    fn place(&mut self, world: &mut World, things: Vec<Thing>) -> Result<(), String> {
        // Looks for the nodes of the scenes only when it is needed.
        let mut problems = Vec::new();
        let mut placer: Option<Placer<'_>> = None;
        // In two steps, because the placer holds on to `problems`.
        let mut hung = Vec::new();
        for thing in things {
            match thing {
                Thing::Here { ids, record, on } => {
                    let mut place = match placer.take() {
                        Some(placer) => placer,
                        None => Placer::new(world, &mut problems),
                    };
                    let above = record.on.clone();
                    let all = place.place_all(world, *record);
                    placer = Some(place);
                    let numbers: FxHashSet<NetworkId> = ids.iter().copied().collect();
                    let is_sound = numbers.len() == all.len() && ids.len() == all.len();
                    let first = all.first().filter(|_| is_sound).copied();
                    let first = first.ok_or(MISUNDERSTOOD)?;
                    if on.is_some_and(|on| numbers.contains(&on)) {
                        return Err(MISUNDERSTOOD.into());
                    }
                    for (entity, id) in all.iter().zip(&ids) {
                        // It was here before, in another tree.
                        if let Some(old) = self.ids.insert(*id, *entity)
                            && old != *entity
                            && let Ok(old) = world.get_entity_mut(old)
                        {
                            old.despawn();
                        }
                        let entity = world.get_entity_mut(*entity);
                        entity.map_err(|_| MISUNDERSTOOD)?.insert((*id, Replica));
                    }
                    if world.get_entity(first).is_err() {
                        return Err(MISUNDERSTOOD.into());
                    }
                    let parent = on.and_then(|on| self.entity(world, on));
                    match (parent, above) {
                        (Some(parent), _) => {
                            world.entity_mut(first).insert(ChildOf(parent));
                        }
                        (None, Some(above)) => hung.push((first, above)),
                        (None, None) => {
                            world.entity_mut(first).remove::<ChildOf>();
                        }
                    }
                    if let Some(on) = on {
                        let root = self.trees.iter_mut().find(|(_, all)| all.contains(&on));
                        if let Some((_, all)) = root {
                            all.extend(&ids);
                        }
                        self.dull(world, first);
                    } else {
                        self.trees.insert(ids[0], ids);
                        self.settle_owner(world, first);
                    }
                }
                Thing::Gone(id) => {
                    let ids = self.trees.remove(&id).unwrap_or_else(|| vec![id]);
                    for id in &ids {
                        self.ids.remove(id).map(|e| world.try_despawn(e));
                    }
                    for all in self.trees.values_mut() {
                        all.retain(|i| !ids.contains(i));
                    }
                }
                Thing::Set(id, name, value) => {
                    let Some(entity) = self.entity(world, id) else {
                        continue;
                    };
                    let value = serde_json::from_str(&value).unwrap_or_default();
                    let ready = world.resource::<TypeRegistry>().prepare(&name, value);
                    match ready {
                        Ok(component) => {
                            component.insert(&mut world.entity_mut(entity));
                            if name == "Owner" {
                                self.settle_owner(world, entity);
                            } else if SENSES.contains(&&*name) {
                                self.dull(world, entity);
                            }
                        }
                        Err(e) => eprintln!("multiplayer: {name}: {e}"),
                    }
                }
                Thing::Without(id, name) => {
                    if let Some(entity) = self.entity(world, id) {
                        let _ = reflect_remove(world, entity, &name);
                        if name == "Owner" {
                            self.settle_owner(world, entity);
                        }
                    }
                }
                Thing::Hangs(id, on) => {
                    let Some(entity) = self.entity(world, id) else {
                        continue;
                    };
                    match on {
                        Some(above) => hung.push((entity, above)),
                        None => {
                            world.entity_mut(entity).remove::<ChildOf>();
                        }
                    }
                    if let Some(mut own) = world.get_mut::<Predicted>(entity) {
                        own.0.start_over();
                    }
                    if let Some(mut following) = world.get_mut::<Following>(entity) {
                        following.0.start_over();
                    }
                }
            }
        }
        if !hung.is_empty() {
            let mut placer = match placer {
                Some(placer) => placer,
                None => Placer::new(world, &mut problems),
            };
            for (entity, above) in hung {
                if world.get_entity(entity).is_ok() {
                    placer.hang(world, entity, &above);
                }
            }
        }
        Ok(())
    }

    /// Whether an entity and what is below it is ours now.
    fn settle_owner(&mut self, world: &mut World, entity: Entity) {
        let owner = world.get::<Owner>(entity).map(|o| o.0);
        if owner.is_none() || owner == self.me {
            let mut stack = vec![entity];
            while let Some(entity) = stack.pop() {
                stack.extend(world.get::<Children>(entity).into_iter().flatten());
                world.entity_mut(entity).remove::<Elsewhere>();
            }
        }
        if owner.is_some() && owner == self.me {
            world
                .entity_mut(entity)
                .remove::<(Replica, Following)>()
                .insert((Mine, Predicted::default()));
        } else {
            world
                .entity_mut(entity)
                .remove::<(Mine, Predicted)>()
                .insert(Replica);
            if owner.is_some() {
                self.dull(world, entity);
            }
        }
    }

    /// Another player's eyes and ears are not ours.
    fn dull(&self, world: &mut World, entity: Entity) {
        let mut above = Some(entity);
        let mut owner = None;
        while let Some(e) = above
            && owner.is_none()
        {
            owner = world.get::<Owner>(e).map(|o| o.0);
            above = world.get::<ChildOf>(e).map(ChildOf::parent);
        }
        if owner.is_none() || owner == self.me {
            return;
        }
        let mut stack = vec![entity];
        while let Some(entity) = stack.pop() {
            stack.extend(world.get::<Children>(entity).into_iter().flatten());
            world.entity_mut(entity).insert(Elsewhere);
            for name in SENSES {
                let _ = reflect_remove(world, entity, name);
            }
        }
    }

    // ── Moving ─────────────────────────────────────────────────────────

    fn moves(&mut self, world: &mut World, moves: Moves) {
        if moves.round != self.round || self.stage == Joining::Calling {
            return;
        }
        self.clock.hear(moves.tick);
        self.used = self.used.max(moves.used);
        for part in &moves.from {
            for moved in &part.moved {
                let Some(entity) = self.entity(world, NetworkId(moved.id)) else {
                    continue;
                };
                let level = world.get(entity).copied().unwrap_or_default();
                let open = is_in_the_open(world, entity);
                if open && wire::level_number(level_name(world, level)) != part.level {
                    continue;
                }
                let place = if open && moved.on.is_none() {
                    part.origin + moved.at.translation.as_dvec3()
                } else {
                    moved.at.translation.as_dvec3()
                };
                if world.get::<Mine>(entity).is_some() {
                    // Whether that is news is known for each: they come in
                    // several packets.
                    let on = moved.on.and_then(|on| self.entity(world, NetworkId(on)));
                    super::follow::correct(world, entity, moves.used, place, moved, on);
                    continue;
                }
                let mut entity = world.entity_mut(entity);
                if !entity.contains::<Following>() {
                    entity.insert(Following::default());
                }
                let mut following = entity.get_mut::<Following>().expect("just added");
                following.0.hear(moves.tick, place, moved);
            }
        }
    }

    /// Before a tick: the others go on their way.
    pub fn follow(&mut self, world: &mut World) {
        self.tick += 1;
        if self.clock.tick().is_none() {
            return;
        }
        let mut first = world.query_filtered::<Entity, (With<LeastDelay>, Allow<Resting>)>();
        let mut stack: Vec<Entity> = first.iter(world).collect();
        let mut soonest = FxHashSet::default();
        while let Some(entity) = stack.pop() {
            if soonest.insert(entity) {
                stack.extend(world.get::<Children>(entity).into_iter().flatten());
            }
        }
        let mut all = world.query_filtered::<(Entity, &mut Following), Allow<Resting>>();
        let places: Vec<(Entity, Followed)> = all
            .iter_mut(world)
            .filter_map(|(e, mut f)| Some((e, f.0.now(&self.clock, soonest.contains(&e))?)))
            .collect();
        for (entity, at) in places {
            let turned = Transform {
                rotation: at.rotation,
                scale: at.scale,
                ..Transform::IDENTITY
            };
            super::follow::put(world, entity, at.place, turned);
            if at.jumped {
                super::follow::jump(world, entity);
            }
        }
    }

    /// After a tick: tells the host what our player does.
    pub fn tell(&mut self, world: &mut World, now: u64) {
        let asks = std::mem::take(&mut world.resource_mut::<Outbox>().0);
        for ask in asks {
            let message = FromPlayer::Ask {
                name: ask.name,
                what: ask.what,
            };
            self.say(&message);
        }
        if self.stage == Joining::There {
            self.note_input(world);
            let count = self.inputs.len() as u32;
            let inputs = Inputs {
                round: self.round,
                seen: self.clock.shown().unwrap_or_default(),
                first: (self.tick + 1).saturating_sub(count),
                ticks: self.inputs.iter().cloned().collect(),
            };
            let packet = self.format.write_inputs(&inputs);
            // Nothing larger is sent, and nobody would know why the player
            // stands still.
            let most = wire::PACKET;
            let is_large = packet.len() > most;
            self.note_problem(is_large.then(|| {
                format!("the input of one tick takes more than {most} bytes and can't be sent")
            }));
            let packet = wire::packet(wire::INPUTS, &packet);
            self.client.send(Channel::Unreliable, &packet);
        }
        if let Err(e) = self.client.update(now) {
            eprintln!("multiplayer: {e}");
        }
    }

    fn note_input(&mut self, world: &mut World) {
        let mut mine = world.query_filtered::<(Entity, &NetworkId), With<Mine>>();
        let mine: Vec<(Entity, NetworkId)> = mine.iter(world).map(|(e, id)| (e, *id)).collect();
        let kinds = world.resource::<Kinds>();
        let mut input = Vec::new();
        for (entity, id) in &mine {
            for (i, kind) in kinds.inputs.iter().enumerate() {
                input.extend((kind.read)(world, *entity).map(|bytes| (*id, i as u8, bytes)));
            }
        }
        self.inputs.push_back(input);
        // What the host has used it needs no more.
        let waiting = self.tick.saturating_sub(self.used) as usize;
        while self.inputs.len() > waiting.clamp(1, REPEATS) {
            self.inputs.pop_front();
        }
        for (entity, _) in mine {
            let on = world.get::<Predicted>(entity).and_then(|own| own.0.on());
            let body = on.and_then(|on| self.entity(world, NetworkId(on)));
            if on.is_none() || body.is_some() {
                super::follow::note(world, entity, self.tick, body);
            }
        }
    }
}

/// What is there is a copy, with all below it.
fn mark(world: &mut World, entity: Entity) {
    let mut stack = vec![entity];
    while let Some(entity) = stack.pop() {
        stack.extend(world.get::<Children>(entity).into_iter().flatten());
        world.entity_mut(entity).insert(Replica);
    }
}
