//! What belongs to nodes and has files of its own: how each kind is noted for a
//! save, read, and given back.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use super::{Saves, names::file_name};
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use quasar_components::Resting;
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use quasar_ecs::prelude::*;
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use quasar_ecs::query::Allow;
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use std::collections::BTreeSet;

#[cfg(feature = "voxel")]
pub(super) mod blocks;
#[cfg(not(feature = "voxel"))]
pub(super) mod blocks {
    use crate::saves::format::{Folder, Format};
    use crate::saves::write::NewFile;
    use quasar_ecs::prelude::World;
    use std::collections::{BTreeMap, BTreeSet};

    pub(in crate::saves) type Built = ();

    pub(in crate::saves) fn read_built(_: &Format, _: &Folder, _: &str) -> Result<Built, String> {
        Ok(())
    }

    pub(in crate::saves) fn save_blocks(
        _: &mut World,
        _: &mut Vec<NewFile>,
        _: &mut BTreeSet<String>,
    ) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
        BTreeMap::new()
    }

    pub(in crate::saves) fn restore_blocks(
        _: &mut World,
        _: BTreeMap<String, Vec<Built>>,
        _: &mut Vec<String>,
    ) {
    }
}
#[cfg(feature = "terrain")]
pub(super) mod lands;
#[cfg(not(feature = "terrain"))]
pub(super) mod lands {
    use crate::saves::write::NewFile;
    use quasar_ecs::prelude::World;
    use std::collections::{BTreeMap, BTreeSet};

    pub(in crate::saves) type SavedLands = ();

    pub(in crate::saves) fn read_land(_: &mut SavedLands, _: &str, _: bool) -> Result<(), String> {
        Ok(())
    }

    pub(in crate::saves) fn save_lands(
        _: &mut World,
        _: &mut Vec<NewFile>,
        _: &mut BTreeSet<String>,
    ) {
    }

    pub(in crate::saves) fn restore_lands(
        _: &mut World,
        _: BTreeMap<String, SavedLands>,
        _: &mut Vec<String>,
    ) {
    }
}
#[cfg(feature = "tilemap")]
pub(super) mod tiles;
#[cfg(not(feature = "tilemap"))]
pub(super) mod tiles {
    use crate::saves::write::NewFile;
    use quasar_ecs::prelude::World;
    use std::collections::{BTreeMap, BTreeSet};

    pub(in crate::saves) type SavedTiles = ();

    pub(in crate::saves) fn read_tiles(
        _: &mut SavedTiles,
        _: String,
        _: bool,
    ) -> serde_json::Result<()> {
        Ok(())
    }

    pub(in crate::saves) fn save_tiles(
        _: &mut World,
        _: &mut Vec<NewFile>,
        _: &mut BTreeSet<String>,
    ) {
    }

    pub(in crate::saves) fn restore_tiles(
        _: &mut World,
        _: BTreeMap<String, SavedTiles>,
        _: &mut Vec<String>,
    ) {
    }
}

/// The name that a block world or a map has in a save.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
pub(in crate::saves) fn name_in_save(world: &World, entity: Entity) -> Option<String> {
    let of = world.get::<crate::scenes::OfScene>(entity);
    let node = world.get::<quasar_scene::ecs::SceneId>(entity);
    if let (Some(of), Some(node)) = (of, node) {
        let name = [&*of.0, &*node.0].map(file_name).join("~");
        return Some(name);
    }
    let id = world.get::<GameUuid>(entity)?;
    Some(format!("{:x}", id.0))
}

/// Keeps the files of a block world or a map whose changes were loaded, but
/// that has yet to start: nobody was near, or its level rests.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
pub(in crate::saves) fn keep_files(world: &World, start: &str, same: &mut BTreeSet<String>) {
    let base = world.resource::<Saves>().base.as_ref();
    let files = base.into_iter().flat_map(|(_, files)| files);
    same.extend(files.filter(|f| f.starts_with(start)).cloned());
}

/// The entities that have a name in saves, by it.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
pub(in crate::saves) fn by_name<C: Component>(
    world: &mut World,
) -> std::collections::HashMap<String, Entity> {
    let mut all = world.query_filtered::<Entity, (With<C>, Allow<Resting>)>();
    let all: Vec<Entity> = all.iter(world).collect();
    let named = |e| Some((name_in_save(world, e)?, e));
    all.into_iter().filter_map(named).collect()
}
