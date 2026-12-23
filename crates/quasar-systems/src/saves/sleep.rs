//! Things that sleep with their part of the world.
use super::format::{Folder, Format};
#[cfg(feature = "voxel")]
use super::grids::{self, Ready, SleepingGrids};
use super::names;
use super::record::{self, Placer, Record};
use crate::scenes::Scenes;
use quasar_components::level::{level_name, places};
use quasar_components::position::{Origins, catch_up};
use quasar_components::render::Camera;
use quasar_components::voxel::{VoxelViewer, VoxelWorld};
use quasar_components::{
    GlobalTransform, InLevel, KeepsAwake, Level, Persistent, Resting, TileMap, TileViewer,
    propagate_transforms,
};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_jobs::JobHandle;
use quasar_math::DVec3;
use quasar_runtime::{EngineJobs, Role};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A cell is a square of the world's plan with sides this long. The plan of
/// a level is seen from above, or from the front if there is a tile map in it.
pub(super) const CELL: f64 = 16.0;
/// Cells along the sides of a region, which has a file of its own.
const REGION: i32 = 16;
/// How far beyond [`Sleepers::beyond`] something goes to sleep, so that it
/// doesn't fall asleep and wake up all the time at the edge.
const SLACK: f32 = 24.0;

/// The name of a level, cut if it is too [long](names::short); none for the
/// main one.
pub(super) type LevelName = Option<String>;
type Cell = [i32; 2];
/// The first and the last cell of a rectangle of the plan.
pub(super) type Area = [Cell; 2];
/// What is in a file, or why it can't be read.
type Text = Result<String, String>;

/// A level and the place of a region in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Region {
    pub level: LevelName,
    pub at: [i32; 2],
}

impl Region {
    pub fn of(level: &LevelName, cell: Cell) -> Self {
        Self {
            level: level.clone(),
            at: cell.map(|c| c.div_euclid(REGION)),
        }
    }

    /// Its file in a save.
    pub fn file(&self) -> String {
        let [x, z] = self.at;
        let level = match &self.level {
            None => "main".to_owned(),
            Some(name) => format!("level-{}", names::file_name(name)),
        };
        format!("things/{level}/{x}.{z}.jsonl")
    }

    /// The region that has a file of a save, if it is one of those.
    pub fn from_file(file: &str) -> Option<Self> {
        let mut parts = file.strip_prefix("things/")?.split('/');
        let level = match parts.next()? {
            "main" => None,
            name => Some(names::from_file_name(name.strip_prefix("level-")?)?),
        };
        let (x, z) = parts.next()?.strip_suffix(".jsonl")?.split_once('.')?;
        Some(Self {
            level,
            at: [x.parse().ok()?, z.parse().ok()?],
        })
    }

    /// How far a point of the plan is from it.
    fn distance(&self, p: [f64; 2]) -> f32 {
        let side = CELL * f64::from(REGION);
        let out = |p: f64, at: i32| {
            let low = f64::from(at) * side;
            (low - p).max(p - low - side).max(0.0) as f32
        };
        out(p[0], self.at[0]).hypot(out(p[1], self.at[1]))
    }
}

/// One thing asleep: its ID, and its record as a line of text.
pub(super) struct Sleeper {
    id: Option<GameUuid>,
    /// It fell asleep after that many saves were started.
    since: u64,
    line: Box<str>,
    /// The block grids that are part of it. Most things have none.
    ship: Option<Box<Ship>>,
}

/// The block grids of something that sleeps.
struct Ship {
    /// Their names in saves.
    grids: Vec<String>,
    /// The cells they reach over.
    area: Option<Area>,
}

impl Sleeper {
    /// How many others it counts for in [`Sleepers::wake_at_once`].
    fn weight(&self) -> usize {
        1 + self.ship.as_ref().map_or(0, |s| s.grids.len() * 15)
    }

    fn area(&self) -> Option<Area> {
        self.ship.as_ref()?.area
    }

    #[cfg(feature = "voxel")]
    fn grids(&self) -> &[String] {
        self.ship.as_ref().map_or(&[], |s| &s.grids)
    }
}

fn ship(grids: Vec<String>, area: Option<Area>) -> Option<Box<Ship>> {
    (!grids.is_empty()).then(|| Box::new(Ship { grids, area }))
}

#[derive(Default)]
struct Kept {
    cells: BTreeMap<Cell, Vec<Sleeper>>,
    /// Lines of the file that make no sense to this version of the game. They
    /// stay in the save.
    unknown: Vec<Box<str>>,
    file: File,
}

/// What is in the region's file of the last save, beside what is here.
#[derive(Default)]
enum File {
    /// Nothing, or it was read.
    #[default]
    Read,
    There,
    Reading(JobHandle<Result<String, String>>),
    /// Something that can't be read. It is tried again after the next save, or
    /// when somebody comes back.
    Damaged,
}

/// The things of a big world that are asleep because nobody is near (a
/// resource).
///
/// What is [`Persistent`] goes to sleep when the ground below it unloads,
/// and wakes up when that comes back, in this run or after the game was saved
/// and loaded: it is one record less or more in the save, never two. That is
/// so in every level with a `VoxelWorld` or a `TileWorld`. For other levels,
/// [`beyond`] says how far from all viewers things sleep.
///
/// A ship or another [`whole`](VoxelWorld::whole) grid of blocks sleeps with
/// all of its blocks, when the ground is gone everywhere below it.
///
/// What has a [`KeepsAwake`], a [`VoxelViewer`], a [`TileViewer`] or a
/// [`Camera`] on or below it never sleeps: players, a machine that must go on.
///
/// [`beyond`]: Self::beyond
#[derive(Resource)]
pub struct Sleepers {
    /// In levels without a block or tile world, what is farther than this
    /// from every [`VoxelViewer`], [`TileViewer`] and active [`Camera`] sleeps. Nothing does by
    /// default.
    pub beyond: Option<f32>,
    /// At most this many things wake up in one tick. A block grid counts for
    /// 16, because its blocks have to be put in place.
    pub wake_at_once: usize,
    regions: BTreeMap<Region, Kept>,
    /// Regions that differ from their file.
    pub(super) changed: BTreeSet<Region>,
    /// The folder with the files.
    pub(super) base: Option<Folder>,
    format: Format,
    /// Regions that things were awake in when the last save was made. Their
    /// files have those too.
    pub(super) awake: BTreeSet<Region>,
    /// How many saves were started.
    saves: u64,
    count: usize,
    /// The blocks of what sleeps.
    #[cfg(feature = "voxel")]
    pub(super) grids: SleepingGrids,
    /// How far, at most, something that sleeps reaches from its cell.
    pub(super) widest: f32,
    problems: Vec<String>,
}

impl Default for Sleepers {
    fn default() -> Self {
        Self {
            beyond: None,
            wake_at_once: 64,
            regions: BTreeMap::new(),
            changed: BTreeSet::new(),
            base: None,
            format: Format::default(),
            awake: BTreeSet::new(),
            saves: 0,
            count: 0,
            #[cfg(feature = "voxel")]
            grids: SleepingGrids::default(),
            widest: 0.0,
            problems: Vec::new(),
        }
    }
}

impl Sleepers {
    pub(super) fn in_format(format: Format) -> Self {
        Self {
            format,
            ..Self::default()
        }
    }

    /// How many things sleep that are in memory. Those far away may only be
    /// in the save.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Whether the thing with that ID sleeps and is in memory. When it is
    /// neither here nor in the world, it is far away, or gone.
    pub fn is_asleep(&self, id: GameUuid) -> bool {
        let mut all = self.regions.values().flat_map(|r| r.cells.values());
        all.any(|c| c.iter().any(|s| s.id == Some(id)))
    }

    /// What could not be read when it was to wake up, in this game. It sleeps
    /// on, and stays in the save.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Notes what went wrong, once.
    pub(super) fn note(&mut self, problems: impl IntoIterator<Item = String>) {
        for problem in problems {
            if !self.problems.contains(&problem) {
                self.problems.push(problem);
            }
        }
    }

    #[cfg(feature = "voxel")]
    pub(super) fn format(&self) -> &Format {
        &self.format
    }

    /// Forgets everything that sleeps.
    pub(crate) fn clear(&mut self) {
        let format = std::mem::take(&mut self.format);
        *self = Self {
            beyond: self.beyond,
            wake_at_once: self.wake_at_once,
            format,
            ..Self::default()
        };
    }

    /// Forgets what sleeps in a level that is gone.
    pub(crate) fn forget(&mut self, level: &str) {
        let level = names::short(level);
        let of_it = |r: &Region| r.level.as_ref() == Some(&level);
        #[cfg(feature = "voxel")]
        for (region, kept) in self.regions.iter_mut().filter(|(r, _)| of_it(r)) {
            if let (false, Some(base)) = (matches!(kept.file, File::Read), &self.base) {
                // For the names of the grids in it.
                let text = self.format.text(base, &region.file());
                kept.take_in(&text.unwrap_or_default(), &mut Vec::new());
            }
            for grid in kept.cells.values().flatten().flat_map(Sleeper::grids) {
                self.grids.remove(grid);
            }
        }
        self.regions.retain(|r, _| !of_it(r));
        self.changed.retain(|r| !of_it(r));
        self.awake.retain(|r| !of_it(r));
        self.recount();
    }

    fn recount(&mut self) {
        let cells = self.regions.values().flat_map(|r| r.cells.values());
        self.count = cells.map(Vec::len).sum();
    }

    /// Everything sleeps in the files of a save.
    pub(super) fn start(&mut self, base: Folder, files: impl Iterator<Item = Region>) {
        self.clear();
        self.base = Some(base);
        for region in files {
            self.regions.entry(region).or_default().file = File::There;
        }
    }

    /// The sleeping things of a region as lines, and the save with its file if
    /// that has more of them.
    pub(super) fn lines(&self, region: &Region) -> (String, Option<Folder>) {
        let mut text = String::new();
        let Some(kept) = self.regions.get(region) else {
            return (text, None);
        };
        let asleep = kept.cells.values().flatten().map(|s| &s.line);
        for line in asleep.chain(&kept.unknown) {
            text.push_str(line);
            text.push('\n');
        }
        let more = match kept.file {
            File::Read => None,
            _ => self.base.clone(),
        };
        (text, more)
    }

    /// Regions with something in them, here or in their file.
    pub(super) fn regions(&self) -> impl Iterator<Item = &Region> {
        let full = |k: &&Kept| {
            !(k.cells.is_empty() && k.unknown.is_empty() && matches!(k.file, File::Read))
        };
        self.regions
            .iter()
            .filter(move |(_, k)| full(k))
            .map(|(r, _)| r)
    }

    /// A save starts with everything as it is now. Returns the regions
    /// that differ from their files in the last save, `awake` being those
    /// that something is awake in.
    pub(super) fn save(&mut self, awake: BTreeSet<Region>) -> BTreeSet<Region> {
        self.saves += 1;
        let mut changed = std::mem::take(&mut self.changed);
        changed.extend(awake.iter().cloned());
        changed.append(&mut self.awake);
        self.awake = awake;
        changed
    }

    /// The save that was started last is done, in the folder `base`. The files
    /// of the regions in `old` could not be read, and are those of the save
    /// before.
    pub(super) fn saved(&mut self, base: Folder, files: &BTreeSet<String>, old: BTreeSet<Region>) {
        self.base = Some(base);
        #[cfg(feature = "voxel")]
        self.grids.saved(files, self.saves);
        let _ = files;
        for (region, kept) in &mut self.regions {
            if matches!(kept.file, File::Damaged) {
                kept.file = File::There;
            }
            match kept.file {
                // What sleeps here is not in its file.
                _ if old.contains(region) => {}
                // Its file has what was asleep when the save was started.
                File::There => {
                    for cell in kept.cells.values_mut() {
                        cell.retain(|s| s.since >= self.saves);
                    }
                    kept.cells.retain(|_, c| !c.is_empty());
                }
                // Far away it takes no memory.
                File::Read
                    if !kept.cells.is_empty()
                        && !self.changed.contains(region)
                        && !self.awake.contains(region) =>
                {
                    kept.cells.clear();
                    kept.unknown.clear();
                    kept.file = File::There;
                }
                _ => {}
            }
        }
        self.changed.extend(old);
        self.recount();
    }

    fn add(&mut self, level: &LevelName, cell: Cell, sleeper: Sleeper) {
        if let Some(area) = sleeper.area() {
            self.widest = self.widest.max(reach_of(cell, area));
        }
        let region = Region::of(level, cell);
        let kept = self.regions.entry(region.clone()).or_default();
        kept.cells.entry(cell).or_default().push(sleeper);
        self.changed.insert(region);
        self.count += 1;
    }

    /// Reads the files of regions close to a viewer, in the background or at
    /// once.
    fn read(
        &mut self,
        near: impl Fn(&Region) -> bool,
        jobs: Option<&EngineJobs>,
        problems: &mut Vec<String>,
    ) {
        for (region, kept) in &mut self.regions {
            if matches!(kept.file, File::Damaged) && !near(region) {
                kept.file = File::There;
            }
            if matches!(kept.file, File::There) && near(region) {
                let Some(base) = &self.base else { continue };
                let (base, format, file) = (base.clone(), self.format.clone(), region.file());
                let read = move || format.text(&base, &file);
                match jobs {
                    Some(jobs) => {
                        let job = jobs.spawn(move |_| Ok::<_, std::io::Error>(read()));
                        if let Ok(job) = job {
                            kept.file = File::Reading(job);
                        }
                    }
                    None => self.count += kept.take(read(), problems),
                }
            }
            if let File::Reading(job) = &kept.file
                && let Some(text) = job.try_take()
            {
                let text = text.unwrap_or_else(|e| Err(e.message().to_owned()));
                self.count += kept.take(text, problems);
            }
        }
    }
}

impl Kept {
    /// Adds the things in its file, if that can be read. Returns how many.
    fn take(&mut self, text: Text, problems: &mut Vec<String>) -> usize {
        match text {
            Ok(text) => {
                self.file = File::Read;
                self.take_in(&text, problems)
            }
            Err(e) => {
                self.file = File::Damaged;
                eprintln!("saves: {e}");
                problems.push(e);
                0
            }
        }
    }

    fn take_in(&mut self, text: &str, problems: &mut Vec<String>) -> usize {
        let mut count = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let head: Head = match serde_json::from_str(line) {
                Ok(head) => head,
                Err(e) => {
                    let e = format!("{e}: {line}");
                    eprintln!("saves: {e}");
                    problems.push(e);
                    self.unknown.push(line.into());
                    continue;
                }
            };
            // As the files with their blocks are called.
            let grids = head.grids.iter().map(|g| names::renamed(g)).collect();
            self.cells.entry(head.cell).or_default().push(Sleeper {
                id: head.id,
                since: 0,
                line: line.into(),
                ship: ship(grids, head.area),
            });
            count += 1;
        }
        count
    }
}

/// What has to be known of a record without reading all of it.
#[derive(serde::Deserialize)]
struct Head {
    #[serde(default)]
    id: Option<GameUuid>,
    cell: Cell,
    #[serde(default)]
    area: Option<Area>,
    #[serde(default)]
    grids: Vec<String>,
}

/// How far an area goes on from the middle of a cell.
pub(super) fn reach_of(cell: Cell, [low, high]: Area) -> f32 {
    let far = |i: usize| (cell[i] - low[i]).abs().max((high[i] - cell[i]).abs()) + 1;
    (far(0).max(far(1)) as f64 * CELL * std::f64::consts::SQRT_2) as f32
}

pub(super) fn to_line(record: &Record) -> Box<str> {
    serde_json::to_string(record)
        .expect("records are plain data")
        .into()
}

/// Which parts of the levels are there to be in.
pub(super) struct Ground {
    /// By level: whether it has a block world, and one that runs.
    #[cfg(feature = "voxel")]
    voxels: HashMap<InLevel, Vec<(Entity, bool)>>,
    /// By level: whether it has tile maps, and those that are big worlds,
    /// each with whether it runs.
    #[cfg(feature = "tilemap")]
    tiles: HashMap<InLevel, Vec<(Entity, bool)>>,
    /// Levels whose plan is seen from the front.
    flat: HashSet<InLevel>,
    /// Who looks at the level, and how far (0 when a block world knows).
    viewers: HashMap<InLevel, Vec<(DVec3, f32)>>,
    origins: Origins,
    beyond: Option<f32>,
    names: HashMap<InLevel, LevelName>,
    /// The level that stands for the place each one is in. All of the above
    /// is by those.
    places: HashMap<InLevel, InLevel>,
}

impl Ground {
    pub fn of(world: &mut World) -> Self {
        let beyond = world.resource::<Sleepers>().beyond;
        let origins = world.get_resource::<Origins>().cloned().unwrap_or_default();
        let places = places(world);
        let place = |level: &InLevel| places.get(level).copied().unwrap_or(*level);
        let mut viewers: HashMap<InLevel, Vec<(DVec3, f32)>> = HashMap::new();
        let mut all = world.query::<(
            &GlobalTransform,
            &InLevel,
            Option<&VoxelViewer>,
            Option<&TileViewer>,
            Option<&Camera>,
        )>();
        for (at, level, viewer, tiles, camera) in all.iter(world) {
            if viewer.is_some() || tiles.is_some() || camera.is_some_and(|c| c.active) {
                let sees = viewer.map_or(0.0, |v| v.distance as f32 * CELL as f32);
                let list = viewers.entry(place(level)).or_default();
                list.push((origins.to_world(*level, at.translation()), sees));
            }
        }
        #[cfg(feature = "voxel")]
        let voxels = {
            use crate::voxel::Voxels;
            let mut voxels: HashMap<InLevel, Vec<(Entity, bool)>> = HashMap::new();
            let mut all = world.query::<(Entity, &InLevel, &VoxelWorld, Has<Voxels>)>();
            // What moves is on the ground, and not ground itself.
            for (entity, level, ground, runs) in all.iter(world).filter(|(_, _, w, _)| !w.whole) {
                let level = place(level);
                voxels.entry(level).or_default().push((entity, runs));
                for viewer in viewers.get_mut(&level).into_iter().flatten() {
                    viewer.1 = viewer.1.max(ground.distance as f32 * CELL as f32);
                }
            }
            voxels
        };
        let mut flat = world.query_filtered::<&InLevel, With<TileMap>>();
        let flat = flat.iter(world).map(place).collect();
        #[cfg(feature = "tilemap")]
        let tiles = {
            use crate::tilemap::TileWorldState;
            use quasar_components::TileWorld;
            let mut tiles: HashMap<InLevel, Vec<(Entity, bool)>> = HashMap::new();
            // Regions are read this long before their ground is there.
            let mut reach: HashMap<InLevel, f32> = HashMap::new();
            let mut all = world.query_filtered::<(
                Entity,
                &InLevel,
                &TileMap,
                &GlobalTransform,
                Has<TileWorldState>,
            ), With<TileWorld>>();
            for (entity, level, map, at, runs) in all.iter(world) {
                let level = place(level);
                tiles.entry(level).or_default().push((entity, runs));
                let tile = map.tile_size * at.0.matrix3.x_axis.length();
                let widest = reach.entry(level).or_default();
                *widest = widest.max(tile);
            }
            let mut all = world.query::<(&InLevel, &TileViewer)>();
            for (level, viewer) in all.iter(world) {
                let level = place(level);
                let tile = reach.get(&level).copied().unwrap_or_default();
                for other in viewers.get_mut(&level).into_iter().flatten() {
                    // What is loaded goes on to the end of a chunk.
                    let far = viewer
                        .range
                        .saturating_add(quasar_tilemap::CHUNK_SIZE as u32);
                    other.1 = other.1.max(far as f32 * tile);
                }
            }
            tiles
        };
        let named = places.values().filter(|l| **l != InLevel::MAIN);
        let names = named.map(|l| (*l, Some(names::short(level_name(world, *l)))));
        Self {
            #[cfg(feature = "voxel")]
            voxels,
            #[cfg(feature = "tilemap")]
            tiles,
            flat,
            viewers,
            origins,
            beyond,
            names: names.chain([(InLevel::MAIN, None)]).collect(),
            places,
        }
    }

    /// The level that stands for the place `level` is in.
    fn place(&self, level: InLevel) -> InLevel {
        self.places.get(&level).copied().unwrap_or(level)
    }

    /// The cell something is in.
    pub fn cell_of(&self, level: InLevel, at: &GlobalTransform) -> Cell {
        let at = self.origins.to_world(level, at.translation());
        self.plan(level, at).map(|v| (v / CELL).floor() as i32)
    }

    /// The names of the block grids that are part of a thing, and the cells
    /// they are in.
    #[cfg(feature = "voxel")]
    pub fn grids(
        &self,
        world: &World,
        entity: Entity,
        level: InLevel,
    ) -> (Vec<String>, Option<Area>) {
        let mut names = Vec::new();
        let mut area: Option<Area> = None;
        for (grid, name) in grids::grids_in(world, entity) {
            names.push(name);
            let Some(corners) = grids::corners(world, grid) else {
                continue;
            };
            let at = crate::global(world, grid);
            let (turn, from) = (at.matrix3.as_dmat3(), at.translation.as_dvec3());
            for corner in corners {
                let place = from + turn * corner + self.origins.of(level);
                let cell = self.plan(level, place).map(|v| (v / CELL).floor() as i32);
                let [low, high] = area.get_or_insert([cell, cell]);
                for i in 0..2 {
                    low[i] = low[i].min(cell[i]);
                    high[i] = high[i].max(cell[i]);
                }
            }
        }
        (names, area)
    }

    /// Where a point is on the plan of a level.
    fn plan(&self, level: InLevel, at: DVec3) -> [f64; 2] {
        [
            at.x,
            if self.flat.contains(&self.place(level)) {
                at.y
            } else {
                at.z
            },
        ]
    }

    pub fn name(&self, level: InLevel) -> &LevelName {
        self.names.get(&self.place(level)).unwrap_or(&None)
    }

    /// Whether things in a level sleep at all.
    pub fn is_big(&self, level: InLevel) -> bool {
        let level = self.place(level);
        #[cfg(feature = "voxel")]
        if self.voxels.contains_key(&level) {
            return true;
        }
        #[cfg(feature = "tilemap")]
        if self.tiles.contains_key(&level) {
            return true;
        }
        let _ = level;
        self.beyond.is_some()
    }

    /// Whether what is in `cell` is awake. `asleep` says that it isn't now.
    fn is_awake(&self, world: &World, level: InLevel, cell: Cell, asleep: bool) -> bool {
        let level = self.place(level);
        let at = middle_of(cell);
        #[cfg(feature = "voxel")]
        if let Some(voxels) = self.voxels.get(&level) {
            if voxels.iter().any(|(_, runs)| !runs) {
                // It has yet to start: all stays as it is.
                return !asleep;
            }
            return voxels.iter().any(|(entity, _)| {
                let voxels = world.get::<crate::voxel::Voxels>(*entity);
                let place = world.get::<GlobalTransform>(*entity);
                // One of several levels of the place, with its own numbers.
                let level = world.get::<InLevel>(*entity).copied().unwrap_or(level);
                voxels.zip(place).is_some_and(|(voxels, place)| {
                    let at = self.origins.to_local(level, DVec3::new(at[0], 0.0, at[1]));
                    let cell = crate::voxel::cell_at(place, at);
                    voxels.loaded_around(cell, 0).0 == 1
                })
            });
        }
        #[cfg(feature = "tilemap")]
        if let Some(tiles) = self.tiles.get(&level) {
            if tiles.iter().any(|(_, runs)| !runs) {
                return !asleep;
            }
            return tiles
                .iter()
                .any(|(entity, _)| self.has_tiles(world, *entity, cell));
        }
        let _ = world;
        let Some(beyond) = self.beyond else {
            return true;
        };
        let reach = if asleep { beyond } else { beyond + SLACK };
        let viewers = self.viewers.get(&level).into_iter().flatten();
        viewers
            .into_iter()
            .any(|(eye, _)| distance(self.plan(level, *eye), at) <= reach)
    }

    /// Whether all tiles of a cell are loaded. Beside the world, those at its
    /// edge count.
    #[cfg(feature = "tilemap")]
    fn has_tiles(&self, world: &World, map: Entity, cell: Cell) -> bool {
        use crate::tilemap::TileGrid;
        let Ok((map, grid, place, level)) =
            world
                .entity(map)
                .get_components::<(&TileMap, &TileGrid, &GlobalTransform, &InLevel)>()
        else {
            return false;
        };
        let corner = |right: f64, up: f64| {
            let [x, y] =
                [(cell[0], right), (cell[1], up)].map(|(c, on)| (f64::from(c) + on) * CELL);
            let at = self.origins.to_local(*level, DVec3::new(x, y, 0.0));
            let (x, y) = grid.tile_at(map, place, at);
            match grid.size() {
                Some([w, h]) => (x.clamp(0, w - 1), y.clamp(0, h - 1)),
                None => (x, y),
            }
        };
        // Not quite the corners, which are of the next cells too.
        let (a, b) = (corner(0.01, 0.01), corner(0.99, 0.99));
        let chunk = |v: i32| v.div_euclid(quasar_tilemap::CHUNK_SIZE);
        let between = |a: i32, b: i32| chunk(a.min(b))..=chunk(a.max(b));
        between(a.1, b.1).all(|y| between(a.0, b.0).all(|x| grid.has_chunk((x, y))))
    }

    /// Whether a cell is among the first that a viewer sees.
    fn is_close(&self, level: InLevel, cell: Cell) -> bool {
        let reach = self.beyond.unwrap_or(f32::MAX).min(3.0 * CELL as f32);
        let at = middle_of(cell);
        let viewers = self.viewers.get(&level).into_iter().flatten();
        viewers
            .into_iter()
            .any(|(eye, _)| distance(self.plan(level, *eye), at) <= reach)
    }

    /// Whether things in a region may wake up soon.
    fn is_near(&self, level: InLevel, region: &Region, widest: f32) -> bool {
        let more = self.beyond.unwrap_or(0.0);
        let viewers = self.viewers.get(&level).into_iter().flatten();
        viewers.into_iter().any(|(eye, sees)| {
            region.distance(self.plan(level, *eye)) <= sees.max(more) + widest + 4.0 * CELL as f32
        })
    }
}

fn middle_of(cell: Cell) -> [f64; 2] {
    cell.map(|c| (f64::from(c) + 0.5) * CELL)
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]) as f32
}

/// Everything that is saved on its own: what is [`Persistent`] and not below
/// something that is.
pub(super) fn roots(world: &mut World) -> Vec<Entity> {
    let mut all =
        world.query_filtered::<(Entity, Option<&ChildOf>), (With<Persistent>, Allow<Resting>)>();
    let mut roots = Vec::new();
    'all: for (entity, parent) in all.iter(world) {
        let mut next = parent.map(ChildOf::parent);
        if is_guest(world, entity) {
            continue;
        }
        while let Some(above) = next {
            // Those of players who joined are saved by their names.
            if world.get::<Persistent>(above).is_some() || is_guest(world, above) {
                continue 'all;
            }
            next = world.get::<ChildOf>(above).map(ChildOf::parent);
        }
        roots.push(entity);
    }
    roots
}

#[cfg(feature = "multiplayer")]
fn is_guest(world: &World, entity: Entity) -> bool {
    world.get::<crate::multiplayer::Guest>(entity).is_some()
}

#[cfg(not(feature = "multiplayer"))]
fn is_guest(_: &World, _: Entity) -> bool {
    false
}

/// What never sleeps, with all that it hangs on.
pub(super) fn sleepless(world: &mut World) -> HashSet<Entity> {
    let mut all = world.query_filtered::<Entity, (
        Or<(
            With<KeepsAwake>,
            With<VoxelViewer>,
            With<TileViewer>,
            With<Camera>,
            With<TileMap>,
            With<Level>,
        )>,
        Allow<Resting>,
    )>();
    let mut found = HashSet::new();
    let mut entities: Vec<Entity> = all.iter(world).collect();
    // The ground itself, but not a ship.
    let mut blocks = world.query_filtered::<(Entity, &VoxelWorld), Allow<Resting>>();
    let ground = blocks.iter(world).filter(|(_, w)| !w.whole);
    entities.extend(ground.map(|(e, _)| e));
    for entity in entities {
        let mut next = Some(entity);
        while let Some(entity) = next.filter(|e| found.insert(*e)) {
            next = world.get::<ChildOf>(entity).map(ChildOf::parent);
        }
    }
    found
}

/// Puts to sleep what has lost its ground, and wakes up what got it back.
pub(super) fn sleep_and_wake(world: &mut World) {
    super::end(world);
    if world.get_resource::<Role>() == Some(&Role::Client) {
        return;
    }
    let ground = Ground::of(world);
    let levels: Vec<InLevel> = ground.names.keys().copied().collect();
    if !levels.iter().any(|l| ground.is_big(*l)) {
        if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
            scenes.wait_for("things", 1, 1);
        }
        return;
    }
    fall_asleep(world, &ground);
    let background = super::in_background(world);
    let jobs = world.resource::<EngineJobs>().clone();
    let mut problems = Vec::new();
    let level_of: HashMap<&LevelName, InLevel> = ground
        .names
        .iter()
        .map(|(level, name)| (name, *level))
        .collect();
    let widest = world.resource::<Sleepers>().widest;
    let near = |region: &Region| {
        let level = level_of.get(&region.level);
        level.is_some_and(|l| ground.is_near(*l, region, widest))
    };
    let mut sleepers = world.resource_mut::<Sleepers>();
    sleepers.read(near, background.then_some(&jobs), &mut problems);

    let mut left = sleepers.wake_at_once;
    let mut waiting = 0;
    let mut close = 0;
    let sleepers = world.resource::<Sleepers>();
    let mut cells: Vec<(Region, Cell, Vec<usize>)> = Vec::new();
    let mut known: HashMap<(InLevel, Cell), bool> = HashMap::new();
    for (region, kept) in &sleepers.regions {
        if !near(region) {
            continue;
        }
        let level = level_of[&region.level];
        if matches!(kept.file, File::There | File::Reading(_)) {
            waiting += 1;
            continue;
        }
        for (cell, sleeping) in &kept.cells {
            if ground.is_close(level, *cell) {
                close += sleeping.len();
            }
            let here = ground.is_awake(world, level, *cell, true);
            // Only ships reach into other cells.
            if !here && sleeping.iter().all(|s| s.ship.is_none()) {
                continue;
            }
            let mut is_due = |s: &Sleeper| {
                let Some(area) = s.area() else { return here };
                cells_of(area).any(|cell| {
                    let known = known.entry((level, cell));
                    *known.or_insert_with(|| ground.is_awake(world, level, cell, true))
                })
            };
            let all = sleeping.iter().enumerate();
            let due = all.filter(|(_, s)| is_due(s));
            let due: Vec<usize> = due.map(|(i, _)| i).collect();
            if !due.is_empty() {
                waiting += due.len();
                cells.push((region.clone(), *cell, due));
            }
        }
    }
    let mut waking: Vec<(Region, Cell, Sleeper)> = Vec::new();
    let mut sleepers = world.resource_mut::<Sleepers>();
    let sleepers = &mut *sleepers;
    for (region, cell, mut due) in cells {
        if left == 0 {
            break;
        }
        let kept = sleepers.regions.get_mut(&region).expect("seen above");
        let sleeping = kept.cells.get_mut(&cell).expect("seen above");
        #[cfg(feature = "voxel")]
        {
            let mut lost = 0;
            due.retain(|i| {
                let from = sleepers.base.as_ref().map(|b| (b, &sleepers.format));
                let jobs = background.then_some(&jobs);
                let all = sleeping[*i].grids().iter();
                let all = all.map(|g| sleepers.grids.ready(g, from, jobs, &mut problems));
                let ready = all.max().unwrap_or(Ready::Yes);
                lost += usize::from(ready == Ready::Never);
                ready == Ready::Yes
            });
            waiting -= lost;
            close = close.saturating_sub(lost);
        }
        // At least one goes, however large it is.
        due.retain(|i| {
            let fits = left > 0;
            if fits {
                left = left.saturating_sub(sleeping[*i].weight());
            }
            fits
        });
        if due.is_empty() {
            continue;
        }
        waiting -= due.len();
        sleepers.count -= due.len();
        let mut due = due.into_iter().peekable();
        let all = std::mem::take(sleeping).into_iter().enumerate();
        for (i, sleeper) in all {
            if due.next_if_eq(&i).is_some() {
                waking.push((region.clone(), cell, sleeper));
            } else {
                sleeping.push(sleeper);
            }
        }
        if sleeping.is_empty() {
            kept.cells.remove(&cell);
        }
        sleepers.changed.insert(region);
    }
    if let Some(mut scenes) = world.get_resource_mut::<Scenes>()
        && scenes.is_settling()
    {
        // Those around the player count while their ground still loads.
        let close = close.saturating_sub(waking.len());
        scenes.wait_for("things", 0, waiting.max(close) as u32);
    }
    if waking.is_empty() {
        world.resource_mut::<Sleepers>().note(problems);
        return;
    }
    let upgrades = world.resource::<super::Setup>().upgrades.clone();
    let mut placer = Placer::without_nodes(world, &mut problems);
    #[cfg_attr(not(feature = "voxel"), expect(unused_variables))]
    for (region, cell, sleeper) in waking {
        if sleeper
            .id
            .is_some_and(|id| world.resource::<Uuids>().get(id).is_some())
        {
            eprintln!("saves: {:?} is awake already", sleeper.id);
            continue;
        }
        match serde_json::from_str::<Record>(&sleeper.line) {
            Ok(mut record) => {
                record.upgrade(&upgrades);
                let (on, origin) = (record.on.clone(), record.origin);
                record.grids.clear();
                record.area = None;
                let entity = placer.place(world, record);
                #[cfg(feature = "voxel")]
                if let Err(e) = give_blocks(world, entity) {
                    eprintln!("saves: a grid sleeps on: {e}");
                    placer.problems.push(e);
                    world.despawn(entity);
                    let mut sleepers = world.resource_mut::<Sleepers>();
                    for grid in sleeper.grids() {
                        sleepers.grids.is_damaged(grid);
                    }
                    let kept = sleepers.regions.entry(region).or_default();
                    kept.cells.entry(cell).or_default().push(sleeper);
                    sleepers.count += 1;
                    continue;
                }
                #[cfg(feature = "voxel")]
                for grid in sleeper.grids() {
                    world.resource_mut::<Sleepers>().grids.remove(grid);
                }
                if let Some(on) = on {
                    placer.hang(world, entity, &on);
                }
                catch_up(world, entity, origin);
            }
            Err(e) => {
                let e = format!("{e}: {}", sleeper.line);
                eprintln!("saves: {e}");
                placer.problems.push(e);
                let mut sleepers = world.resource_mut::<Sleepers>();
                let kept = sleepers.regions.entry(region).or_default();
                kept.unknown.push(sleeper.line);
            }
        }
    }
    drop(placer);
    let mut sleepers = world.resource_mut::<Sleepers>();
    sleepers.note(problems);
    // Everyone may ask where they are.
    propagate_transforms(world);
}

/// The cells of an area.
fn cells_of([low, high]: Area) -> impl Iterator<Item = Cell> {
    (low[0]..=high[0]).flat_map(move |x| (low[1]..=high[1]).map(move |z| [x, z]))
}

/// Gives the grids of something that wakes up their blocks.
#[cfg(feature = "voxel")]
fn give_blocks(world: &mut World, entity: Entity) -> Result<(), String> {
    for (grid, name) in grids::grids_in(world, entity) {
        let saved = world.resource::<Sleepers>().grids.blocks(&name);
        crate::voxel::begin_with(world, grid, &saved)?;
    }
    Ok(())
}

fn fall_asleep(world: &mut World, ground: &Ground) {
    let mut known: HashMap<(InLevel, Cell), bool> = HashMap::new();
    let mut all = world.query_filtered::<(Entity, &GlobalTransform, &InLevel), With<Persistent>>();
    let places: Vec<(Entity, InLevel, Cell)> = all
        .iter(world)
        .filter(|(_, _, level)| ground.is_big(**level))
        .map(|(e, at, level)| (e, *level, ground.cell_of(*level, at)))
        .collect();
    let mut tired = Vec::new();
    for (entity, level, cell) in places {
        let awake = *known
            .entry((level, cell))
            .or_insert_with(|| ground.is_awake(world, level, cell, false));
        if !awake {
            tired.push((entity, level, cell));
        }
    }
    if tired.is_empty() {
        return;
    }
    let roots: HashSet<Entity> = roots(world).into_iter().collect();
    let sleepless = sleepless(world);
    tired.retain(|(e, ..)| roots.contains(e) && !sleepless.contains(e));
    super::give_ids(world, tired.iter().map(|(e, ..)| *e));
    // In the order they were made, not that of the archetypes.
    tired.sort_by_key(|(e, ..)| world.get::<GameUuid>(*e).copied());
    let version = world.resource::<super::Setup>().upgrades.version;
    #[cfg(feature = "voxel")]
    grids::name_grids(world);
    for (entity, level, cell) in tired {
        #[cfg(feature = "voxel")]
        let (names, area) = ground.grids(world, entity, level);
        // The other end of a ship may still have ground below it.
        #[cfg(feature = "voxel")]
        if area
            .into_iter()
            .flat_map(cells_of)
            .any(|c| ground.is_awake(world, level, c, false))
            || !keep_blocks(world, entity)
        {
            continue;
        }
        let mut record = record::write_short(world, entity);
        record.cell = Some(cell);
        #[cfg(feature = "voxel")]
        {
            (record.grids, record.area) = (names, area);
        }
        record.version = version;
        let mut sleepers = world.resource_mut::<Sleepers>();
        let since = sleepers.saves;
        let sleeper = Sleeper {
            id: record.id,
            since,
            line: to_line(&record),
            ship: ship(record.grids, record.area),
        };
        sleepers.add(ground.name(level), cell, sleeper);
        world.despawn(entity);
    }
}

/// The blocks of something that falls asleep stay here until they are saved.
/// Not if some of them are still to come: then it has to stay awake.
#[cfg(feature = "voxel")]
fn keep_blocks(world: &mut World, entity: Entity) -> bool {
    use crate::voxel::Voxels;
    let all = grids::grids_in(world, entity);
    if all.iter().any(|(e, _)| world.get::<Voxels>(*e).is_none()) {
        return false;
    }
    for (grid, name) in all {
        let mut voxels = world.get_mut::<Voxels>(grid).expect("just seen");
        let edited = voxels.take_edited();
        let blocks = voxels.snapshot(|_| true);
        let mut saves = world.resource_mut::<super::Saves>();
        let built = saves.built.entry(name.clone()).or_default();
        built.extend(edited.into_iter().map(grids::region_of));
        let mut sleepers = world.resource_mut::<Sleepers>();
        let since = sleepers.saves;
        sleepers.grids.add(name, blocks, since);
    }
    true
}
