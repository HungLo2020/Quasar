//! Entities as text and back.
use super::Upgrades;
use crate::scenes::{Made, OfScene};
use quasar_components::{GlobalTransform, InLevel, Level, Origins, Persistent, Transform};
use quasar_ecs::prelude::*;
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
pub fn write(world: &World, entity: Entity) -> Record {
    let mut record = write_with_children(world, entity);
    record.components.remove("Persistent");
    let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
    let origins = world.get_resource::<Origins>();
    record.origin = origins.map_or(DVec3::ZERO, |o| o.of(level));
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
    let Some(parent) = parent else {
        return record;
    };
    if let Some(level) = world.get::<Level>(parent) {
        record.on = Some(Above::Level(level.name.clone()));
    } else if let Some(node) = node_of(world, parent) {
        record.on = Some(Above::Node(node));
    } else if let Some(id) = world.get::<GameUuid>(parent) {
        record.on = Some(Above::Id(*id));
    } else {
        // Nobody could find that parent again: it goes on where it is.
        let level = level.entity().and_then(|l| world.get::<Level>(l));
        record.on = level.map(|l| Above::Level(l.name.clone()));
        if let Some(at) = world.get::<GlobalTransform>(entity) {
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
    }
    record
}

fn write_with_children(world: &World, entity: Entity) -> Record {
    let mut components = reflect_entity(world, entity);
    for name in SKIPPED {
        components.remove(name);
    }
    let made = world.get::<Made>(entity);
    let without = made.map_or(Vec::new(), |made| {
        let gone = made
            .0
            .iter()
            .filter(|name| !components.contains_key(*name) && !SKIPPED.contains(&name.as_str()));
        gone.cloned().collect()
    });
    let children = world.get::<Children>(entity).into_iter().flatten();
    Record {
        id: world.get::<GameUuid>(entity).copied(),
        version: 0,
        cell: None,
        from: node_of(world, entity),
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
            .map(|c| write_with_children(world, *c))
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

/// The level with that name.
pub fn level_called(world: &mut World, name: &str) -> Option<Entity> {
    let mut levels = world.query::<(Entity, &Level)>();
    let mut levels = levels.iter(world);
    levels.find(|(_, l)| l.name == name).map(|(e, _)| e)
}

/// Puts records into a world.
pub struct Placer<'a> {
    types: TypeRegistry,
    /// The nodes that are there.
    nodes: HashMap<Node, Entity>,
    /// Those that a record was put on.
    used: HashSet<Entity>,
    pub problems: &'a mut Vec<String>,
}

impl<'a> Placer<'a> {
    pub fn new(world: &mut World, problems: &'a mut Vec<String>) -> Self {
        let mut nodes = world.query::<(Entity, &OfScene, &SceneId)>();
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
            types: world.resource::<TypeRegistry>().clone(),
            problems,
        }
    }

    /// Makes the entity of a record, or changes the node that it is.
    pub fn place(&mut self, world: &mut World, record: Record) -> Entity {
        let above = record.on.clone();
        let entity = self.place_below(world, record, None);
        world.entity_mut(entity).insert(Persistent);
        if above.is_none() && world.get::<ChildOf>(entity).is_some() {
            world.entity_mut(entity).remove::<ChildOf>();
        }
        entity
    }

    fn place_below(&mut self, world: &mut World, record: Record, on: Option<Entity>) -> Entity {
        let there = record.from.as_ref().and_then(|n| self.nodes.get(n));
        let mut entity = match there.copied() {
            Some(entity) => world.entity_mut(entity),
            None => world.spawn_empty(),
        };
        let id = entity.id();
        self.used.insert(id);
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
            self.place_below(world, child, Some(id));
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
                let mut nodes = world.query::<(Entity, &OfScene, &SceneId)>();
                let mut nodes = nodes.iter(world);
                let it = nodes.find(|(_, s, n)| *s.0 == *node.scene && n.0 == node.node);
                it.map(|(e, ..)| e)
            }),
            Above::Level(name) => level_called(world, name),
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
    /// were gone.
    pub fn finish(self, world: &mut World) {
        let mut saved = world.query_filtered::<Entity, (With<Persistent>, With<SceneId>)>();
        let mut left: Vec<Entity> = saved.iter(world).collect();
        left.sort_by_key(|e| e.index());
        let mut gone = Vec::new();
        while let Some(entity) = left.pop() {
            if self.used.contains(&entity) {
                left.extend(world.get::<Children>(entity).into_iter().flatten());
            } else if world.get::<Level>(entity).is_none() {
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
