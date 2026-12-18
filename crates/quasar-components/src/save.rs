//! Save and load of registered components.
//!
//! Persistent entities are saved as their registered components (see
//! `quasar-reflect`), keyed by a stable game ID ([`NetworkId`] or
//! [`GameUuid`]) rather than the ECS handle, in a stable order. Loading
//! spawns them back; games convert [`SavedEntity`] to their own file format
//! (NBT, savegame blocks) with a codec.

use quasar_ecs::prelude::*;
use quasar_reflect::{ReflectError, reflect_entity, reflect_set};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Marks an entity that is saved with the world.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Persistent;

/// One saved entity: its registered components by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedEntity {
    /// Registered components (including its ID component).
    pub components: BTreeMap<String, Value>,
}

/// Saves every [`Persistent`] entity, ordered by game UUID, then network ID,
/// then spawn order. Components named in `skip` are left out.
pub fn save_entities(world: &mut World, skip: &[&str]) -> Vec<SavedEntity> {
    let mut q =
        world.query_filtered::<(Entity, Option<&GameUuid>, Option<&NetworkId>), With<Persistent>>();
    let mut rows: Vec<(Option<GameUuid>, Option<NetworkId>, Entity)> = q
        .iter(world)
        .map(|(e, u, n)| (u.copied(), n.copied(), e))
        .collect();
    rows.sort_by_key(|(u, n, e)| (u.map(|u| u.0), n.map(|n| n.0), e.to_bits()));
    rows.into_iter()
        .map(|(_, _, e)| {
            let mut components = reflect_entity(world, e);
            for name in skip {
                components.remove(*name);
            }
            SavedEntity { components }
        })
        .collect()
}

/// Spawns saved entities in order (each also gets [`Persistent`]). Stops at
/// the first component that does not load.
pub fn load_entities(
    world: &mut World,
    saved: &[SavedEntity],
) -> Result<Vec<Entity>, ReflectError> {
    let mut out = Vec::with_capacity(saved.len());
    for s in saved {
        let e = world.spawn(Persistent).id();
        for (name, value) in &s.components {
            reflect_set(world, e, name, value.clone())?;
        }
        out.push(e);
    }
    Ok(out)
}
