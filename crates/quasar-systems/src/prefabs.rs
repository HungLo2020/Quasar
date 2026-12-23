//! Spawning prefabs, the scene files that the editor makes of a node, while
//! the game runs: an enemy, a bullet, a chest.
//!
//! ```
//! # use quasar_assets::AssetFiles;
//! # use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
//! # use quasar_runtime::prelude::*;
//! use quasar_systems::prefabs::SpawnPrefab;
//!
//! #[derive(Component)]
//! struct Level(u32);
//!
//! fn attack(mut commands: Commands) {
//!     commands
//!         .spawn_prefab("prefabs/wolf.scene.json", Transform::from_xyz(4.0, 0.0, -2.0))
//!         .insert(Level(3));
//! }
//! ```
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::{AssetRoot, Transform};
use quasar_ecs::prelude::*;
use quasar_ecs::system::EntityCommands;
use quasar_reflect::TypeRegistry;
use quasar_scene::ecs::{SceneId, unknown_fields};
use quasar_scene::{FlatNode, Scene};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The prefabs that were spawned, so that each file is read once. One that
/// changes is read again.
#[derive(Resource, Default)]
struct Prefabs(AssetCache<Arc<Vec<FlatNode>>>);

/// Spawns prefabs from a system.
pub trait SpawnPrefab {
    /// Spawns the prefab at `path` in the asset folder, and answers with its
    /// entity. What you insert there replaces what the prefab has.
    ///
    /// The entity is the prefab's top node, and `at` counts from where that
    /// is in the file. If the prefab has several top nodes, they are its
    /// children. The nodes have their [`SceneId`] and belong to no scene.
    ///
    /// A prefab that can't be used is printed, and its entity stays empty.
    fn spawn_prefab(&mut self, path: &str, at: Transform) -> EntityCommands<'_>;
}

impl SpawnPrefab for Commands<'_, '_> {
    fn spawn_prefab(&mut self, path: &str, at: Transform) -> EntityCommands<'_> {
        let path = path.to_owned();
        let mut entity = self.spawn(at);
        entity.queue(move |entity: EntityWorldMut| {
            let id = entity.id();
            if let Err(e) = fill(entity.into_world_mut(), id, &path, at) {
                eprintln!("prefab {path}: {e}");
            }
        });
        entity
    }
}

/// [`SpawnPrefab::spawn_prefab`] at once.
pub fn spawn_prefab(world: &mut World, path: &str, at: Transform) -> Result<Entity, String> {
    let entity = world.spawn(at).id();
    match fill(world, entity, path, at) {
        Ok(()) => Ok(entity),
        Err(e) => {
            world.entity_mut(entity).despawn();
            Err(e)
        }
    }
}

fn fill(world: &mut World, entity: Entity, path: &str, at: Transform) -> Result<(), String> {
    let types = world.get_resource_or_init::<TypeRegistry>().clone();
    let files = world.get_resource_or_init::<AssetRoot>().0.clone();
    let read = |files: &AssetFiles, path: &str| {
        let text = files.read_text(path).map_err(|e| e.to_string())?;
        let scene = Scene::from_text(&text).map_err(|e| e.to_string())?;
        let nodes = scene.flatten(files).map_err(|e| e.to_string())?;
        for problem in unknown_fields(&types, &nodes) {
            eprintln!("prefab {path}: {problem}");
        }
        Ok(Arc::new(nodes))
    };
    let mut prefabs = world.get_resource_or_init::<Prefabs>();
    let nodes = prefabs.0.get(&files, path, read).content.clone()?;
    // All of it is there, or nothing.
    let mut parts = Vec::with_capacity(nodes.len());
    for node in nodes.iter() {
        let components = node.components.iter().map(|(name, value)| {
            let ready = types.prepare(name, value.clone());
            ready.map_err(|e| format!("{}: {name}: {e}", node.path))
        });
        parts.push(components.collect::<Result<Vec<_>, _>>()?);
    }
    let single = nodes.iter().filter(|n| n.parent.is_none()).count() == 1;
    let mut made = BTreeMap::new();
    for (node, components) in nodes.iter().zip(parts) {
        let top = node.parent.is_none();
        let id = if top && single {
            entity
        } else {
            let parent = node.parent.as_deref().and_then(|p| made.get(p).copied());
            world.spawn(ChildOf(parent.unwrap_or(entity))).id()
        };
        made.insert(node.path.as_str(), id);
        let mut part = world.entity_mut(id);
        part.insert(SceneId(node.path.clone()));
        if !node.name.is_empty() {
            part.insert(Name::new(node.name.clone()));
        }
        for component in components {
            component.insert(&mut part);
        }
        if id == entity
            && node.components.contains_key("Transform")
            && let Some(mut own) = part.get_mut::<Transform>()
        {
            let place = at.affine() * own.affine();
            let (scale, rotation, translation) = place.to_scale_rotation_translation();
            *own = Transform {
                translation,
                rotation,
                scale,
            };
        }
    }
    Ok(())
}
