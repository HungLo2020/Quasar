//! Reading a save, and putting everything in it back.
use super::format::Folder;
use super::parts::blocks::{Built, read_built, restore_blocks};
use super::parts::lands::{SavedLands, read_land, restore_lands};
use super::parts::tiles::{SavedTiles, read_tiles, restore_tiles};
use super::record::{Above, Placer};
use super::sleep::{Region, Sleepers};
use super::{
    GameLoaded, Saved, Saves, Setup, Slots, Upgrades, WorldFile, failed, in_background, names, wait,
};
use crate::scenes::{self, Scenes};
use quasar_components::level::first_called;
use quasar_components::position::{catch_up, set_origin};
use quasar_components::{InLevel, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_jobs::JobHandle;
use quasar_reflect::reflect_set_resource;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

pub(super) struct Loading {
    pub(super) slot: String,
    pub(super) stage: LoadStage,
}

pub(super) enum LoadStage {
    Reading(JobHandle<Result<Found, String>>),
    /// Its scenes are on their way, asked for with that number.
    Scenes(Box<Found>, u64),
    /// All is there, but the scenes may still wait for something.
    Settling(GameLoaded),
}

/// A save that was read.
pub(super) struct Found {
    saved: Saved,
    folder: Folder,
    /// Its files, by the names that Quasar has for them.
    files: BTreeSet<String>,
    is_older: bool,
    data: WorldFile,
    blocks: BTreeMap<String, Vec<Built>>,
    tiles: BTreeMap<String, SavedTiles>,
    lands: BTreeMap<String, SavedLands>,
}

/// Reads a save, or the one before if the newest is damaged.
pub(super) fn read(
    slots: &Slots,
    slot: &str,
    copy: Option<u32>,
    setup: &Setup,
) -> Result<Found, String> {
    let copies = slots.copies(slot).map_err(|e| e.to_string())?;
    let newest = copies.first().map(|c| c.copy);
    let damaged = slots.is_damaged(slot).unwrap_or(false);
    let what = match damaged {
        true => "the save is damaged",
        false => "there is no save",
    };
    let mut problem = format!("{what} in \"{slot}\"");
    for saved in copies {
        if copy.is_some_and(|c| c != saved.copy) {
            continue;
        }
        // In place there is only one.
        let in_place = saved.copy == 0;
        let is_older = copy.is_none() && !in_place && (newest != Some(saved.copy) || damaged);
        match read_copy(saved, is_older, setup) {
            Ok(found) => return Ok(found),
            Err(Wrong::Newer(e)) => return Err(e),
            Err(Wrong::Damaged(e)) => {
                eprintln!("saves: {slot}: {e}");
                problem = e;
            }
        }
    }
    Err(problem)
}

/// Why a copy can't be loaded.
enum Wrong {
    /// Perhaps the one before it can.
    Damaged(String),
    /// An older copy may work, but what was played since would be lost
    /// without a word: that is for the player to choose, by its number.
    Newer(String),
}

impl From<String> for Wrong {
    fn from(problem: String) -> Self {
        Self::Damaged(problem)
    }
}

fn read_copy(saved: Saved, is_older: bool, setup: &Setup) -> Result<Found, Wrong> {
    let Setup {
        upgrades, format, ..
    } = setup;
    let (folder, files) = format.open(saved.path.clone(), saved.info.files.keys());
    let read = |name: &str| format.text(&folder, name);
    let text = read("world.json")?;
    let mut data: WorldFile =
        serde_json::from_str(&text).map_err(|e| format!("world.json: {e}"))?;
    if data.version > upgrades.version {
        return Err(Wrong::Newer(format!(
            "it was saved by a newer version of the game ({}, this is {})",
            data.version, upgrades.version
        )));
    }
    Upgrades::run(&upgrades.resources, data.version, &mut data.resources);
    data.entities.iter_mut().for_each(|r| r.upgrade(upgrades));
    #[cfg(feature = "multiplayer")]
    data.players.each_record(|r| r.upgrade(upgrades));
    let mut blocks: BTreeMap<String, Vec<Built>> = BTreeMap::new();
    for world in &mut data.block_worlds {
        *world = names::renamed(world);
        blocks.insert(world.clone(), Vec::new());
    }
    let mut tiles: BTreeMap<String, SavedTiles> = BTreeMap::new();
    let mut lands: BTreeMap<String, SavedLands> = BTreeMap::new();
    for file in &files {
        let mut parts = file.split('/');
        match (parts.next(), parts.next()) {
            (Some("blocks"), Some(world)) => {
                // The others are read when they wake up.
                let Some(built) = blocks.get_mut(world) else {
                    continue;
                };
                built.push(read_built(format, &folder, file)?);
            }
            (Some("tiles"), Some(map)) => {
                let whole = parts.next().is_none();
                let map = map.trim_end_matches(".json").to_owned();
                let read = read_tiles(tiles.entry(map).or_default(), read(file)?, whole);
                read.map_err(|e| format!("{file}: {e}"))?;
            }
            (Some(what @ ("land" | "plants")), Some(terrain)) => {
                let land = lands.entry(terrain.to_owned()).or_default();
                let read = read_land(land, &read(file)?, what == "land");
                read.map_err(|e| format!("{file}: {e}"))?;
            }
            _ => {}
        }
    }
    Ok(Found {
        saved,
        folder,
        files,
        is_older,
        data,
        blocks,
        tiles,
        lands,
    })
}

/// Goes on with a saved game that is on its way. Also called when scenes
/// have just appeared, so that nobody sees them as they are in their files.
pub(crate) fn go_on_loading(world: &mut World) {
    let Some(loading) = world.resource_mut::<Saves>().loading.take() else {
        return;
    };
    let Loading { slot, stage } = loading;
    let stage = match stage {
        LoadStage::Reading(job) => {
            let found = if in_background(world) {
                match job.try_take() {
                    None => {
                        let stage = LoadStage::Reading(job);
                        world.resource_mut::<Saves>().loading = Some(Loading { slot, stage });
                        return;
                    }
                    Some(found) => found.unwrap_or_else(|e| Err(e.message().to_owned())),
                }
            } else {
                wait(world, &job)
            };
            match found {
                Err(e) => return failed(world, slot, e),
                Ok(found) if found.data.scenes.is_empty() => {
                    if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
                        scenes.forget_all();
                    }
                    scenes::clear(world, None, true);
                    LoadStage::Settling(put_back(world, found))
                }
                Ok(found) => {
                    let Some(mut scenes) = world.get_resource_mut::<Scenes>() else {
                        let problem = "it has scenes, and the game has no ScenesPlugin";
                        return failed(world, slot, problem.into());
                    };
                    let load = scenes.reopen(&found.data.scenes);
                    LoadStage::Scenes(Box::new(found), load)
                }
            }
        }
        LoadStage::Scenes(found, load) => {
            let scenes = world.resource::<Scenes>();
            if scenes.is_reopened(load) {
                LoadStage::Settling(put_back(world, *found))
            } else if scenes.is_reopening(load) {
                LoadStage::Scenes(found, load)
            } else {
                return failed(world, slot, "its scenes could not be opened".into());
            }
        }
        LoadStage::Settling(loaded) => {
            if world
                .get_resource::<Scenes>()
                .is_some_and(Scenes::is_loading)
            {
                LoadStage::Settling(loaded)
            } else {
                world.write_message(loaded);
                return;
            }
        }
    };
    world.resource_mut::<Saves>().loading = Some(Loading { slot, stage });
}

/// Puts everything of a save in its place. The scenes are there.
fn put_back(world: &mut World, found: Found) -> GameLoaded {
    let Found {
        saved,
        folder,
        files,
        is_older,
        data,
        blocks,
        tiles,
        lands,
    } = found;
    let mut problems = Vec::new();
    let picture = saved.picture().and_then(|p| std::fs::read(p).ok());
    let mut sleepers = world.resource_mut::<Sleepers>();
    sleepers.start(
        folder.clone(),
        files.iter().filter_map(|f| Region::from_file(f)),
    );
    sleepers.widest = data.widest;
    #[cfg(feature = "voxel")]
    sleepers.grids.start(&files, &data.block_worlds);
    let mut saves = world.resource_mut::<Saves>();
    saves.forget();
    #[cfg(feature = "multiplayer")]
    {
        saves.game += 1;
    }
    saves.is_over = false;
    saves.slot = Some(saved.slot.clone());
    saves.name = saved.info.name;
    saves.details = saved.info.details;
    saves.picture = picture;
    saves.played = Duration::try_from_secs_f64(saved.info.played).unwrap_or_default();
    saves.since_save = Duration::ZERO;
    saves.base = Some((folder, files));

    #[cfg(feature = "multiplayer")]
    crate::multiplayer::remember(world, data.players);
    world.resource_mut::<Uuids>().skip_to(data.last_id);
    for (name, value) in data.resources {
        if let Err(e) = reflect_set_resource(world, &name, value) {
            eprintln!("saves: {name}: {e}");
            problems.push(format!("{name}: {e}"));
        }
    }
    let mut placer = Placer::new(world, &mut problems);
    let mut hanging = Vec::new();
    // Every level counts from where it did before things are put in it, so
    // that all their numbers are good as they are.
    let (levels, others): (Vec<_>, Vec<_>) = data
        .entities
        .into_iter()
        .partition(|r| r.components.contains_key("Level"));
    let mut counted = BTreeSet::new();
    if let Some(r) = levels.iter().chain(&others).find(|r| r.on.is_none()) {
        set_origin(world, InLevel::MAIN, r.origin);
    }
    for record in levels.into_iter().chain(others) {
        if let Some(Above::Level(name)) = &record.on
            && !counted.contains(name)
            && let Some(level) = first_called(world, name)
        {
            counted.insert(name.clone());
            set_origin(world, InLevel::new(level), record.origin);
        }
        let (on, origin) = (record.on.clone(), record.origin);
        let entity = placer.place(world, record);
        hanging.push((entity, on, origin));
    }
    for (entity, on, origin) in hanging {
        if let Some(on) = on {
            placer.hang(world, entity, &on);
        }
        catch_up(world, entity, origin);
    }
    placer.finish(world, data.nodes.as_ref());
    propagate_transforms(world);
    // Until `sleep_and_wake` had a look.
    if let Some(mut scenes) = world.get_resource_mut::<Scenes>()
        && scenes.is_settling()
    {
        scenes.wait_for("things", 0, 1);
    }
    restore_blocks(world, blocks, &mut problems);
    restore_tiles(world, tiles, &mut problems);
    restore_lands(world, lands, &mut problems);
    GameLoaded {
        slot: saved.slot,
        is_older,
        problems,
    }
}
