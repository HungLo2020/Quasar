//! Entities as text and back.
use super::{ThingPlace, Upgrades};
use crate::scenes::{Made, OfScene, PersistentNodes};
use quasar_components::{
    EachPlayer, GlobalTransform, InLevel, Kind, Level, Origins, Persistent, Resting, Transform,
    level::{first_called, level_name},
};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::DVec3;
use quasar_reflect::{TypeRegistry, reflect_entity};
use quasar_scene::ecs::SceneId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// What an entity in a save has, by the names of its components.
pub type Components = BTreeMap<String, Value>;

/// Left out of [`Record::components`]: they have fields of their own, or
/// mean nothing in the next run.
const SKIPPED: [&str; 5] = ["GameUuid", "Name", "NetworkId", "SceneId", "OnlyIn"];

/// A node of an open scene.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Node {
    pub scene: String,
    pub node: String,
}

/// What an entity hangs on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Above {
    Id(GameUuid),
    Node(Node),
    /// The level with that name.
    Level(String),
}

/// An entity with everything below it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<GameUuid>,
    /// The version of the game that wrote it, if it is on its own.
    #[serde(skip_serializing_if = "is_zero")]
    pub version: u32,
    /// Where in the world's plan it is, if it sleeps with its part of the
    /// world.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<[i32; 2]>,
    /// The first and last cell that its block grids reach over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<[[i32; 2]; 2]>,
    /// The names of the block grids in it, whose blocks have files of their
    /// own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<String>,
    /// Where it is, if it has a file of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<ThingPlace>,
    /// What it is in its scene, if it came with one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Node>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<Above>,
    /// Where its level's numbers were counted from.
    #[serde(skip_serializing_if = "is_origin")]
    pub origin: DVec3,
    pub components: Components,
    /// What its scene gave it and it doesn't have any more.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub without: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Record>,
}

fn is_origin(place: &DVec3) -> bool {
    *place == DVec3::ZERO
}

fn is_zero(version: &u32) -> bool {
    *version == 0
}

fn node_of(world: &World, entity: Entity) -> Option<Node> {
    Some(Node {
        scene: world.get::<OfScene>(entity)?.0.to_string(),
        node: world.get::<SceneId>(entity)?.0.clone(),
    })
}

/// The record of an entity that is on its own: its parent, if any, is not
/// saved with it.
#[cfg(feature = "multiplayer")]
pub fn write(world: &World, entity: Entity) -> Record {
    write_alone(world, entity, false)
}

/// The same without what the entity's [`Kind`] says anyway. Only
/// [`Placer::place`] puts that back.
pub fn write_short(world: &World, entity: Entity) -> Record {
    write_alone(world, entity, true)
}

fn write_alone(world: &World, entity: Entity, is_short: bool) -> Record {
    let mut record = write_with_children(world, entity, is_short);
    record.components.remove("Persistent");
    let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
    let origins = world.get_resource::<Origins>();
    record.origin = origins.map_or(DVec3::ZERO, |o| o.of(level));
    record.on = above(world, entity);
    let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
    let is_part = parent
        .is_some_and(|p| world.get::<Level>(p).is_none() && world.get::<Transform>(p).is_some());
    if record.origin != DVec3::ZERO
        && !is_part
        && !record.components.contains_key("WorldPosition")
        && let Some(at) = world.get::<Transform>(entity)
    {
        let place = record.origin + at.translation.as_dvec3();
        let place = serde_json::to_value(place).expect("plain numbers");
        record.components.insert("WorldPosition".into(), place);
    }
    // Nobody could find a nameless parent again: it goes on where it is.
    if is_loose(world, entity)
        && let Some(at) = world.get::<GlobalTransform>(entity)
    {
        let (scale, rotation, translation) = at.0.to_scale_rotation_translation();
        let at = Transform {
            translation,
            rotation,
            scale,
        };
        let place = record.origin + at.translation.as_dvec3();
        let at = serde_json::to_value(at).expect("plain numbers");
        record.components.insert("Transform".into(), at);
        if record.origin != DVec3::ZERO {
            let place = serde_json::to_value(place).expect("plain numbers");
            record.components.insert("WorldPosition".into(), place);
        }
    }
    record
}

/// What something that is on its own hangs on. All that is in a level is on
/// its place.
pub fn above(world: &World, entity: Entity) -> Option<Above> {
    let parent = world.get::<ChildOf>(entity)?.parent();
    let level = if world.get::<Level>(parent).is_some() {
        InLevel::new(parent)
    } else if let Some(node) = node_of(world, parent) {
        return Some(Above::Node(node));
    } else if let Some(id) = world.get::<GameUuid>(parent) {
        return Some(Above::Id(*id));
    } else {
        world.get::<InLevel>(entity).copied().unwrap_or_default()
    };
    let name = level_name(world, level);
    (!name.is_empty()).then(|| Above::Level(name.to_owned()))
}

/// Whether it hangs on something that has no name anywhere else.
pub fn is_loose(world: &World, entity: Entity) -> bool {
    world.get::<ChildOf>(entity).is_some_and(|p| {
        let parent = p.parent();
        world.get::<Level>(parent).is_none()
            && world.get::<GameUuid>(parent).is_none()
            && node_of(world, parent).is_none()
    })
}

/// The record of an entity that is part of another one.
#[cfg(feature = "multiplayer")]
pub fn write_part(world: &World, entity: Entity) -> Record {
    write_with_children(world, entity, false)
}

#[cfg_attr(not(feature = "content"), allow(clippy::only_used_in_recursion))]
fn write_with_children(world: &World, entity: Entity, is_short: bool) -> Record {
    let mut components = reflect_entity(world, entity);
    for name in SKIPPED {
        components.remove(name);
    }
    let made = world.get::<Made>(entity);
    #[cfg_attr(not(feature = "content"), expect(unused_mut))]
    let mut without = made.map_or(Vec::new(), |made| {
        let gone = made
            .0
            .iter()
            .filter(|name| !components.contains_key(*name) && !SKIPPED.contains(&name.as_str()));
        gone.cloned().collect()
    });
    let from = node_of(world, entity);
    // A scene says more about its nodes than their kind.
    #[cfg(feature = "content")]
    if is_short && from.is_none() {
        crate::content::shorten(world, entity, &mut components, &mut without);
    }
    let children = world.get::<Children>(entity).into_iter().flatten();
    Record {
        id: world.get::<GameUuid>(entity).copied(),
        version: 0,
        cell: None,
        area: None,
        grids: Vec::new(),
        place: None,
        from,
        name: world
            .get::<Name>(entity)
            .map(|n| n.as_str().to_owned())
            .unwrap_or_default(),
        on: None,
        origin: DVec3::ZERO,
        without,
        components,
        children: children
            .filter(|c| world.get::<Level>(**c).is_none())
            .map(|c| write_with_children(world, *c, is_short))
            .collect(),
    }
}

impl Record {
    /// Brings it to the version of the game that is running.
    pub fn upgrade(&mut self, upgrades: &Upgrades) {
        self.upgrade_from(self.version, upgrades);
        self.version = upgrades.version;
    }

    fn upgrade_from(&mut self, version: u32, upgrades: &Upgrades) {
        upgrades.entity(version, &mut self.components);
        for child in &mut self.children {
            child.upgrade_from(version, upgrades);
        }
    }
}

/// Notes where in the world something in the open is, if its level counts
/// from another place now than when the record was made.
fn say_place(world: &mut World, record: &mut Record) {
    if record.components.contains_key("WorldPosition") {
        return;
    }
    let level = match &record.on {
        None => InLevel::MAIN,
        Some(Above::Level(name)) => match first_called(world, name) {
            Some(level) => InLevel::new(level),
            None => return,
        },
        Some(_) => return,
    };
    let origins = world.get_resource::<Origins>();
    if origins.is_none_or(|o| o.of(level) == record.origin) {
        return;
    }
    let at = record.components.get("Transform");
    let at = at.and_then(|at| serde_json::from_value::<Transform>(at.clone()).ok());
    if let Some(at) = at {
        let place = record.origin + at.translation.as_dvec3();
        let place = serde_json::to_value(place).expect("plain numbers");
        record.components.insert("WorldPosition".into(), place);
    }
}

/// Puts records into a world.
pub struct Placer<'a> {
    types: TypeRegistry,
    /// The nodes that are there.
    nodes: HashMap<Node, Entity>,
    /// Those that a record was put on.
    used: HashSet<Entity>,
    /// The records leave out what their kinds say.
    is_short: bool,
    pub problems: &'a mut Vec<String>,
}

impl<'a> Placer<'a> {
    pub fn new(world: &mut World, problems: &'a mut Vec<String>) -> Self {
        let mut nodes = world.query_filtered::<(Entity, &OfScene, &SceneId), Allow<Resting>>();
        let nodes = nodes.iter(world).map(|(e, scene, node)| {
            let node = Node {
                scene: scene.0.to_string(),
                node: node.0.clone(),
            };
            (node, e)
        });
        Self {
            nodes: nodes.collect(),
            used: HashSet::new(),
            is_short: false,
            types: world.resource::<TypeRegistry>().clone(),
            problems,
        }
    }

    /// One that finds no nodes, for things that wake up: theirs went to
    /// sleep with them.
    pub fn without_nodes(world: &World, problems: &'a mut Vec<String>) -> Self {
        Self {
            nodes: HashMap::new(),
            used: HashSet::new(),
            is_short: false,
            types: world.resource::<TypeRegistry>().clone(),
            problems,
        }
    }

    /// Makes the entity of a record, or changes the node that it is.
    pub fn place(&mut self, world: &mut World, record: Record) -> Entity {
        let entity = self.place_unmarked(world, record);
        world.entity_mut(entity).insert(Persistent);
        entity
    }

    /// The same for something that isn't saved with the whole game.
    pub fn place_unmarked(&mut self, world: &mut World, mut record: Record) -> Entity {
        say_place(world, &mut record);
        let above = record.on.clone();
        #[cfg(feature = "content")]
        crate::content::ready(world);
        self.is_short = true;
        let entity = self.place_below(world, record, None, &mut Vec::new());
        self.is_short = false;
        if above.is_none() && world.get::<ChildOf>(entity).is_some() {
            world.entity_mut(entity).remove::<ChildOf>();
        }
        entity
    }

    /// The same for something that isn't to be saved. Returns it and what is
    /// below it, in the order of the record; what the scene had there and
    /// the record has not is gone.
    #[cfg(feature = "multiplayer")]
    pub fn place_all(&mut self, world: &mut World, record: Record) -> Vec<Entity> {
        let mut all = Vec::new();
        self.place_below(world, record, None, &mut all);
        let mut extra = Vec::new();
        for entity in &all {
            let children = world.get::<Children>(*entity).into_iter().flatten();
            let is_extra = |c: &&Entity| {
                !all.contains(c)
                    && world.get::<SceneId>(**c).is_some()
                    && world.get::<Level>(**c).is_none()
            };
            extra.extend(children.filter(is_extra).copied());
        }
        for entity in extra {
            world.entity_mut(entity).despawn();
        }
        all
    }

    fn place_below(
        &mut self,
        world: &mut World,
        record: Record,
        on: Option<Entity>,
        all: &mut Vec<Entity>,
    ) -> Entity {
        #[cfg(feature = "content")]
        let record = {
            let mut record = record;
            if self.is_short && record.from.is_none() {
                crate::content::lengthen(world, &mut record.components, &record.without);
            }
            record
        };
        let there = record.from.as_ref().and_then(|n| self.nodes.get(n));
        let mut entity = match there.copied() {
            Some(entity) => world.entity_mut(entity),
            None => world.spawn_empty(),
        };
        let id = entity.id();
        self.used.insert(id);
        all.push(id);
        if let Some(from) = record.from
            && there.is_none()
        {
            entity.insert((OfScene(from.scene.into()), SceneId(from.node)));
        }
        if let Some(uuid) = record.id {
            entity.insert(uuid);
        }
        if !record.name.is_empty() {
            entity.insert(Name::new(record.name));
        }
        if let Some(on) = on {
            entity.insert(ChildOf(on));
        }
        for (name, value) in record.components {
            if name == "Kind"
                && let Some(kind) = value.as_str()
            {
                // The record has all of it.
                entity.insert(Kind::whole(kind));
                continue;
            }
            match self.types.prepare(&name, value) {
                Ok(component) => component.insert(&mut entity),
                Err(e) => self.problem(format!("{name}: {e}")),
            }
        }
        for name in &record.without {
            // One that the game doesn't have any more is gone already.
            let _ = quasar_reflect::reflect_remove(world, id, name);
        }
        for child in record.children {
            self.place_below(world, child, Some(id), all);
        }
        id
    }

    fn problem(&mut self, problem: String) {
        if !self.problems.contains(&problem) {
            eprintln!("saves: {problem}");
            self.problems.push(problem);
        }
    }

    /// Hangs an entity on what its record says.
    pub fn hang(&mut self, world: &mut World, entity: Entity, on: &Above) {
        let parent = match on {
            Above::Id(id) => world.resource::<Uuids>().get(*id),
            Above::Node(node) => self.nodes.get(node).copied().or_else(|| {
                let mut nodes =
                    world.query_filtered::<(Entity, &OfScene, &SceneId), Allow<Resting>>();
                let mut nodes = nodes.iter(world);
                let it = nodes.find(|(_, s, n)| *s.0 == *node.scene && n.0 == node.node);
                it.map(|(e, ..)| e)
            }),
            Above::Level(name) => first_called(world, name),
        };
        match parent {
            Some(parent) if parent != entity => {
                world.entity_mut(entity).insert(ChildOf(parent));
            }
            _ => {
                world.entity_mut(entity).remove::<ChildOf>();
                self.problem(format!("what an entity hangs on is gone: {on:?}"));
            }
        }
    }

    /// Takes away the nodes that were to be saved and had no record: they
    /// were gone. `had` are the nodes there were when the game was saved;
    /// others are new in the scene, and stay.
    pub fn finish(self, world: &mut World, had: Option<&PersistentNodes>) {
        let is_new = |world: &World, entity: Entity| {
            let (Some(had), Some(node)) = (had, node_of(world, entity)) else {
                return false;
            };
            !had.get(&node.scene).is_some_and(|n| n.contains(&node.node))
        };
        let mut saved = world.query_filtered::<Entity, (With<Persistent>, With<SceneId>)>();
        let mut left: Vec<Entity> = saved.iter(world).collect();
        left.sort_by_key(|e| e.index());
        let mut gone = Vec::new();
        while let Some(entity) = left.pop() {
            if self.used.contains(&entity) {
                left.extend(world.get::<Children>(entity).into_iter().flatten());
            } else if !is_new(world, entity)
                && world.get::<Level>(entity).is_none()
                && world.get::<EachPlayer>(entity).is_none()
            {
                gone.push(entity);
            }
        }
        for entity in gone {
            if let Ok(entity) = world.get_entity_mut(entity) {
                entity.despawn();
            }
        }
    }
}
