//! The blocks of ships and other whole grids that sleep: here until they are
//! saved, and in the files of the last save after that.
use super::format::{Folder, Format};
use super::parts::blocks::read_built;
use super::parts::name_in_save;
use super::write::{Content, NewFile};
use crate::voxel::{VoxelChanges, VoxelGrids, VoxelWorld, Voxels};
use quasar_components::{Level, Persistent, Resting};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_jobs::JobHandle;
use quasar_math::{DVec3, IVec3};
use quasar_runtime::EngineJobs;
use quasar_voxel_world::live::VoxelSnapshot;
use std::collections::{BTreeMap, BTreeSet};

type Saved = Result<Vec<VoxelChanges>, String>;

enum Blocks {
    /// They fell asleep after that many saves were started, and are not all
    /// in a file.
    Here(VoxelSnapshot, u64),
    /// In these files of the last save.
    There(Vec<String>),
    Reading(Vec<String>, JobHandle<Saved>),
    Read(Vec<String>, Vec<VoxelChanges>),
}

/// The blocks of all grids that sleep, by the names they have in a save.
#[derive(Default)]
pub(in crate::saves) struct SleepingGrids {
    all: BTreeMap<String, Blocks>,
    /// Those that could not be read. They sleep on, and stay in the save.
    damaged: BTreeSet<String>,
}

/// Whether something can wake up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::saves) enum Ready {
    Yes,
    Soon,
    Never,
}

/// The grid whose blocks are in a file.
fn grid_of(file: &str) -> Option<&str> {
    Some(file.strip_prefix("blocks/")?.split_once('/')?.0)
}

/// The file with a chunk.
pub(super) fn region_of(chunk: IVec3) -> [i32; 2] {
    [chunk.x, chunk.z].map(|c| c.div_euclid(16))
}

/// Writes parts of a grid or a world. What was in their files goes.
pub(super) fn write(
    name: &str,
    regions: &BTreeSet<[i32; 2]>,
    snapshot: impl Fn([i32; 2]) -> VoxelSnapshot,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) {
    for region in regions {
        let file = format!("blocks/{name}/{}.{}.json", region[0], region[1]);
        same.remove(&file);
        files.push((file, Content::Blocks(snapshot(*region))));
    }
}

impl SleepingGrids {
    /// All grids sleep that have files but are not among the `awake`.
    pub fn start(&mut self, files: &BTreeSet<String>, awake: &[String]) {
        self.all.clear();
        self.damaged.clear();
        for file in files {
            let Some(name) = grid_of(file).filter(|n| !awake.iter().any(|a| a == n)) else {
                continue;
            };
            let blocks = self.all.entry(name.to_owned());
            let blocks = blocks.or_insert_with(|| Blocks::There(Vec::new()));
            if let Blocks::There(files) = blocks {
                files.push(file.clone());
            }
        }
    }

    pub fn add(&mut self, name: String, blocks: VoxelSnapshot, since: u64) {
        self.damaged.remove(&name);
        self.all.insert(name, Blocks::Here(blocks, since));
    }

    pub fn remove(&mut self, name: &str) {
        self.all.remove(name);
    }

    /// It can't be woken up in this game.
    pub fn is_damaged(&mut self, name: &str) {
        self.damaged.insert(name.to_owned());
    }

    /// Whether the blocks of a grid are in memory. If not, they are read, in
    /// the background or at once.
    pub fn ready(
        &mut self,
        name: &str,
        from: Option<(&Folder, &Format)>,
        jobs: Option<&EngineJobs>,
        problems: &mut Vec<String>,
    ) -> Ready {
        if self.damaged.contains(name) {
            return Ready::Never;
        }
        // One without any blocks has no files.
        let Some(blocks) = self.all.get_mut(name) else {
            return Ready::Yes;
        };
        let mut done = None;
        if let Blocks::There(files) = blocks {
            let Some((base, format)) = from else {
                return Ready::Soon;
            };
            let (base, format, all) = (base.clone(), format.clone(), files.clone());
            let read = move || -> Saved {
                let one = |file: &String| read_built(&format, &base, file);
                all.iter().map(one).collect()
            };
            match jobs {
                None => done = Some((std::mem::take(files), read())),
                Some(jobs) => {
                    // When there are too many jobs, the next tick tries again.
                    if let Ok(job) = jobs.spawn(move |_| Ok::<_, std::io::Error>(read())) {
                        *blocks = Blocks::Reading(std::mem::take(files), job);
                    }
                    return Ready::Soon;
                }
            }
        }
        if let Blocks::Reading(files, job) = blocks {
            let Some(read) = job.try_take() else {
                return Ready::Soon;
            };
            let read = read.unwrap_or_else(|e| Err(e.message().to_owned()));
            done = Some((std::mem::take(files), read));
        }
        match done {
            None => Ready::Yes,
            Some((files, Ok(read))) => {
                *blocks = Blocks::Read(files, read);
                Ready::Yes
            }
            Some((files, Err(e))) => {
                *blocks = Blocks::There(files);
                self.damaged.insert(name.to_owned());
                eprintln!("saves: {e}");
                problems.push(e);
                Ready::Never
            }
        }
    }

    /// The blocks of a grid that is [`Ready`].
    pub fn blocks(&self, name: &str) -> Vec<VoxelChanges> {
        match self.all.get(name) {
            Some(Blocks::Here(blocks, _)) => vec![blocks.changes()],
            Some(Blocks::Read(_, blocks)) => blocks.clone(),
            _ => Vec::new(),
        }
    }

    /// Notes all blocks for a save. `built` has the parts that differ from
    /// the last one, if there is one in this slot.
    pub fn save(
        &self,
        mut built: impl FnMut(&str) -> BTreeSet<[i32; 2]>,
        last: Option<&BTreeSet<String>>,
        from: Option<(&Folder, &Format)>,
        files: &mut Vec<NewFile>,
        same: &mut BTreeSet<String>,
    ) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
        let mut written = BTreeMap::new();
        for (name, blocks) in &self.all {
            match blocks {
                Blocks::Here(blocks, _) => {
                    let mut regions = built(name);
                    match last {
                        None => regions.extend(blocks.chunks().map(region_of)),
                        Some(last) => {
                            let folder = format!("blocks/{name}/");
                            same.extend(last.iter().filter(|f| f.starts_with(&folder)).cloned());
                        }
                    }
                    let part = |region| blocks.part(|chunk| region_of(chunk) == region);
                    write(name, &regions, part, files, same);
                    written.insert(name.clone(), regions);
                }
                Blocks::There(own) | Blocks::Reading(own, _) | Blocks::Read(own, _) => {
                    for file in own {
                        if last.is_some_and(|l| l.contains(file)) {
                            same.insert(file.clone());
                        } else if let Some((base, format)) = from {
                            // The game goes on in another slot.
                            let (base, format) = (base.clone(), format.clone());
                            let name = file.clone();
                            let read = move || read_built(&format, &base, &name);
                            files.push((file.clone(), Content::Copied(Box::new(read))));
                        }
                    }
                }
            }
        }
        written
    }

    /// A save is done that has these files. What slept when it was started
    /// takes no memory any more.
    pub fn saved(&mut self, files: &BTreeSet<String>, saves: u64) {
        for (name, blocks) in &mut self.all {
            if matches!(blocks, Blocks::Here(_, since) if *since < saves) {
                let folder = format!("blocks/{name}/");
                let own = files.iter().filter(|f| f.starts_with(&folder));
                *blocks = Blocks::There(own.cloned().collect());
            }
        }
    }
}

/// The whole grids that are `entity` or below it, with their names in saves.
pub(super) fn grids_in(world: &World, entity: Entity) -> Vec<(Entity, String)> {
    let mut found = Vec::new();
    let mut left = vec![entity];
    while let Some(entity) = left.pop() {
        if world.get::<VoxelWorld>(entity).is_some_and(|w| w.whole)
            && let Some(name) = name_in_save(world, entity)
        {
            found.push((entity, name));
        }
        let children = world.get::<Children>(entity).into_iter().flatten();
        left.extend(children.filter(|c| world.get::<Level>(**c).is_none()));
    }
    found
}

/// Whole grids that are saved as a part of something have a name of their
/// own too.
pub(super) fn name_grids(world: &mut World) {
    let mut all =
        world.query_filtered::<(Entity, &VoxelWorld), (Without<GameUuid>, Allow<Resting>)>();
    let nameless: Vec<Entity> = all
        .iter(world)
        .filter(|(_, w)| w.whole)
        .map(|(e, _)| e)
        .collect();
    let is_saved = |e: &Entity| name_in_save(world, *e).is_none() && is_below_persistent(world, *e);
    let nameless: Vec<Entity> = nameless.into_iter().filter(is_saved).collect();
    super::give_ids(world, nameless.into_iter());
}

fn is_below_persistent(world: &World, entity: Entity) -> bool {
    let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
    std::iter::successors(Some(entity), above).any(|e| world.get::<Persistent>(e).is_some())
}

/// Whether it is a whole grid that is no part of the game's save: it is
/// neither in a scene nor in something that is saved.
pub(super) fn is_apart(world: &World, grid: Entity) -> bool {
    world.get::<VoxelWorld>(grid).is_some_and(|w| w.whole)
        && world.get::<crate::scenes::OfScene>(grid).is_none()
        && !is_below_persistent(world, grid)
}

/// The same for the whole grids in one thing.
pub(super) fn name_grids_in(world: &mut World, thing: Entity) {
    let mut nameless = Vec::new();
    let mut left = vec![thing];
    while let Some(entity) = left.pop() {
        if world.get::<VoxelWorld>(entity).is_some_and(|w| w.whole)
            && name_in_save(world, entity).is_none()
        {
            nameless.push(entity);
        }
        left.extend(world.get::<Children>(entity).into_iter().flatten());
    }
    super::give_ids(world, nameless.into_iter());
}

/// The corners of the box with a grid's blocks, among its cells.
pub(super) fn corners(world: &World, grid: Entity) -> Option<[DVec3; 8]> {
    let known = world.get_resource::<VoxelGrids>();
    let (lo, hi) = known.and_then(|k| k.cells(grid)).or_else(|| {
        let (lo, hi) = world.get::<Voxels>(grid)?.bounds()?;
        Some((lo.as_dvec3(), (hi + 1).as_dvec3()))
    })?;
    Some(std::array::from_fn(|i| {
        let pick = |bit: usize, lo: f64, hi: f64| if i >> bit & 1 == 0 { lo } else { hi };
        DVec3::new(
            pick(0, lo.x, hi.x),
            pick(1, lo.y, hi.y),
            pick(2, lo.z, hi.z),
        )
    }))
}
