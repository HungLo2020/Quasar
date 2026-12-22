//! Things that sleep with their part of the world.
use super::format::Format;
use super::record::{self, Placer, Record};
use crate::scenes::Scenes;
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
use std::path::PathBuf;

/// A cell is a square of the world's plan with sides this long. The plan of
/// a level is seen from above, or from the front if there is a tile map in it.
pub(super) const CELL: f64 = 16.0;
/// Cells along the sides of a region, which has a file of its own.
const REGION: i32 = 16;
/// How far beyond [`Sleepers::beyond`] something goes to sleep, so that it
/// doesn't fall asleep and wake up all the time at the edge.
const SLACK: f32 = 24.0;

/// The name of a level; none for the main one.
pub(super) type LevelName = Option<String>;
type Cell = [i32; 2];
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
            Some(name) => format!("level-{}", super::file_name(name)),
        };
        format!("things/{level}/{x}.{z}.jsonl")
    }

    /// The region that has a file of a save, if it is one of those.
    pub fn from_file(file: &str) -> Option<Self> {
        let mut parts = file.strip_prefix("things/")?.split('/');
        let level = match parts.next()? {
            "main" => None,
            name => Some(super::from_file_name(name.strip_prefix("level-")?)?),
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
}

#[derive(Default)]
struct Kept {
    cells: BTreeMap<Cell, Vec<Sleeper>>,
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
    /// At most this many things wake up in one tick.
    pub wake_at_once: usize,
    regions: BTreeMap<Region, Kept>,
    /// Regions that differ from their file.
    pub(super) changed: BTreeSet<Region>,
    /// The folder with the files.
    pub(super) base: Option<PathBuf>,
    format: Format,
    /// Regions that things were awake in when the last save was made. Their
    /// files have those too.
    pub(super) awake: BTreeSet<Region>,
    /// How many saves were started.
    saves: u64,
    count: usize,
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
        let of_it = |r: &Region| r.level.as_deref() == Some(level);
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
    pub(super) fn start(&mut self, base: PathBuf, files: impl Iterator<Item = Region>) {
        self.clear();
        self.base = Some(base);
        for region in files {
            self.regions.entry(region).or_default().file = File::There;
        }
    }

    /// The sleeping things of a region as lines, and what reads more of them
    /// from its file.
    pub(super) fn lines(&self, region: &Region) -> (String, Option<impl FnOnce() -> Text + use<>>) {
        let mut text = String::new();
        let Some(kept) = self.regions.get(region) else {
            return (text, None);
        };
        for sleeper in kept.cells.values().flatten() {
            text.push_str(&sleeper.line);
            text.push('\n');
        }
        let more = match kept.file {
            File::Read => None,
            _ => self.base.clone().map(|base| {
                let (format, file) = (self.format.clone(), region.file());
                move || format.text(&base, &file)
            }),
        };
        (text, more)
    }

    /// Regions with something in them, here or in their file.
    pub(super) fn regions(&self) -> impl Iterator<Item = &Region> {
        let full = |k: &&Kept| !k.cells.is_empty() || !matches!(k.file, File::Read);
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

    /// The save that was started last is done, in the folder `base`.
    pub(super) fn saved(&mut self, base: PathBuf) {
        self.base = Some(base);
        for (region, kept) in &mut self.regions {
            match kept.file {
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
                    kept.file = File::There;
                }
                _ => {}
            }
        }
        self.recount();
    }

    fn add(&mut self, level: &LevelName, cell: Cell, sleeper: Sleeper) {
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
                    None => {
                        kept.file = File::Read;
                        let text = read();
                        self.count += kept.take_in(text, problems);
                    }
                }
            }
            if let File::Reading(job) = &kept.file
                && let Some(text) = job.try_take()
            {
                kept.file = File::Read;
                let text = text.unwrap_or_else(|e| Err(e.message().to_owned()));
                self.count += kept.take_in(text, problems);
            }
        }
    }
}

impl Kept {
    /// Adds the things in the text of a file. Returns how many.
    fn take_in(&mut self, text: Result<String, String>, problems: &mut Vec<String>) -> usize {
        let text = text.unwrap_or_else(|e| {
            eprintln!("saves: {e}");
            problems.push(e);
            String::new()
        });
        let mut count = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let head: Head = match serde_json::from_str(line) {
                Ok(head) => head,
                Err(e) => {
                    eprintln!("saves: {e}: {line}");
                    problems.push(e.to_string());
                    continue;
                }
            };
            self.cells.entry(head.cell).or_default().push(Sleeper {
                id: head.id,
                since: 0,
                line: line.into(),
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
}

impl Ground {
    pub fn of(world: &mut World) -> Self {
        let beyond = world.resource::<Sleepers>().beyond;
        let origins = world.get_resource::<Origins>().cloned().unwrap_or_default();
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
                let list = viewers.entry(*level).or_default();
                list.push((origins.to_world(*level, at.translation()), sees));
            }
        }
        #[cfg(feature = "voxel")]
        let voxels = {
            use crate::voxel::Voxels;
            let mut voxels: HashMap<InLevel, Vec<(Entity, bool)>> = HashMap::new();
            let mut all = world.query::<(Entity, &InLevel, &VoxelWorld, Has<Voxels>)>();
            // A ship is on the ground, and not ground itself.
            for (entity, level, ground, runs) in all.iter(world).filter(|(_, _, w, _)| !w.whole) {
                voxels.entry(*level).or_default().push((entity, runs));
                for viewer in viewers.get_mut(level).into_iter().flatten() {
                    viewer.1 = viewer.1.max(ground.distance as f32 * CELL as f32);
                }
            }
            voxels
        };
        let mut flat = world.query_filtered::<&InLevel, With<TileMap>>();
        let flat = flat.iter(world).copied().collect();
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
                tiles.entry(*level).or_default().push((entity, runs));
                let tile = map.tile_size * at.0.matrix3.x_axis.length();
                let widest = reach.entry(*level).or_default();
                *widest = widest.max(tile);
            }
            let mut all = world.query::<(&InLevel, &TileViewer)>();
            for (level, viewer) in all.iter(world) {
                let tile = reach.get(level).copied().unwrap_or_default();
                for other in viewers.get_mut(level).into_iter().flatten() {
                    // What is loaded goes on to the end of a chunk.
                    let far = viewer
                        .range
                        .saturating_add(quasar_tilemap::CHUNK_SIZE as u32);
                    other.1 = other.1.max(far as f32 * tile);
                }
            }
            tiles
        };
        let mut levels = world.query::<(Entity, &Level)>();
        let levels = levels.iter(world);
        let names = levels.map(|(e, l)| (InLevel::new(e), Some(l.name.clone())));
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
        }
    }

    /// The cell something is in.
    pub fn cell_of(&self, level: InLevel, at: &GlobalTransform) -> Cell {
        let at = self.origins.to_world(level, at.translation());
        self.plan(level, at).map(|v| (v / CELL).floor() as i32)
    }

    /// Where a point is on the plan of a level.
    fn plan(&self, level: InLevel, at: DVec3) -> [f64; 2] {
        [
            at.x,
            if self.flat.contains(&level) {
                at.y
            } else {
                at.z
            },
        ]
    }

    pub fn name(&self, level: InLevel) -> &LevelName {
        self.names.get(&level).unwrap_or(&None)
    }

    /// Whether things in a level sleep at all.
    pub fn is_big(&self, level: InLevel) -> bool {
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
                .any(|(entity, _)| self.has_tiles(world, level, *entity, cell));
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
    fn has_tiles(&self, world: &World, level: InLevel, map: Entity, cell: Cell) -> bool {
        use crate::tilemap::TileGrid;
        let Ok((map, grid, place)) = world
            .entity(map)
            .get_components::<(&TileMap, &TileGrid, &GlobalTransform)>()
        else {
            return false;
        };
        let corner = |right: f64, up: f64| {
            let [x, y] =
                [(cell[0], right), (cell[1], up)].map(|(c, on)| (f64::from(c) + on) * CELL);
            let at = self.origins.to_local(level, DVec3::new(x, y, 0.0));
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
    fn is_near(&self, level: InLevel, region: &Region) -> bool {
        let more = self.beyond.unwrap_or(0.0);
        let viewers = self.viewers.get(&level).into_iter().flatten();
        viewers.into_iter().any(|(eye, sees)| {
            region.distance(self.plan(level, *eye)) <= sees.max(more) + 4.0 * CELL as f32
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
            // The ground itself.
            With<VoxelWorld>,
            With<TileMap>,
            With<Level>,
        )>,
        Allow<Resting>,
    )>();
    let mut found = HashSet::new();
    for entity in all.iter(world) {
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
    let near = |region: &Region| {
        let level = level_of.get(&region.level);
        level.is_some_and(|l| ground.is_near(*l, region))
    };
    let mut sleepers = world.resource_mut::<Sleepers>();
    sleepers.read(near, background.then_some(&jobs), &mut problems);

    let mut left = sleepers.wake_at_once;
    let mut waking: Vec<Sleeper> = Vec::new();
    let mut waiting = 0;
    let mut close = 0;
    let sleepers = world.resource::<Sleepers>();
    let mut cells: Vec<(Region, Cell)> = Vec::new();
    for (region, kept) in &sleepers.regions {
        if !near(region) {
            continue;
        }
        let level = level_of[&region.level];
        if !matches!(kept.file, File::Read) {
            waiting += 1;
            continue;
        }
        for (cell, sleeping) in &kept.cells {
            if ground.is_close(level, *cell) {
                close += sleeping.len();
            }
            if ground.is_awake(world, level, *cell, true) {
                waiting += sleeping.len();
                cells.push((region.clone(), *cell));
            }
        }
    }
    let mut sleepers = world.resource_mut::<Sleepers>();
    for (region, cell) in cells {
        if left == 0 {
            break;
        }
        let kept = sleepers.regions.get_mut(&region).expect("seen above");
        let sleeping = kept.cells.get_mut(&cell).expect("seen above");
        let now = sleeping.len().min(left);
        waking.extend(sleeping.drain(..now));
        left -= now;
        if sleeping.is_empty() {
            kept.cells.remove(&cell);
        }
        sleepers.changed.insert(region);
        sleepers.count -= now;
        waiting -= now;
    }
    if let Some(mut scenes) = world.get_resource_mut::<Scenes>()
        && scenes.is_settling()
    {
        // Those around the player count while their ground still loads.
        let close = close.saturating_sub(waking.len());
        scenes.wait_for("things", 0, waiting.max(close) as u32);
    }
    if waking.is_empty() {
        return;
    }
    let upgrades = world.resource::<super::Setup>().upgrades.clone();
    let mut placer = Placer::without_nodes(world, &mut problems);
    for sleeper in waking {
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
                let entity = placer.place(world, record);
                if let Some(on) = on {
                    placer.hang(world, entity, &on);
                }
                catch_up(world, entity, origin);
            }
            Err(e) => eprintln!("saves: {e}: {}", sleeper.line),
        }
    }
    // Everyone may ask where they are.
    propagate_transforms(world);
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
    for (entity, level, cell) in tired {
        let mut record = record::write_short(world, entity);
        record.cell = Some(cell);
        record.version = version;
        let mut sleepers = world.resource_mut::<Sleepers>();
        let since = sleepers.saves;
        let id = record.id;
        let line = to_line(&record);
        sleepers.add(ground.name(level), cell, Sleeper { id, since, line });
        #[cfg(feature = "machines")]
        crate::machines::falls_asleep(world, entity);
        world.despawn(entity);
    }
}
