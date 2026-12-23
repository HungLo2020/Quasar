//! The changed tiles of maps.
use super::{by_name, keep_files, name_in_save};
use crate::saves::write::{Content, NewFile};
use crate::saves::{Saves, names};
use quasar_components::Resting;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use std::collections::{BTreeMap, BTreeSet};

/// The changes of a map, and the texts of the parts of a big tile world.
pub(in crate::saves) type SavedTiles = (Option<crate::tilemap::GridChanges>, Vec<String>);

/// Adds the file with a whole map, or with a part of one.
pub(in crate::saves) fn read_tiles(
    tiles: &mut SavedTiles,
    text: String,
    is_whole: bool,
) -> serde_json::Result<()> {
    if is_whole {
        tiles.0 = Some(serde_json::from_str(&text)?);
    } else {
        // What it says is for the map, which is not there yet.
        serde_json::from_str::<serde::de::IgnoredAny>(&text)?;
        tiles.1.push(text);
    }
    Ok(())
}

/// A chunk of a tile world and where it is.
type PlacedChunk = ((i32, i32), crate::tilemap::TileChunk);

/// Notes the tiles that were changed.
pub(in crate::saves) fn save_tiles(
    world: &mut World,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) {
    use crate::tilemap::world::{RestoredChunks, write_chunks};
    use crate::tilemap::{RestoredTiles, TileGrid, TileWorldState};
    /// Chunks along the sides of a part of a big world that has a file.
    const PART: i32 = 8;
    let mut waiting = world.query_filtered::<Entity, (
        Or<(With<RestoredTiles>, With<RestoredChunks>)>,
        Allow<Resting>,
    )>();
    let waiting: Vec<Entity> = waiting.iter(world).collect();
    for entity in &waiting {
        if let Some(name) = name_in_save(world, *entity) {
            keep_files(world, &format!("tiles/{name}.json"), same);
            keep_files(world, &format!("tiles/{name}/"), same);
        }
    }
    let mut all = world.query_filtered::<Entity, (With<TileGrid>, Allow<Resting>)>();
    let all: Vec<Entity> = all.iter(world).filter(|e| !waiting.contains(e)).collect();
    let old = std::mem::take(&mut world.resource_mut::<Saves>().tiles);
    let mut tiles = BTreeMap::new();
    for entity in all {
        let Some(name) = name_in_save(world, entity) else {
            continue;
        };
        let mut note = |name: String, now: (u64, u64), content: Content| {
            let file = format!("tiles/{name}.json");
            if old.get(&name) == Some(&now) {
                same.insert(file);
            } else {
                files.push((file, content));
            }
            tiles.insert(name, now);
        };
        let mut both =
            world.query_filtered::<(&mut TileGrid, &mut TileWorldState), Allow<Resting>>();
        if let Ok((mut grid, mut state)) = both.get_mut(world, entity) {
            // Changed are only the notes on what changed.
            let grid = grid.bypass_change_detection();
            let mut parts: BTreeMap<(i32, i32), (u64, Vec<PlacedChunk>)> = BTreeMap::new();
            for (at, (chunk, number)) in state.changed(grid).into_iter().flatten() {
                let part = parts.entry((at.0.div_euclid(PART), at.1.div_euclid(PART)));
                let (newest, chunks) = part.or_default();
                *newest = number.max(*newest);
                chunks.push((at, chunk));
            }
            for ((x, y), (newest, chunks)) in parts {
                let content = move || write_chunks(&chunks);
                note(
                    format!("{name}/{x}.{y}"),
                    (grid.id(), newest),
                    Content::text(content),
                );
            }
            continue;
        }
        let grid = world.get::<TileGrid>(entity).expect("just found");
        if !grid.differs() {
            continue;
        }
        let now = (grid.id(), grid.version() + grid.liquid_version());
        let grid = grid.clone();
        let content = move || {
            let changes = grid.changes();
            if changes.is_empty() {
                return Ok(String::new());
            }
            serde_json::to_string(&changes).map_err(|e| e.to_string())
        };
        note(name, now, Content::text(content));
    }
    world.resource_mut::<Saves>().tiles = tiles;
}

pub(in crate::saves) fn restore_tiles(
    world: &mut World,
    tiles: BTreeMap<String, SavedTiles>,
    problems: &mut Vec<String>,
) {
    use crate::tilemap::{RestoredTiles, TileMap, world::RestoredChunks};
    let entities = by_name::<TileMap>(world);
    for (name, (all, chunks)) in tiles {
        let Some(entity) = entities.get(&name) else {
            problems.push(names::homeless("tiles", &name));
            continue;
        };
        if !chunks.is_empty() {
            world.entity_mut(*entity).insert(RestoredChunks(chunks));
        }
        if let Some(changes) = all {
            world.entity_mut(*entity).insert(RestoredTiles(changes));
        }
    }
}
