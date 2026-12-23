//! Changed ground and plants.
use super::{by_name, keep_files, name_in_save};
use crate::saves::write::{Content, NewFile};
use crate::saves::{Saves, names};
use quasar_components::Resting;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use std::collections::{BTreeMap, BTreeSet};

/// The changes to a land, and those to its plants.
pub(in crate::saves) type SavedLand = (quasar_terrain::Changes, Option<quasar_terrain::Plants>);

/// The changed ground and plants of a landscape.
pub(in crate::saves) type SavedLands = crate::terrain::RestoredLand;

pub(in crate::saves) fn read_land(
    land: &mut SavedLands,
    text: &str,
    is_ground: bool,
) -> Result<(), String> {
    let list = match is_ground {
        true => &mut land.land,
        false => &mut land.plants,
    };
    list.push(quasar_terrain::Squares::from_json(text).map_err(|e| e.to_string())?);
    Ok(())
}

/// Notes the ground and the plants that were changed while playing.
pub(in crate::saves) fn save_lands(
    world: &mut World,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) {
    use crate::foliage::TerrainPlants;
    use crate::terrain::{RestoredLand, TerrainLand};
    use quasar_components::Terrain;
    use quasar_terrain::Squares;
    /// Squares along the sides of a part that has a file.
    const PART: i32 = 8;
    type Place = (i32, i32);
    /// The squares of each part, and whether one is not as it was.
    fn parts(
        squares: &BTreeSet<Place>,
        is_new: impl Fn(Place) -> bool,
    ) -> BTreeMap<Place, (bool, Vec<Place>)> {
        let mut parts: BTreeMap<Place, (bool, Vec<Place>)> = BTreeMap::new();
        for at in squares {
            let part = parts.entry((at.0.div_euclid(PART), at.1.div_euclid(PART)));
            let (new, all) = part.or_default();
            *new |= is_new(*at);
            all.push(*at);
        }
        parts
    }
    fn write(all: &[Place], one: impl Fn(Place) -> Option<String>) -> Result<String, String> {
        let mut squares = Squares::default();
        for at in all {
            if let Some(text) = one(*at) {
                let square = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                squares.set(*at, Some(square));
            }
        }
        Ok(squares.to_json())
    }
    let mut all = world.query_filtered::<(Entity, &Terrain), Allow<Resting>>();
    // Those with a folder of their own save themselves.
    let all = all.iter(world).filter(|(_, t)| t.saves.is_empty());
    let all: Vec<Entity> = all.map(|(e, _)| e).collect();
    let old = std::mem::take(&mut world.resource_mut::<Saves>().lands);
    let mut lands = BTreeMap::new();
    for entity in all {
        let Some(name) = name_in_save(world, entity) else {
            continue;
        };
        let land = world.get::<TerrainLand>(entity);
        let Some(land) = land.filter(|_| world.get::<RestoredLand>(entity).is_none()) else {
            keep_files(world, &format!("land/{name}/"), same);
            keep_files(world, &format!("plants/{name}/"), same);
            continue;
        };
        let old = old.get(&name);
        let mut note = |file: String, is_new: bool, content: Content| {
            if is_new {
                files.push((file, content));
            } else {
                same.insert(file);
            }
        };
        let changes = land.changes().clone();
        let is_new = |at| old.is_none_or(|(old, _)| !old.is_same(&changes, at));
        for ((x, z), (new, all)) in parts(land.unsaved(), is_new) {
            let (changes, grounds) = (changes.clone(), land.shared_grounds());
            let content = move || write(&all, |at| changes.to_json(at, &grounds));
            note(
                format!("land/{name}/{x}.{z}.json"),
                new,
                Content::text(content),
            );
        }
        let plants = world.get::<TerrainPlants>(entity);
        let plants = plants.filter(|p| !p.saves_itself());
        if let Some(plants) = plants {
            let old = old.and_then(|(_, plants)| plants.as_ref());
            let is_new = |at| old.is_none_or(|old| !old.is_same(plants, at));
            for ((x, z), (new, all)) in parts(plants.unsaved(), is_new) {
                let of = (**plants).clone();
                let content = move || write(&all, |at| of.to_json(at));
                note(
                    format!("plants/{name}/{x}.{z}.json"),
                    new,
                    Content::text(content),
                );
            }
        }
        lands.insert(name, (changes, plants.map(|p| (**p).clone())));
    }
    world.resource_mut::<Saves>().lands = lands;
}

pub(in crate::saves) fn restore_lands(
    world: &mut World,
    lands: BTreeMap<String, SavedLands>,
    problems: &mut Vec<String>,
) {
    let entities = by_name::<quasar_components::Terrain>(world);
    for (name, land) in lands {
        match entities.get(&name) {
            Some(entity) => {
                world.entity_mut(*entity).insert(land);
            }
            None => problems.push(names::homeless("ground and plants", &name)),
        }
    }
}
