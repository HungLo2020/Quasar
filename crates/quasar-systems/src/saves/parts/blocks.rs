//! What was built in block worlds.
use super::{by_name, keep_files, name_in_save};
use crate::saves::format::{Folder, Format};
use crate::saves::write::NewFile;
use crate::saves::{Saves, names};
use crate::saves::{Sleepers, grids};
use quasar_components::Resting;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use std::collections::{BTreeMap, BTreeSet};

/// What was built in a part of a block world.
pub(in crate::saves) type Built = quasar_voxel_world::live::VoxelChanges;

pub(in crate::saves) fn read_built(
    format: &Format,
    folder: &Folder,
    name: &str,
) -> Result<Built, String> {
    let (part, bytes) = format.bytes(folder, name)?;
    let built = format.0.read_blocks(&part, bytes);
    built.map_err(|e| format!("{}: {e}", format.0.file(&part)))
}

/// Notes the blocks that were changed. Returns the block worlds and which
/// parts of them are written.
pub(in crate::saves) fn save_blocks(
    world: &mut World,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
    use crate::voxel::Voxels;
    use grids::region_of;
    let mut worlds = BTreeMap::new();
    let mut waiting =
        world.query_filtered::<Entity, (With<crate::voxel::RestoredBlocks>, Allow<Resting>)>();
    let waiting: Vec<Entity> = waiting.iter(world).collect();
    for entity in &waiting {
        if let Some(name) = name_in_save(world, *entity) {
            keep_files(world, &format!("blocks/{name}/"), same);
            worlds.insert(name, BTreeSet::new());
        }
    }
    let mut all = world.query_filtered::<Entity, (With<Voxels>, Allow<Resting>)>();
    let all: Vec<Entity> = all.iter(world).filter(|e| !waiting.contains(e)).collect();
    for entity in all {
        let Some(name) = name_in_save(world, entity) else {
            continue;
        };
        // The game saves it itself, or not at all.
        if grids::is_apart(world, entity) {
            continue;
        }
        let mut voxels = world.get_mut::<Voxels>(entity).expect("just found");
        let edited = voxels.take_edited();
        let mut saves = world.resource_mut::<Saves>();
        let mut regions = saves.built.remove(&name).unwrap_or_default();
        regions.extend(edited.into_iter().map(region_of));
        let base = saves.base.as_ref().map(|(_, files)| files);
        let is_new = base.is_none();
        let folder = format!("blocks/{name}/");
        for file in base.into_iter().flatten() {
            if file.starts_with(&folder) {
                same.insert(file.clone());
            }
        }
        let voxels = world.get::<Voxels>(entity).expect("just found");
        if is_new {
            regions.extend(voxels.volume().edited_chunks().into_iter().map(region_of));
        }
        let part = |region| voxels.snapshot(|chunk| region_of(chunk) == region);
        grids::write(&name, &regions, part, files, same);
        worlds.insert(name, regions);
    }
    worlds
}

/// Notes the blocks of what sleeps. Returns which parts are written.
pub(in crate::saves) fn save_sleeping(
    world: &mut World,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
    let mut built = std::mem::take(&mut world.resource_mut::<Saves>().built);
    let sleepers = world.resource::<Sleepers>();
    let last = world.resource::<Saves>().base.as_ref();
    let from = sleepers.base.as_ref().map(|b| (b, sleepers.format()));
    let written = sleepers.grids.save(
        |name| built.remove(name).unwrap_or_default(),
        last.map(|(_, files)| files),
        from,
        files,
        same,
    );
    world.resource_mut::<Saves>().built = built;
    written
}

pub(in crate::saves) fn restore_blocks(
    world: &mut World,
    blocks: BTreeMap<String, Vec<Built>>,
    problems: &mut Vec<String>,
) {
    use crate::voxel::{RestoredBlocks, VoxelWorld, begin_with};
    let entities = by_name::<VoxelWorld>(world);
    for (name, changes) in blocks {
        let Some(entity) = entities.get(&name).copied() else {
            // A world that nobody changed is no loss.
            if !changes.is_empty() {
                problems.push(names::homeless("blocks", &name));
            }
            continue;
        };
        // A body never is without its blocks.
        if world.get::<VoxelWorld>(entity).is_some_and(|w| w.whole) {
            match begin_with(world, entity, &changes) {
                Ok(()) => continue,
                Err(e) => problems.push(e),
            }
        }
        world.entity_mut(entity).insert(RestoredBlocks(changes));
    }
}
