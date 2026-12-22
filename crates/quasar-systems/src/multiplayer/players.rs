//! A player for everyone who plays.
use super::{Kinds, Multiplayer};
use crate::saves::Saves;
use crate::saves::record::{self, Above, Placer, Record};
use crate::scenes::{self, OfScene, Scenes};
use quasar_components::multiplayer::{EachPlayer, Elsewhere, Mine, Owner, PlayerId, Replica};
use quasar_components::{Persistent, Resting, Transform, WorldPosition};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::Vec3;
use quasar_runtime::Role;
use quasar_scene::ecs::SceneId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What players had when they left, by their names (a resource). It goes in
/// saved games, and comes back with the player: see [`EachPlayer::remember`].
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Remembered {
    of: BTreeMap<String, Vec<(String, Record)>>,
}

/// Of which game [`Remembered`] is.
#[derive(Resource, Default)]
pub(super) struct Game(u64);

impl Remembered {
    /// Those who were here and may come back.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.of.keys().map(String::as_str)
    }

    /// Whoever has that name starts anew the next time.
    pub fn forget(&mut self, name: &str) {
        self.of.remove(name);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.of.is_empty()
    }

    pub(crate) fn each_record(&mut self, change: impl FnMut(&mut Record)) {
        let all = self.of.values_mut().flatten().map(|(_, r)| r);
        all.for_each(change);
    }

    fn take(&mut self, name: &str, of: &str) -> Option<Record> {
        let records = self.of.get_mut(name)?;
        let i = records.iter().position(|(o, _)| o == of)?;
        Some(records.swap_remove(i).1)
    }

    fn put(&mut self, name: &str, of: &str, record: Record) {
        let records = self.of.entry(name.to_owned()).or_default();
        records.retain(|(o, _)| o != of);
        records.push((of.to_owned(), record));
    }
}

/// The nodes that every player gets one of.
#[derive(Resource, Default)]
pub(super) struct Templates(Vec<Template>);

#[derive(Clone)]
struct Template {
    each: EachPlayer,
    /// The one of the host. A computer where nobody plays has none.
    entity: Entity,
    /// What it hung on.
    on: Option<Entity>,
    source: Source,
    /// Tells it from others, also in a saved game.
    key: String,
}

#[derive(Clone)]
enum Source {
    /// The scene, how it is called, and the node in it.
    Node {
        file: String,
        scene: String,
        node: String,
    },
    Made(Box<Record>),
}

/// The player of someone who joined.
#[derive(Component, Clone)]
pub(crate) struct Guest {
    name: String,
    key: String,
    remember: bool,
}

type Own = (Without<Guest>, Without<Replica>, Allow<Resting>);

/// The nodes with [`EachPlayer`] that a scene brought are the host's own
/// player, and what others get one like.
pub(super) fn note(world: &mut World) {
    let role = world.get_resource::<Role>().copied().unwrap_or_default();
    if role == Role::Client {
        return;
    }
    // A server that shares its world in its own way keeps what it has.
    let nobody = role == Role::Server && world.resource::<Multiplayer>().is_host();
    let mut own = world.query_filtered::<(Entity, &EachPlayer), Own>();
    let own: Vec<(Entity, EachPlayer)> = own.iter(world).map(|(e, p)| (e, *p)).collect();
    let is_open = |world: &World, scene: &str| {
        let scenes = world.get_resource::<Scenes>();
        scenes.is_some_and(|s| s.is_open(scene))
    };
    let mut templates = std::mem::take(&mut world.resource_mut::<Templates>().0);
    templates.retain(|t| {
        let open = match &t.source {
            Source::Node { scene, .. } => is_open(world, scene),
            Source::Made(_) => true,
        };
        world.get_entity(t.entity).is_ok() || nobody && open
    });
    let known: Vec<Entity> = templates.iter().map(|t| t.entity).collect();
    if nobody {
        // Whoever played here before goes, as nobody does now.
        for entity in &known {
            let _ = world.try_despawn(*entity);
        }
    }
    let mut new = own;
    new.retain(|(e, _)| !known.contains(e));
    new.sort_by_key(|(e, _)| *e);
    for (entity, each) in new {
        let of = world.get::<OfScene>(entity).map(|o| o.0.to_string());
        let node = world.get::<SceneId>(entity).map(|n| n.0.clone());
        let file = of.as_ref().and_then(|scene| {
            let scenes = world.get_resource::<Scenes>()?;
            scenes.file_of(scene)
        });
        let (source, key) = match (file, of, node) {
            (Some(file), Some(scene), Some(node)) => {
                let key = format!("{scene}/{node}");
                (Source::Node { file, scene, node }, key)
            }
            _ => {
                let name = world.get::<Name>(entity).map(|n| n.to_string());
                let record = record::write_part(world, entity);
                (Source::Made(Box::new(record)), name.unwrap_or_default())
            }
        };
        templates.push(Template {
            each,
            entity,
            on: world.get::<ChildOf>(entity).map(ChildOf::parent),
            source,
            key,
        });
        if nobody {
            world.entity_mut(entity).despawn();
        } else {
            world.entity_mut(entity).insert(Owner(PlayerId::HOST));
        }
    }
    world.resource_mut::<Templates>().0 = templates;
    forget_old_game(world);
    send_home(world);
    settle_owners(world);
}

/// What a game that was loaded remembers.
pub(crate) fn remember(world: &mut World, players: Remembered) {
    let game = world.get_resource::<Saves>().map_or(0, Saves::game);
    world.insert_resource(players);
    world.insert_resource(Game(game));
}

/// In a new game nobody was there before.
fn forget_old_game(world: &mut World) {
    let game = world.get_resource::<Saves>().map_or(0, Saves::game);
    if world.resource::<Game>().0 != game {
        remember(world, Remembered::default());
    }
}

/// The game was ended for the others.
fn send_home(world: &mut World) {
    if !world.resource::<Multiplayer>().is_alone() {
        return;
    }
    let mut left = world.query_filtered::<(&Owner, &Guest), Allow<Resting>>();
    let left: Vec<(PlayerId, String)> = left
        .iter(world)
        .map(|(o, g)| (o.0, g.name.clone()))
        .collect();
    for (player, name) in left {
        take(world, player, &name);
    }
}

/// Marks what belongs to the player at this computer, the host, and to others.
fn settle_owners(world: &mut World) {
    let mut all = world.query_filtered::<(Entity, &Owner, Has<Mine>), Allow<Resting>>();
    let all: Vec<(Entity, bool, bool)> = all
        .iter(world)
        .map(|(e, owner, mine)| (e, owner.0 == PlayerId::HOST, mine))
        .collect();
    for (entity, is_mine, was_mine) in all {
        if is_mine && !was_mine {
            world.entity_mut(entity).insert(Mine);
        } else if !is_mine && was_mine {
            world.entity_mut(entity).remove::<Mine>();
        }
        let mut stack = vec![entity];
        while let Some(entity) = stack.pop() {
            stack.extend(world.get::<Children>(entity).into_iter().flatten());
            if world.get::<Elsewhere>(entity).is_some() != is_mine {
                continue;
            }
            let mut entity = world.entity_mut(entity);
            if is_mine {
                entity.remove::<Elsewhere>();
            } else {
                entity.insert(Elsewhere);
            }
        }
    }
}

/// Makes a player for someone who came, unless there is one already.
pub(super) fn make(world: &mut World, player: PlayerId, name: &str) {
    let mut there = world.query_filtered::<(&Owner, &Guest), Allow<Resting>>();
    let there: Vec<(PlayerId, String)> = there
        .iter(world)
        .map(|(o, g)| (o.0, g.key.clone()))
        .collect();
    let templates = world.resource::<Templates>().0.clone();
    for template in templates {
        let is_same = |(p, key): &(PlayerId, String)| *p == player && *key == template.key;
        if there.iter().any(is_same) {
            continue;
        }
        let mut old = world.resource_mut::<Remembered>();
        let old = old.take(name, &template.key);
        let entity = match old {
            Some(record) => bring_back(world, record),
            None => {
                let count = there.iter().filter(|(_, key)| *key == template.key).count();
                begin(world, &template, count + 1)
            }
        };
        let Some(entity) = entity else { continue };
        world.entity_mut(entity).remove::<Persistent>().insert((
            Owner(player),
            Guest {
                name: name.to_owned(),
                key: template.key,
                remember: template.each.remember,
            },
        ));
    }
    settle_owners(world);
}

fn bring_back(world: &mut World, record: Record) -> Option<Entity> {
    let (on, origin) = (record.on.clone(), record.origin);
    let mut problems = Vec::new();
    let mut placer = Placer::without_nodes(world, &mut problems);
    let entity = *placer.place_all(world, record).first()?;
    if let Some(on) = on {
        placer.hang(world, entity, &on);
    }
    quasar_components::position::catch_up(world, entity, origin);
    Some(entity)
}

/// The player as it is in the scene.
fn begin(world: &mut World, template: &Template, number: usize) -> Option<Entity> {
    let entity = match &template.source {
        Source::Node { file, node, .. } => match scenes::copy_node(world, file, node) {
            Ok(entity) => entity,
            Err(e) => {
                eprintln!("multiplayer: {e}");
                return None;
            }
        },
        Source::Made(record) => {
            let mut problems = Vec::new();
            let mut record = Record::clone(record);
            forget_ids(&mut record);
            let mut placer = Placer::without_nodes(world, &mut problems);
            *placer.place_all(world, record).first()?
        }
    };
    if let Some(on) = template.on.filter(|on| world.get_entity(*on).is_ok()) {
        world.entity_mut(entity).insert(ChildOf(on));
    }
    // The host went on to another scene, and its player with it: that is
    // where the others are.
    let is_open = match &template.source {
        Source::Node { scene, .. } => world.resource::<Scenes>().is_open(scene),
        Source::Made(_) => false,
    };
    if !is_open && let Some(at) = world.get::<Transform>(template.entity).copied() {
        let on = world.get::<ChildOf>(template.entity).map(ChildOf::parent);
        let place = world.get::<WorldPosition>(template.entity).copied();
        let mut entity = world.entity_mut(entity);
        entity.insert(at);
        match on {
            Some(on) => entity.insert(ChildOf(on)),
            None => entity.remove::<ChildOf>(),
        };
        match place {
            Some(place) => entity.insert(place),
            None => entity.remove::<WorldPosition>(),
        };
    }
    if let Some(mut at) = world.get_mut::<Transform>(entity) {
        let aside = at.rotation * Vec3::X * template.each.apart * number as f32;
        at.translation += aside;
        if let Some(mut place) = world.get_mut::<WorldPosition>(entity) {
            place.0 += aside.as_dvec3();
        }
    }
    Some(entity)
}

fn forget_ids(record: &mut Record) {
    record.id = None;
    record.children.iter_mut().for_each(forget_ids);
}

/// The record of someone's player, to be put back later.
fn note_down(world: &World, entity: Entity) -> Record {
    let mut record = record::write(world, entity);
    forget_ids(&mut record);
    // It hangs on something that may be gone by then.
    if matches!(record.on, Some(Above::Id(_))) {
        record.on = None;
    }
    record.components.remove("Owner");
    record
}

/// Someone left: their player goes, and what else they had is nobody's.
pub(super) fn take(world: &mut World, player: PlayerId, name: &str) {
    let mut theirs = world.query_filtered::<(Entity, &Owner, Option<&Guest>), Allow<Resting>>();
    let theirs: Vec<(Entity, Option<Guest>)> = theirs
        .iter(world)
        .filter(|(_, owner, _)| owner.0 == player)
        .map(|(e, _, guest)| (e, guest.cloned()))
        .collect();
    for (entity, guest) in theirs {
        let Some(guest) = guest else {
            if let Ok(mut entity) = world.get_entity_mut(entity) {
                entity.remove::<(Owner, Mine)>();
            }
            let mut stack = vec![entity];
            while let Some(entity) = stack.pop() {
                stack.extend(world.get::<Children>(entity).into_iter().flatten());
                world.entity_mut(entity).remove::<Elsewhere>();
            }
            continue;
        };
        if world.get_entity(entity).is_err() {
            continue;
        }
        if guest.remember {
            let record = note_down(world, entity);
            let mut remembered = world.resource_mut::<Remembered>();
            remembered.put(name, &guest.key, record);
        }
        world.entity_mut(entity).despawn();
    }
}

/// What all who play and those who left have now, for a saved game.
pub(crate) fn for_save(world: &mut World) -> Remembered {
    // A game that only one can play has none.
    let mut all = world
        .get_resource::<Remembered>()
        .cloned()
        .unwrap_or_default();
    let mut here = world.query_filtered::<(Entity, &Guest), Allow<Resting>>();
    let here: Vec<(Entity, Guest)> = here.iter(world).map(|(e, g)| (e, g.clone())).collect();
    for (entity, guest) in here {
        if guest.remember {
            let record = note_down(world, entity);
            all.put(&guest.name, &guest.key, record);
        }
    }
    all
}

/// Nothing is heard from a player any more: they stop walking.
pub(super) fn let_go(world: &mut World, player: PlayerId) {
    let mut theirs = world.query::<(Entity, &Owner)>();
    let theirs: Vec<Entity> = theirs
        .iter(world)
        .filter(|(_, owner)| owner.0 == player)
        .map(|(e, _)| e)
        .collect();
    let rest: Vec<_> = world
        .resource::<Kinds>()
        .inputs
        .iter()
        .map(|i| i.rest)
        .collect();
    for entity in theirs {
        for rest in &rest {
            rest(world, entity);
        }
    }
}
