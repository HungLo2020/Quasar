//! Writing a save.
use super::format::{Folder, Format};
#[cfg(feature = "voxel")]
use super::grids;
use super::parts::blocks::save_blocks;
#[cfg(feature = "voxel")]
use super::parts::blocks::{Built, save_sleeping};
use super::parts::lands::save_lands;
use super::parts::tiles::save_tiles;
use super::record::{self, Components, Record};
use super::sleep::{self, Region, Sleepers};
use super::{
    GameSaved, PICTURE, SaveFormat, SaveInfo, SavePart, Saves, Setup, Slots, WorldFile, failed,
    forget_files, give_ids, in_background, wait,
};
use crate::scenes::Scenes;
use quasar_components::{GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_jobs::JobHandle;
use quasar_reflect::reflect_resource;
use quasar_runtime::EngineJobs;
use quasar_storage::slots::NewCopy;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

pub(super) struct Writing {
    pub(super) slot: String,
    pub(super) auto: bool,
    /// The world it is of is gone: another one was opened, or another game.
    pub(super) is_past: bool,
    /// Scenes of it that were closed since.
    pub(super) closed: Vec<String>,
    /// What has to be written again if this fails.
    pub(super) things: BTreeSet<Region>,
    pub(super) built: BTreeMap<String, BTreeSet<[i32; 2]>>,
    pub(super) job: JobHandle<Result<Done, String>>,
}

pub(super) struct Done {
    path: PathBuf,
    files: BTreeSet<String>,
    /// Regions whose file could not be read, and is that of the save before.
    unread: BTreeSet<Region>,
    problems: Vec<String>,
}

/// A file of a save: the name that Quasar has for it, and its content.
pub(super) type NewFile = (String, Content);

/// What makes the content of a file, when it is written.
pub(super) enum Content {
    Text(Box<dyn FnOnce() -> Result<String, String> + Send>),
    #[cfg(feature = "voxel")]
    Blocks(quasar_voxel_world::live::VoxelSnapshot),
    /// From the files of another save.
    #[cfg(feature = "voxel")]
    Copied(Box<dyn FnOnce() -> Result<Built, String> + Send>),
}

impl Content {
    pub(super) fn text(make: impl FnOnce() -> Result<String, String> + Send + 'static) -> Self {
        Self::Text(Box::new(make))
    }

    /// Nothing if there is nothing to write.
    fn bytes(self, part: &SavePart, format: &dyn SaveFormat) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Text(make) => {
                let text = make()?;
                let has = !text.is_empty();
                has.then(|| format.write(part, text)).transpose()
            }
            #[cfg(feature = "voxel")]
            Self::Blocks(snapshot) => {
                let changes = snapshot.changes();
                let has = !changes.is_empty();
                has.then(|| format.write_blocks(part, &changes)).transpose()
            }
            #[cfg(feature = "voxel")]
            Self::Copied(read) => format.write_blocks(part, &read()?).map(Some),
        }
    }
}

/// The file of a region, when it is written.
struct RegionFile {
    region: Region,
    /// What sleeps there and is in memory, one on each line.
    asleep: String,
    /// The file of the last save with the rest, which was not read yet.
    old: Option<Folder>,
    awake: Vec<Record>,
}

/// A save with all that goes into it.
struct NewSave {
    slots: Slots,
    slot: String,
    info: SaveInfo,
    copies: usize,
    format: Format,
    picture: Option<Vec<u8>>,
    /// The last save.
    base: Option<Folder>,
    /// Files of it that are as they were.
    same: BTreeSet<String>,
    things: Vec<RegionFile>,
    files: Vec<NewFile>,
    world: WorldFile,
}

impl NewSave {
    fn write(mut self) -> Result<Done, String> {
        let wrong = |e: io::Error| e.to_string();
        let base = self.base.as_ref().map(|b| b.path.as_path());
        let mut copy = self.slots.begin(&self.slot, base).map_err(wrong)?;
        let mut done = Done {
            path: PathBuf::new(),
            files: BTreeSet::new(),
            unread: BTreeSet::new(),
            problems: Vec::new(),
        };
        for file in std::mem::take(&mut self.things) {
            self.write_region(&mut copy, file, &mut done)?;
        }
        let world = serde_json::to_string_pretty(&self.world);
        let world = world.map(|t| t + "\n").map_err(|e| e.to_string());
        let world = Content::text(move || world);
        let files = std::mem::take(&mut self.files);
        for (name, content) in files.into_iter().chain([(SavePart::World.file(), world)]) {
            let (part, file) = self.format.file(&name)?;
            // What is empty needs no file.
            if let Some(bytes) = content.bytes(&part, &*self.format.0)? {
                copy.write(&file, &bytes).map_err(wrong)?;
                done.files.insert(name);
            }
        }
        if let Some(base) = &self.base {
            for name in std::mem::take(&mut self.same) {
                self.take_over(&mut copy, base, &name).map_err(wrong)?;
                done.files.insert(name);
            }
        }
        if let Some(picture) = &self.picture {
            copy.write(PICTURE, picture).map_err(wrong)?;
        }
        done.path = copy.finish(self.info, self.copies).map_err(wrong)?;
        Ok(done)
    }

    /// Takes over a file of the save in `from`, as it is.
    fn take_over(&self, copy: &mut NewCopy, from: &Folder, name: &str) -> io::Result<()> {
        let (_, file) = self.format.file(name).map_err(io::Error::other)?;
        let is_last = self.base.as_ref().is_some_and(|b| b.path == from.path);
        match from.old_name(name) {
            None if is_last => copy.reuse(&file),
            old => copy.write(&file, &std::fs::read(from.path.join(old.unwrap_or(&file)))?),
        }
    }

    fn write_region(
        &mut self,
        copy: &mut NewCopy,
        file: RegionFile,
        done: &mut Done,
    ) -> Result<(), String> {
        let wrong = |e: io::Error| e.to_string();
        let RegionFile {
            region,
            asleep: mut text,
            old,
            awake,
        } = file;
        let name = region.file();
        if let Some(old) = &old {
            match self.format.text(old, &name) {
                Ok(more) => text.push_str(&more),
                Err(e) => {
                    eprintln!("saves: {e}");
                    done.problems.push(e);
                    match self.take_over(copy, old, &name) {
                        // Perhaps it can be read again one day. What is not in
                        // it is saved as if it were nowhere in the world.
                        Ok(()) => {
                            let asleep = text.lines().map(serde_json::from_str::<Record>);
                            let asleep = asleep.collect::<Result<Vec<_>, _>>();
                            let asleep = asleep.map_err(|e| e.to_string())?;
                            for mut record in asleep.into_iter().chain(awake) {
                                self.world.block_worlds.append(&mut record.grids);
                                self.world.entities.push(record);
                            }
                            done.files.insert(name);
                            done.unread.insert(region);
                            return Ok(());
                        }
                        // It is gone.
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(wrong(e)),
                    }
                }
            }
        }
        for record in awake {
            text.push_str(&sleep::to_line(&record));
            text.push('\n');
        }
        let (part, file) = self.format.file(&name)?;
        if let Some(bytes) = Content::text(|| Ok(text)).bytes(&part, &*self.format.0)? {
            copy.write(&file, &bytes).map_err(wrong)?;
            done.files.insert(name);
        }
        Ok(())
    }
}

/// Takes note of everything, and has it written.
pub(super) fn start_saving(world: &mut World, auto: bool) {
    let version = world.resource::<Setup>().upgrades.version;
    let mut files: Vec<NewFile> = Vec::new();
    // Files of the last save that are as they were.
    let mut same: BTreeSet<String> = BTreeSet::new();
    let had = |world: &World, file: &str| {
        let base = &world.resource::<Saves>().base;
        base.as_ref().is_some_and(|(_, files)| files.contains(file))
    };

    // Entities, those of a big world by where they are.
    let roots = sleep::roots(world);
    give_ids(world, roots.iter().copied());
    #[cfg(feature = "voxel")]
    grids::name_grids(world);
    let ground = sleep::Ground::of(world);
    let sleepless = sleep::sleepless(world);
    let mut roots: Vec<(Option<GameUuid>, Entity)> = roots
        .into_iter()
        .map(|e| (world.get::<GameUuid>(e).copied(), e))
        .collect();
    roots.sort_unstable_by_key(|(id, _)| *id);
    let mut entities = Vec::new();
    let mut awake: BTreeMap<Region, Vec<Record>> = BTreeMap::new();
    // Grids that wake up with the ground below them.
    let mut waking: BTreeSet<String> = BTreeSet::new();
    let mut widest = world.resource::<Sleepers>().widest;
    for (entity, mut record) in write_all(world, &roots) {
        record.version = version;
        let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
        let place = world.get::<GlobalTransform>(entity);
        match place.filter(|_| ground.is_big(level) && !sleepless.contains(&entity)) {
            Some(at) => {
                let cell = ground.cell_of(level, at);
                record.cell = Some(cell);
                #[cfg(feature = "voxel")]
                {
                    (record.grids, record.area) = ground.grids(world, entity, level);
                }
                waking.extend(record.grids.iter().cloned());
                if let Some(area) = record.area {
                    widest = widest.max(sleep::reach_of(cell, area));
                }
                let region = Region::of(ground.name(level), cell);
                awake.entry(region).or_default().push(record);
            }
            None => entities.push(record),
        }
    }
    let mut sleepers = world.resource_mut::<Sleepers>();
    let things = sleepers.save(awake.keys().cloned().collect());
    let region_file = |region: &Region| {
        let (asleep, old) = sleepers.lines(region);
        RegionFile {
            region: region.clone(),
            asleep,
            old,
            awake: awake.remove(region).unwrap_or_default(),
        }
    };
    let region_files = things.iter().map(region_file).collect();
    let rest = sleepers.regions().filter(|r| !things.contains(r));
    same.extend(rest.map(Region::file));

    let block_worlds = save_blocks(world, &mut files, &mut same);
    #[cfg(not(feature = "voxel"))]
    let built = block_worlds.clone();
    #[cfg(feature = "voxel")]
    let built = {
        let mut built = block_worlds.clone();
        built.extend(save_sleeping(world, &mut files, &mut same));
        built
    };
    save_tiles(world, &mut files, &mut same);
    save_lands(world, &mut files, &mut same);

    let mut resources = Components::new();
    for name in world.resource::<Setup>().resources.clone() {
        if let Ok(value) = reflect_resource(world, &name) {
            resources.insert(name, value);
        }
    }
    #[cfg(feature = "multiplayer")]
    let players = {
        let mut players = crate::multiplayer::for_save(world);
        players.each_record(|r| r.version = version);
        players
    };
    let scenes = world.get_resource::<Scenes>();
    let data = WorldFile {
        version,
        last_id: world.resource::<Uuids>().last(),
        scenes: scenes.map_or(Vec::new(), Scenes::opened),
        block_worlds: {
            let all = block_worlds.keys().filter(|name| !waking.contains(*name));
            all.cloned().collect()
        },
        widest,
        resources,
        #[cfg(feature = "multiplayer")]
        players,
        entities,
    };

    same.retain(|f| had(world, f));
    let Setup { copies, format, .. } = world.resource::<Setup>().clone();
    let mut saves = world.resource_mut::<Saves>();
    saves.since_save = Duration::ZERO;
    let slot = saves.slot.clone().expect("a game is played");
    let info = SaveInfo {
        version,
        played: saves.played.as_secs_f64(),
        auto,
        details: saves.details.clone(),
        ..SaveInfo::new(&saves.name)
    };
    let new = NewSave {
        slots: saves.slots.clone(),
        slot: slot.clone(),
        info,
        copies,
        format,
        picture: saves.picture.clone(),
        base: saves.base.as_ref().map(|(folder, _)| folder.clone()),
        same,
        things: region_files,
        files,
        world: data,
    };
    let job = world
        .resource::<EngineJobs>()
        .spawn(move |_| Ok::<_, io::Error>(new.write()));
    match job {
        Ok(job) => {
            let writing = Writing {
                slot,
                auto,
                is_past: false,
                closed: Vec::new(),
                things,
                built,
                job,
            };
            if in_background(world) {
                world.resource_mut::<Saves>().writing = Some(writing);
            } else {
                let done = wait(world, &writing.job);
                written(world, writing, done);
            }
        }
        Err(e) => {
            write_again(world, things, built);
            failed(world, slot, e.message().to_owned());
        }
    }
}

/// The records of entities, worked out on all cores.
fn write_all(world: &World, entities: &[(Option<GameUuid>, Entity)]) -> Vec<(Entity, Record)> {
    /// So many are worth another thread.
    const SHARE: usize = 128;
    let write = |part: &[(Option<GameUuid>, Entity)]| -> Vec<(Entity, Record)> {
        let one = |(_, e): &(_, Entity)| (*e, record::write_short(world, *e));
        part.iter().map(one).collect()
    };
    if entities.len() <= SHARE {
        return write(entities);
    }
    let write = &write;
    let parts = world.resource::<EngineJobs>().scope(|scope| {
        for part in entities.chunks(SHARE) {
            scope.spawn(move || write(part));
        }
    });
    match parts {
        Ok(parts) => parts.into_iter().flatten().collect(),
        Err(_) => write(entities),
    }
}

/// What wasn't saved after all has to be, the next time.
fn write_again(
    world: &mut World,
    things: BTreeSet<Region>,
    built: BTreeMap<String, BTreeSet<[i32; 2]>>,
) {
    world.resource_mut::<Sleepers>().changed.extend(things);
    let mut saves = world.resource_mut::<Saves>();
    saves.tiles.clear();
    #[cfg(feature = "terrain")]
    saves.lands.clear();
    for (name, regions) in built {
        saves.built.entry(name).or_default().extend(regions);
    }
}

/// A save is on the disk, or it could not be written.
pub(super) fn written(world: &mut World, writing: Writing, done: Result<Done, String>) {
    let (slot, auto) = (writing.slot, writing.auto);
    match done {
        Ok(mut done) => {
            if !writing.is_past {
                for scene in &writing.closed {
                    forget_files(&mut done.files, scene);
                }
                let folder = Folder::from(done.path);
                let mut sleepers = world.resource_mut::<Sleepers>();
                sleepers.note(done.problems);
                sleepers.saved(folder.clone(), &done.files, done.unread);
                world.resource_mut::<Saves>().base = Some((folder, done.files));
            }
            world.write_message(GameSaved { slot, auto });
        }
        Err(problem) => {
            if !writing.is_past {
                write_again(world, writing.things, writing.built);
            }
            failed(world, slot, problem);
        }
    }
}
