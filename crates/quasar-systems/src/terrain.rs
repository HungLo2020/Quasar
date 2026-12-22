//! Landscapes in a running game: [`TerrainPlugin`] gives every [`Terrain`] a
//! [`TerrainLand`] to ask and change, and a [`TerrainView`] with what is seen
//! of it. The standard renderer draws that, and the physics plugin makes the
//! land solid.
//!
//! ```
//! use quasar_runtime::prelude::*;
//! use quasar_systems::terrain::{Brush, Stroke, Terrain, TerrainGenerators, TerrainLand};
//!
//! /// Blows a crater into the ground at 30, -12.
//! fn explode(mut lands: Query<&mut TerrainLand>) {
//!     for mut land in &mut lands {
//!         let brush = Brush { at: [30.0, -12.0], radius: 6.0, soft: 0.9 };
//!         land.apply(&brush, &Stroke::Raise(-3.0));
//!     }
//! }
//!
//! /// Land of the game's own: any function of a place.
//! fn dunes(mut generators: ResMut<TerrainGenerators>) {
//!     generators.add("dunes", |_: &Terrain| |x: f32, z: f32| (x / 40.0 + (z / 90.0).sin()).sin() * 6.0);
//! }
//! # let _ = (explode, dunes);
//! ```
use crate::files::Files;
use crate::foliage;
use quasar_components::{AssetRoot, GlobalTransform, InLevel, MotionSystems};
use quasar_ecs::prelude::*;
use quasar_jobs::{JobError, JobHandle};
use quasar_math::Vec3;
use quasar_runtime::{App, EngineJobs, Extract, FrameTime, JobsPlugin, Plugin, PreTick, Shutdown};
use quasar_terrain::{Changes, Detail, DetailSettings, LandSettings, Node, PictureShape, Squares};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub use quasar_components::Terrain;
pub use quasar_terrain::Tile;
pub use quasar_terrain::{
    Area, Brush, Cover, Drawn, Ground, Grounds, HeightPicture, Hills, Hit, Land, Layers,
    MAX_GROUNDS, Stroke, TerrainShape, set_ground,
};

/// How often files are looked at for changes.
const RECHECK: Duration = Duration::from_secs(1);
/// Changes are saved this long after the first of them.
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// Squares that the drawing thread makes itself in a frame after the land
/// was changed, so that a brush is seen at once.
const AT_ONCE: usize = 6;
/// Squares that are made at the same time.
const IN_FLIGHT: usize = 24;

type Make = Arc<dyn Fn(&Terrain) -> Arc<dyn TerrainShape> + Send + Sync>;

/// The generators that [`Terrain::generator`] can name (a resource).
#[derive(Resource, Clone)]
pub struct TerrainGenerators(BTreeMap<String, Make>);

impl Default for TerrainGenerators {
    fn default() -> Self {
        let mut generators = Self(BTreeMap::new());
        generators.add("", |_: &Terrain| |_: f32, _: f32| 0.0);
        generators.add("hills", |t: &Terrain| Hills::new(t.seed));
        generators
    }
}

impl TerrainGenerators {
    /// Adds a generator, or replaces one. `make` is called once when a
    /// terrain starts, and may work out what all places need, such as where
    /// the rivers are.
    pub fn add<S: TerrainShape>(
        &mut self,
        name: impl Into<String>,
        make: impl Fn(&Terrain) -> S + Send + Sync + 'static,
    ) {
        let make: Make = Arc::new(move |t| Arc::new(make(t)));
        self.0.insert(name.into(), make);
    }

    /// The names of all generators.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

/// The land of the [`Terrain`] on the same entity. Ask it for heights and
/// kinds of ground, and change it with [`Land::apply`]; what is drawn and
/// solid follows.
///
/// All places are in the terrain's space: [`Self::inside`] brings a point
/// there.
#[derive(Component)]
pub struct TerrainLand {
    land: Land,
    from: Terrain,
    /// The files it was made of, as they were.
    files: Vec<(PathBuf, Option<SystemTime>)>,
    looked: Instant,
    saves: Option<PathBuf>,
    since: Option<Instant>,
    problems: Vec<String>,
    /// Where it was changed, in order, and how many are forgotten.
    changed: Vec<Area>,
    forgotten: u64,
    /// Of this making of it.
    id: u64,
}

impl Deref for TerrainLand {
    type Target = Land;
    fn deref(&self) -> &Land {
        &self.land
    }
}

impl DerefMut for TerrainLand {
    fn deref_mut(&mut self) -> &mut Land {
        &mut self.land
    }
}

/// Squares of ground and of plants out of a saved game, for the land that is
/// yet to be made.
#[derive(Component, Default)]
pub(crate) struct RestoredLand {
    pub land: Vec<Squares>,
    pub plants: Vec<Squares>,
}

/// Changes that are remembered for those who follow them.
const REMEMBERED: usize = 256;

impl TerrainLand {
    /// Different each time a land is made anew.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Why files could not be used.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// A point of the world as one of the land.
    pub fn inside(place: &GlobalTransform, point: Vec3) -> Vec3 {
        point - place.translation()
    }

    /// How many changes there were. See [`Self::changed_since`].
    pub fn version(&self) -> u64 {
        self.forgotten + self.changed.len() as u64
    }

    /// Where the land changed since it had a version, or `None` when that is
    /// too long ago to tell.
    pub fn changed_since(&self, version: u64) -> Option<&[Area]> {
        let from = version.checked_sub(self.forgotten)?;
        self.changed.get(from as usize..)
    }

    fn note(&mut self) {
        self.changed.extend(self.land.take_changed());
        if self.changed.len() > REMEMBERED {
            let old = self.changed.len() - REMEMBERED / 2;
            self.changed.drain(..old);
            self.forgotten += old as u64;
        }
        if self.land.has_unsaved() && self.saves.is_some() {
            self.since.get_or_insert_with(Instant::now);
        }
    }

    /// Saves what was changed while playing, now.
    pub fn save(&mut self) -> Result<(), String> {
        self.since = None;
        let Some(folder) = &self.saves else {
            return Ok(());
        };
        let which = self.land.take_unsaved();
        self.land
            .changes()
            .save(folder, &which, self.land.grounds())
            .map_err(|e| format!("{}: {e}", folder.display()))
    }

    /// Writes everything that was changed into the folder
    /// [`Terrain::changes`], which is what a tool does that edits the scene.
    pub fn write_changes(&mut self, root: &Path) -> Result<(), String> {
        if self.from.changes.is_empty() {
            return Err("the terrain has no folder for its changes".into());
        }
        let folder = root.join(&self.from.changes);
        let which = self.land.take_unsaved();
        let written = self
            .land
            .changes()
            .save(&folder, &which, self.land.grounds());
        self.files = files_of(&self.from, root);
        written.map_err(|e| format!("{}: {e}", folder.display()))
    }
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The files a terrain is made of, and when each last changed.
fn files_of(terrain: &Terrain, root: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let named = [&terrain.heights, &terrain.grounds, &terrain.changes];
    let mut files: Vec<PathBuf> = named
        .into_iter()
        .filter(|f| !f.is_empty())
        .map(|f| root.join(f))
        .collect();
    if !terrain.changes.is_empty() {
        let folder = std::fs::read_dir(root.join(&terrain.changes));
        files.extend(folder.into_iter().flatten().flatten().map(|f| f.path()));
        files.sort_unstable();
    }
    let with_time = |f: PathBuf| {
        let time = modified(&f);
        (f, time)
    };
    files.into_iter().map(with_time).collect()
}

/// The parts that decide what the land is, and not how it is drawn.
fn makes_another(a: &Terrain, b: &Terrain) -> bool {
    let land = |t: &Terrain| Terrain {
        amounts: BTreeMap::new(),
        distance: 0.0,
        detail: 0.0,
        solid: false,
        shadows: false,
        ..t.clone()
    };
    land(a) != land(b)
}

fn start(
    terrain: &Terrain,
    root: &Path,
    generators: &TerrainGenerators,
    grounds: &mut Files<Grounds>,
) -> TerrainLand {
    let mut problems = Vec::new();
    let flat: Arc<dyn TerrainShape> = Arc::new(|_: f32, _: f32| 0.0);
    let shape = if terrain.heights.is_empty() {
        match generators.0.get(&terrain.generator) {
            Some(make) => make(terrain),
            None => {
                problems.push(format!("no generator is called {}", terrain.generator));
                flat
            }
        }
    } else {
        match HeightPicture::load(&root.join(&terrain.heights)) {
            Ok(picture) => {
                let pixels = picture.size().map(|n| (n - 1) as f32);
                let whole = terrain.size.iter().all(|s| *s > 0.0);
                Arc::new(PictureShape {
                    picture,
                    size: if whole { terrain.size } else { pixels },
                    range: terrain.range,
                })
            }
            Err(e) => {
                problems.push(format!("{}: {e}", terrain.heights));
                flat
            }
        }
    };
    let grounds = if terrain.grounds.is_empty() {
        Grounds::default()
    } else {
        let read = |text: &str| Grounds::from_json(text).map_err(|e| e.to_string());
        match grounds.get(root, &terrain.grounds, "terrain", read) {
            Some(grounds) => grounds.clone(),
            None => {
                problems.push(format!("{} can't be used", terrain.grounds));
                Grounds::default()
            }
        }
    };
    let settings = LandSettings {
        size: terrain.size,
        spacing: terrain.spacing,
    };
    let mut land = Land::new(shape, grounds, settings);
    let saves = (!terrain.saves.is_empty()).then(|| PathBuf::from(&terrain.saves));
    let mut changes = Changes::default();
    let built = (!terrain.changes.is_empty()).then(|| root.join(&terrain.changes));
    for folder in built.iter().chain(&saves) {
        let (more, wrong) = Changes::load(folder, land.grounds());
        changes.lay(more);
        problems.extend(wrong);
    }
    if !changes.is_empty() {
        land.set_changes(changes);
        land.take_changed();
    }
    set_amounts(&mut land, terrain);
    for problem in &problems {
        eprintln!("terrain: {problem}");
    }
    TerrainLand {
        land,
        from: terrain.clone(),
        files: files_of(terrain, root),
        looked: Instant::now(),
        saves,
        since: None,
        problems,
        changed: Vec::new(),
        forgotten: 0,
        id: next_id(),
    }
}

fn set_amounts(land: &mut Land, terrain: &Terrain) {
    for k in 0..land.grounds().grounds.len() {
        let name = &land.grounds().grounds[k].name;
        let amount = terrain.amounts.get(name).copied().unwrap_or(1.0);
        land.set_amount(k, amount);
    }
}

/// The ground files that were read (a resource).
#[derive(Resource, Default)]
struct GroundFiles(Files<Grounds>);

/// Runs [`Terrain`]s. The physics and standard render plugins add it.
pub struct TerrainPlugin;

impl TerrainPlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<GroundFiles>() {
            app.add_plugins(Self);
        }
    }
}

/// The systems that make and save lands, in `PreTick` and `Extract`, and
/// find what is seen of them, in `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TerrainSystems;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<EngineJobs>() {
            app.add_plugins(JobsPlugin { workers: Some(0) });
        }
        app.init_resource::<AssetRoot>()
            .init_resource::<TerrainGenerators>()
            .init_resource::<GroundFiles>()
            .init_resource::<foliage::PlantFiles>()
            .add_systems(
                PreTick,
                (load_terrains, foliage::grow)
                    .chain()
                    .in_set(TerrainSystems),
            )
            .add_systems(Shutdown, (save_terrains, foliage::save_plants))
            .add_systems(
                Extract,
                (
                    load_terrains,
                    foliage::grow,
                    view_terrains,
                    foliage::view_foliage,
                )
                    .chain()
                    .in_set(TerrainSystems)
                    .after(MotionSystems),
            );
    }
}

/// Gives every [`Terrain`] its [`TerrainLand`], and saves what changed.
/// Files that changed are read again, unless the game changed the land.
fn load_terrains(
    root: Res<AssetRoot>,
    generators: Res<TerrainGenerators>,
    mut grounds: ResMut<GroundFiles>,
    mut terrains: Query<(
        Entity,
        &Terrain,
        Option<&mut TerrainLand>,
        Option<&mut RestoredLand>,
    )>,
    orphans: Query<Entity, (With<TerrainLand>, Without<Terrain>)>,
    mut commands: Commands,
) {
    for entity in &orphans {
        commands
            .entity(entity)
            .remove::<(TerrainLand, TerrainView)>();
    }
    for (entity, terrain, land, mut restored) in &mut terrains {
        let restored = restored.as_mut().map(|r| std::mem::take(&mut r.land));
        // One with other changes on the way starts over.
        let land = land.filter(|_| restored.as_ref().is_none_or(Vec::is_empty));
        let Some(mut land) = land else {
            let mut land = start(terrain, &root.0, &generators, &mut grounds.0);
            for squares in restored.iter().flatten() {
                let wrong = land.land.restore(squares);
                wrong.iter().for_each(|w| eprintln!("terrain: saved: {w}"));
                land.problems.extend(wrong);
            }
            land.land.take_changed();
            commands.entity(entity).insert(land);
            continue;
        };
        if land.land.has_changed() {
            land.note();
        }
        let mut again = makes_another(&land.from, terrain);
        if !again && land.looked.elapsed() >= RECHECK {
            let fresh = files_of(terrain, &root.0);
            let land = land.bypass_change_detection();
            land.looked = Instant::now();
            again = fresh != land.files && !land.land.has_unsaved();
        }
        if again {
            if let Err(e) = land.save() {
                eprintln!("terrain: {e}");
            }
            *land = start(terrain, &root.0, &generators, &mut grounds.0);
        }
        if land.from.amounts != terrain.amounts {
            set_amounts(&mut land.land, terrain);
        }
        if land.from != *terrain {
            land.from = terrain.clone();
        }
        if land.since.is_some_and(|s| s.elapsed() >= SAVE_AFTER)
            && let Err(e) = land.save()
        {
            eprintln!("terrain: {e}");
            land.problems.push(e);
        }
    }
}

/// `Shutdown`: everything that was changed is in its file.
fn save_terrains(mut lands: Query<&mut TerrainLand>) {
    for mut land in &mut lands {
        if let Err(e) = land.save() {
            eprintln!("terrain: {e}");
        }
    }
}

/// What is seen of the [`Terrain`] on the same entity from the camera.
#[derive(Component, Default)]
pub struct TerrainView {
    detail: Detail,
    jobs: BTreeMap<Node, JobHandle<Tile>>,
    waiting: Vec<Node>,
    /// Which land, and which version of it, the squares are of.
    of: (u64, u64),
}

impl TerrainView {
    /// The squares to draw.
    pub fn drawn(&self) -> &[Drawn] {
        self.detail.drawn()
    }

    /// How high the camera is above the ground below it.
    pub fn above(&self) -> f32 {
        self.detail.above()
    }

    /// Whether squares are still being made.
    pub fn is_loading(&self) -> bool {
        self.detail.is_loading()
    }

    fn follow(&mut self, land: &TerrainLand) {
        if self.of.0 != land.id {
            self.jobs.values().for_each(JobHandle::cancel);
            self.jobs.clear();
            self.waiting.clear();
            self.detail.clear();
        } else if self.of.1 != land.version() {
            match land.changed_since(self.of.1) {
                Some(changed) => changed.iter().for_each(|a| self.detail.changed(*a)),
                None => self.detail.clear(),
            }
        }
        self.of = (land.id, land.version());
    }

    fn update(
        &mut self,
        land: &TerrainLand,
        terrain: &Terrain,
        jobs: &EngineJobs,
        eye: Vec3,
        seconds: f32,
        wait: bool,
    ) {
        let edited = self.of.0 == land.id && self.of.1 != land.version();
        self.follow(land);
        let settings = DetailSettings {
            distance: terrain.distance,
            detail: terrain.detail,
        };
        if jobs.is_manual() {
            jobs.run_all();
        }
        let done: Vec<Node> = self
            .jobs
            .iter()
            .filter(|(_, job)| wait || job.status().is_finished())
            .map(|(node, _)| *node)
            .collect();
        for node in done {
            let job = self.jobs.remove(&node).expect("its key was there");
            match job.wait() {
                Ok(tile) => self.detail.insert(tile),
                Err(_) => self.detail.failed(node),
            }
        }
        loop {
            let missing = self.detail.update(land, eye, settings, seconds);
            if missing.is_empty() && self.waiting.is_empty() {
                break;
            }
            let mut list = missing;
            for node in std::mem::take(&mut self.waiting) {
                if wait || self.detail.is_wanted(node) {
                    list.push(node);
                } else {
                    // The camera has gone on.
                    self.detail.failed(node);
                }
            }
            if wait {
                for node in list {
                    self.detail.insert(Tile::build(land, node));
                }
                continue;
            }
            if edited {
                for node in list.drain(..list.len().min(AT_ONCE)) {
                    self.detail.insert(Tile::build(land, node));
                }
            }
            for node in list {
                if self.jobs.len() >= IN_FLIGHT {
                    self.waiting.push(node);
                    continue;
                }
                let copy = land.land.clone();
                match jobs.spawn(move |_| Ok::<_, JobError>(Tile::build(&copy, node))) {
                    Ok(job) => {
                        self.jobs.insert(node, job);
                    }
                    Err(_) => self.waiting.push(node),
                }
            }
            break;
        }
    }
}

/// `Extract`: finds out which squares of which size are seen.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn view_terrains(
    mut terrains: Query<(
        Entity,
        &Terrain,
        &TerrainLand,
        &GlobalTransform,
        &InLevel,
        Option<&mut TerrainView>,
    )>,
    eye: crate::eye::Eye,
    time: Option<Res<FrameTime>>,
    jobs: Res<EngineJobs>,
    mut commands: Commands,
) {
    if terrains.is_empty() {
        return;
    }
    let ((at, wait), seen) = (eye.get(), eye.level());
    let seconds = time.map_or(0.0, |t| t.delta.as_secs_f32());
    for (entity, terrain, land, place, level, view) in &mut terrains {
        let eye_in = TerrainLand::inside(place, at);
        if *level != seen || !eye_in.is_finite() {
            continue;
        }
        if let Some(mut view) = view {
            view.update(land, terrain, &jobs, eye_in, seconds, wait);
        } else {
            let mut view = TerrainView::default();
            view.update(land, terrain, &jobs, eye_in, seconds, wait);
            commands.entity(entity).insert(view);
        }
    }
}
