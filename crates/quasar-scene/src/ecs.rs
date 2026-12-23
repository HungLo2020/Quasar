//! Instantiating scenes into a `quasar-ecs` world and capturing them back.
//!
//! Component names are resolved through `quasar-reflect`'s
//! [`TypeRegistry`]: a scene can only carry components the game registered.
//! Each spawned entity gets a [`SceneId`] with its flattened path, its
//! [`Name`], and a `ChildOf` link to its parent.

use crate::{FlatNode, Node, Problem, Scene, SceneError};
use quasar_ecs::prelude::*;
use quasar_reflect::{TypeRegistry, reflect_entity, reflect_set};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The authoring path of a spawned scene node (a component).
#[derive(Component, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SceneId(pub String);

/// The entities of one spawned scene, by authoring path (sorted).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpawnedScene {
    /// Path to entity.
    pub entities: BTreeMap<String, Entity>,
}

/// The fields of the components of `nodes` that the registered types don't
/// know. They are ignored, so most are a spelling mistake. Not an error:
/// scenes from an older version of a game may have some.
pub fn unknown_fields(types: &TypeRegistry, nodes: &[FlatNode]) -> Vec<Problem> {
    let mut found = Vec::new();
    for node in nodes {
        for (name, value) in &node.components {
            let fields = types.get(name).map(|known| known.unknown_fields(value));
            for field in fields.unwrap_or_default() {
                found.push(Problem::UnknownField {
                    node: node.path.clone(),
                    field: format!("{name}.{field}"),
                });
            }
        }
    }
    found
}

/// Spawns flattened nodes, parents first. Fails without spawning anything
/// if a component is not registered.
pub fn spawn(world: &mut World, nodes: &[FlatNode]) -> Result<SpawnedScene, SceneError> {
    let registry = world
        .get_resource::<TypeRegistry>()
        .cloned()
        .unwrap_or_default();
    let problems: Vec<Problem> = nodes
        .iter()
        .flat_map(|n| {
            n.components
                .keys()
                .filter(|name| registry.get(name).is_none())
                .map(|name| Problem::UnknownComponent {
                    node: n.path.clone(),
                    name: name.clone(),
                })
        })
        .collect();
    if !problems.is_empty() {
        return Err(SceneError::Invalid(problems));
    }
    let mut spawned = SpawnedScene::default();
    for node in nodes {
        let mut e = world.spawn(SceneId(node.path.clone()));
        if !node.name.is_empty() {
            e.insert(Name::new(node.name.clone()));
        }
        let entity = e.id();
        if let Some(parent) = node.parent.as_ref().and_then(|p| spawned.entities.get(p)) {
            world.entity_mut(entity).insert(ChildOf(*parent));
        }
        for (name, value) in &node.components {
            reflect_set(world, entity, name, value.clone())
                .map_err(|e| SceneError::Corrupt(format!("{}: {name}: {e}", node.path)))?;
        }
        spawned.entities.insert(node.path.clone(), entity);
    }
    Ok(spawned)
}

/// Loads, validates, flattens and spawns a scene.
pub fn instantiate(
    world: &mut World,
    scene: &Scene,
    assets: &dyn crate::AssetResolver,
) -> Result<SpawnedScene, SceneError> {
    let nodes = scene.flatten(assets)?;
    spawn(world, &nodes)
}

/// Every entity with a [`SceneId`], in order of the paths, with the node ID
/// it has in a captured scene.
pub(crate) fn node_ids(world: &mut World) -> Vec<(String, Entity, String)> {
    let mut q = world.query::<(&SceneId, Entity)>();
    let mut rows: Vec<_> = q.iter(world).map(|(id, e)| (id.0.clone(), e)).collect();
    rows.sort();
    let mut taken = BTreeSet::new();
    rows.into_iter()
        .map(|(path, entity)| {
            let mut id = path.replace('/', "~");
            while !taken.insert(id.clone()) {
                id.push('~');
            }
            (path, entity, id)
        })
        .collect()
}

/// Captures every entity with a [`SceneId`] into a flat scene (prefabs are
/// already expanded). Node IDs are the paths with `/` written as `~`, and
/// one more `~` at the end where another node has that ID.
/// Components are the registered ones; `Name` becomes the node name.
pub fn capture(world: &mut World, name: &str) -> Scene {
    let rows = node_ids(world);
    let ids: BTreeMap<Entity, &str> = rows.iter().map(|r| (r.1, r.2.as_str())).collect();
    let mut scene = Scene::new(name);
    for (_, entity, id) in &rows {
        let entity = *entity;
        let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
        let name = world.get::<Name>(entity);
        let mut components = reflect_entity(world, entity);
        components.remove("Name");
        components.remove("SceneId");
        scene.nodes.push(Node {
            id: id.clone(),
            parent: parent.and_then(|p| ids.get(&p)).map(|p| (*p).to_owned()),
            name: name.map(|n| n.as_str().to_owned()).unwrap_or_default(),
            components,
            ..Node::default()
        });
    }
    scene
}
