//! What grows on landscapes: gives every [`Foliage`] a [`TerrainPlants`] to
//! ask and change, and a [`FoliageView`] with what is seen of it.
//!
//! ```
//! use quasar_components::{LoosePlant, Transform};
//! use quasar_math::Vec3;
//! use quasar_runtime::prelude::*;
//! use quasar_systems::foliage::{Foliage, TerrainPlants};
//! use quasar_systems::terrain::TerrainLand;
//!
//! /// Fells the tree in front of the woodcutter: it is gone for good, and
//! /// one that can fall over takes its place.
//! fn chop(
//!     mut lands: Query<(&TerrainLand, &Foliage, &mut TerrainPlants)>,
//!     mut commands: Commands,
//! ) {
//!     let (eye, ahead) = (Vec3::new(3.0, 1.7, 0.0), Vec3::NEG_Z);
//!     for (land, foliage, mut plants) in &mut lands {
//!         if let Some((tree, _)) = plants.cast_ray(land, eye, ahead, 2.5) {
//!             plants.remove(tree.id);
//!             let place = Transform {
//!                 translation: tree.at,
//!                 rotation: tree.turn,
//!                 scale: Vec3::splat(tree.size),
//!             };
//!             let kind = plants.kind(tree.id).unwrap().name.clone();
//!             let plants = foliage.plants.clone();
//!             commands.spawn((LoosePlant { plants, kind }, place));
//!         }
//!     }
//! }
//! # let _ = chop;
//! ```
use crate::files::Files;
use crate::terrain::{RestoredLand, TerrainLand};
use quasar_components::{AssetRoot, GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_jobs::{JobError, JobHandle};
use quasar_math::Vec3;
use quasar_runtime::EngineJobs;
use quasar_terrain::{Area, Land};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub use quasar_components::{Foliage, FoliageQuality, LoosePlant};
pub use quasar_terrain::{Plant, PlantId, PlantKind, PlantKinds, PlantShape, PlantSquare, Plants};

const RECHECK: Duration = Duration::from_secs(1);
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// Squares that are made at the same time, and those that the drawing thread
/// makes itself after a change.
const IN_FLIGHT: usize = 24;
const AT_ONCE: usize = 4;
/// How many squares lie between the eye and where a kind ends.
const SQUARES: f32 = 4.0;

/// The plants of the [`Foliage`] on the same entity. Ask them what stands
/// where, and change them with [`Plants::remove`], [`Plants::add`],
/// [`Plants::clear`] and [`Plants::sow`]; what is drawn and solid follows.
///
/// All places are in the terrain's space, as for [`TerrainLand`].
#[derive(Component)]
pub struct TerrainPlants {
    plants: Plants,
    from: Foliage,
    files: Vec<(PathBuf, Option<SystemTime>)>,
    looked: Instant,
    since: Option<Instant>,
    problems: Vec<String>,
    /// Where they were changed, in order.
    changed: Vec<PlantSquare>,
    forgotten: u64,
    id: u64,
}

impl Deref for TerrainPlants {
    type Target = Plants;
    fn deref(&self) -> &Plants {
        &self.plants
    }
}

impl DerefMut for TerrainPlants {
    fn deref_mut(&mut self) -> &mut Plants {
        &mut self.plants
    }
}

const REMEMBERED: usize = 4096;

impl TerrainPlants {
    /// Different each time they are made anew.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether it has a folder of its own for what changes while playing.
    #[cfg(feature = "saves")]
    pub(crate) fn saves_itself(&self) -> bool {
        !self.from.saves.is_empty()
    }

    /// Why files could not be used.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// How many changes there were.
    pub fn version(&self) -> u64 {
        self.forgotten + self.changed.len() as u64
    }

    /// Where they changed since a version, or `None` when that is too long
    /// ago to tell.
    pub fn changed_since(&self, version: u64) -> Option<&[PlantSquare]> {
        let from = version.checked_sub(self.forgotten)?;
        self.changed.get(from as usize..)
    }

    fn note(&mut self) {
        self.changed.extend(self.plants.take_changed());
        if self.changed.len() > REMEMBERED {
            let old = self.changed.len() - REMEMBERED / 2;
            self.changed.drain(..old);
            self.forgotten += old as u64;
        }
        if !self.from.saves.is_empty() {
            self.since.get_or_insert_with(Instant::now);
        }
    }

    /// Saves what was changed while playing, now.
    pub fn save(&mut self) -> Result<(), String> {
        self.since = None;
        if self.from.saves.is_empty() || !self.plants.has_unsaved() {
            return Ok(());
        }
        let folder = PathBuf::from(&self.from.saves);
        self.write(&folder)
    }

    /// Writes everything that was changed into the folder
    /// [`Foliage::changes`], which is what a tool does that edits the scene.
    pub fn write_changes(&mut self, root: &Path) -> Result<(), String> {
        if self.from.changes.is_empty() {
            return Err("the foliage has no folder for its changes".into());
        }
        let folder = root.join(&self.from.changes);
        let written = self.write(&folder);
        self.files = files_of(&self.from, root);
        written
    }

    fn write(&mut self, folder: &Path) -> Result<(), String> {
        let which = self.plants.take_unsaved();
        let written = self.plants.save(folder, &which);
        written.map_err(|e| format!("{}: {e}", folder.display()))
    }
}

fn files_of(foliage: &Foliage, root: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut files = Vec::new();
    if !foliage.plants.is_empty() {
        files.push(root.join(&foliage.plants));
    }
    if !foliage.changes.is_empty() {
        files.push(root.join(&foliage.changes));
        let folder = std::fs::read_dir(root.join(&foliage.changes));
        files.extend(folder.into_iter().flatten().flatten().map(|f| f.path()));
        files.sort_unstable();
    }
    let with_time = |f: PathBuf| {
        let time = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
        (f, time)
    };
    files.into_iter().map(with_time).collect()
}

/// The files of plants that were read (a resource).
#[derive(Resource, Default)]
pub struct PlantFiles(Files<Arc<PlantKinds>>, Option<Arc<PlantKinds>>);

impl PlantFiles {
    /// The kinds of a file, or the built-in ones without a name.
    pub fn get(&mut self, root: &Path, name: &str) -> Option<Arc<PlantKinds>> {
        if name.is_empty() {
            return Some(self.1.get_or_insert_default().clone());
        }
        let read = |text: &str| {
            let kinds = PlantKinds::from_json(text).map_err(|e| e.to_string())?;
            Ok(Arc::new(kinds))
        };
        self.0.get(root, name, "foliage", read).cloned()
    }
}

fn start(foliage: &Foliage, root: &Path, files: &mut PlantFiles) -> TerrainPlants {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut problems = Vec::new();
    let kinds = files.get(root, &foliage.plants).unwrap_or_else(|| {
        problems.push(format!("{} can't be used", foliage.plants));
        Arc::new(PlantKinds {
            format: 1,
            plants: Vec::new(),
        })
    });
    let mut plants = Plants::new(kinds, foliage.seed);
    if !foliage.changes.is_empty() {
        problems.extend(plants.load(&root.join(&foliage.changes)));
    }
    if !foliage.saves.is_empty() {
        problems.extend(plants.load(Path::new(&foliage.saves)));
    }
    set_amounts(&mut plants, foliage);
    for problem in &problems {
        eprintln!("foliage: {problem}");
    }
    TerrainPlants {
        plants,
        from: foliage.clone(),
        files: files_of(foliage, root),
        looked: Instant::now(),
        since: None,
        problems,
        changed: Vec::new(),
        forgotten: 0,
        id: NEXT.fetch_add(1, Ordering::Relaxed),
    }
}

fn set_amounts(plants: &mut Plants, foliage: &Foliage) {
    let kinds = plants.kinds().clone();
    for (k, kind) in kinds.plants.iter().enumerate() {
        plants.set_amount(k, foliage.amounts.get(&kind.name).copied().unwrap_or(1.0));
    }
}

/// `PreTick` and `Extract`, after the land: starts foliage, and takes in
/// changed files and settings.
#[allow(clippy::type_complexity)]
pub(crate) fn grow(
    mut all: Query<(
        Entity,
        &Foliage,
        Option<&mut TerrainPlants>,
        Option<&RestoredLand>,
    )>,
    orphans: Query<Entity, (With<TerrainPlants>, Without<Foliage>)>,
    restored: Query<Entity, With<RestoredLand>>,
    root: Res<AssetRoot>,
    mut files: ResMut<PlantFiles>,
    mut commands: Commands,
) {
    for entity in &restored {
        commands.entity(entity).remove::<RestoredLand>();
    }
    for entity in &orphans {
        commands
            .entity(entity)
            .remove::<(TerrainPlants, FoliageView)>();
    }
    for (entity, foliage, plants, restored) in &mut all {
        // One with other changes on the way starts over.
        let plants = plants.filter(|_| restored.is_none());
        let Some(mut plants) = plants else {
            let mut plants = start(foliage, &root.0, &mut files);
            for squares in restored.iter().flat_map(|r| &r.plants) {
                let wrong = plants.plants.restore(squares);
                wrong.iter().for_each(|w| eprintln!("foliage: saved: {w}"));
                plants.problems.extend(wrong);
            }
            plants.plants.take_changed();
            commands.entity(entity).insert(plants);
            continue;
        };
        if plants.plants.has_changed() {
            plants.note();
        }
        let same = |a: &Foliage, b: &Foliage| {
            let files = |f: &Foliage| (f.plants.clone(), f.changes.clone(), f.saves.clone());
            a.seed == b.seed && files(a) == files(b)
        };
        let mut again = !same(&plants.from, foliage);
        if !again && plants.looked.elapsed() >= RECHECK {
            let fresh = files_of(foliage, &root.0);
            let plants = plants.bypass_change_detection();
            plants.looked = Instant::now();
            again = fresh != plants.files && !plants.plants.has_unsaved();
        }
        if again {
            if let Err(e) = plants.save() {
                eprintln!("foliage: {e}");
            }
            *plants = start(foliage, &root.0, &mut files);
        }
        if plants.from != *foliage {
            set_amounts(&mut plants.plants, foliage);
            plants.from = foliage.clone();
        }
        if plants.since.is_some_and(|s| s.elapsed() >= SAVE_AFTER)
            && let Err(e) = plants.save()
        {
            eprintln!("foliage: {e}");
            plants.problems.push(e);
        }
    }
}

pub(crate) fn save_plants(mut all: Query<&mut TerrainPlants>) {
    for mut plants in &mut all {
        if let Err(e) = plants.save() {
            eprintln!("foliage: {e}");
        }
    }
}

/// Which square of ground, for which kind.
type Key = (u32, i32, i32);

/// The plants of one square, to be drawn.
#[derive(Clone, Debug)]
pub struct PlantTile {
    pub kind: usize,
    pub plants: Arc<Vec<Plant>>,
    /// The box they stand in, without how large they are.
    pub min: Vec3,
    pub max: Vec3,
}

fn tile_of(kind: usize, plants: Vec<Plant>) -> PlantTile {
    let far = Vec3::splat(f32::INFINITY);
    let (min, max) = plants
        .iter()
        .fold((far, -far), |(min, max), p| (min.min(p.at), max.max(p.at)));
    PlantTile {
        kind,
        plants: Arc::new(plants),
        min,
        max,
    }
}

/// What is seen of the [`Foliage`] on the same entity from the camera.
#[derive(Component, Default)]
pub struct FoliageView {
    tiles: BTreeMap<Key, PlantTile>,
    jobs: BTreeMap<Key, JobHandle<Vec<Plant>>>,
    /// Which plants and which version, and the same of the land.
    of: [(u64, u64); 2],
    missing: bool,
}

/// How wide the squares of a kind are: a part of how far it is seen.
fn wide(kind: &PlantKind) -> f32 {
    (kind.distance / SQUARES).clamp(4.0, 128.0)
}

fn square_of(kind: usize, rules: &PlantKind, (x, z): (i32, i32)) -> PlantSquare {
    let wide = wide(rules);
    PlantSquare {
        kind,
        from: [x as f32 * wide, z as f32 * wide],
        to: [(x + 1) as f32 * wide, (z + 1) as f32 * wide],
    }
}

impl FoliageView {
    /// The squares to draw.
    pub fn tiles(&self) -> impl Iterator<Item = &PlantTile> {
        self.tiles.values()
    }

    /// Whether some are still being made.
    pub fn is_loading(&self) -> bool {
        self.missing
    }

    fn clear(&mut self) {
        self.jobs.values().for_each(JobHandle::cancel);
        self.jobs.clear();
        self.tiles.clear();
    }

    /// Forgets what is not as it was. Returns the squares that were drawn.
    fn follow(&mut self, land: &TerrainLand, plants: &TerrainPlants) -> Vec<Key> {
        let now = [(plants.id(), plants.version()), (land.id(), land.version())];
        let before = std::mem::replace(&mut self.of, now);
        if now == before {
            return Vec::new();
        }
        let changes = (
            plants.changed_since(before[0].1),
            land.changed_since(before[1].1),
        );
        let same = now[0].0 == before[0].0 && now[1].0 == before[1].0;
        let ((Some(moved), Some(dug_up)), true) = (changes, same) else {
            self.clear();
            return Vec::new();
        };
        let kinds = &plants.kinds().plants;
        let dug = |square: &PlantSquare, area: &Area| {
            let area = area.grown(2);
            let at = |i: i32| i as f32 * land.spacing();
            square.from[0] <= at(area.to.0)
                && at(area.from.0) <= square.to[0]
                && square.from[1] <= at(area.to.1)
                && at(area.from.1) <= square.to[1]
        };
        let hit = |key: &Key| {
            let square = square_of(key.0 as usize, &kinds[key.0 as usize], (key.1, key.2));
            moved.iter().any(|m| m.touches(&square)) || dug_up.iter().any(|a| dug(&square, a))
        };
        self.jobs.retain(|key, job| {
            let stale = hit(key);
            if stale {
                job.cancel();
            }
            !stale
        });
        self.tiles.keys().filter(|k| hit(k)).copied().collect()
    }

    fn update(
        &mut self,
        land: &TerrainLand,
        plants: &TerrainPlants,
        jobs: &EngineJobs,
        eye: Vec3,
        quality: FoliageQuality,
        wait: bool,
    ) {
        let mut stale = self.follow(land, plants);
        let kinds = &plants.kinds().plants;
        let has_any: Vec<bool> = (0..kinds.len()).map(|k| plants.has_any(k)).collect();
        // Which there should be, the nearest first.
        let mut wanted: Vec<(f32, Key)> = Vec::new();
        for (k, kind) in kinds.iter().enumerate() {
            let far = kind.distance * quality.distance.clamp(0.0, 4.0);
            if !has_any[k] || far <= 0.0 {
                continue;
            }
            let wide = wide(kind);
            let at = |v: f32| (v / wide).floor() as i32;
            for z in at(eye.z - far)..=at(eye.z + far) {
                for x in at(eye.x - far)..=at(eye.x + far) {
                    let near = |v: f32, i: i32| {
                        let from = i as f32 * wide;
                        (from - v).max(v - from - wide).max(0.0)
                    };
                    let away = near(eye.x, x).hypot(near(eye.z, z));
                    if away <= far {
                        wanted.push((away, (k as u32, x, z)));
                    }
                }
            }
        }
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // One stays a bit longer, for a camera that goes back and forth.
        let near = |key: &Key| {
            let Some(kind) = kinds.get(key.0 as usize) else {
                return false;
            };
            let wide = wide(kind);
            let far = kind.distance * quality.distance.clamp(0.0, 4.0) + wide * 1.5;
            let middle = |i: i32| (i as f32 + 0.5) * wide;
            (middle(key.1) - eye.x).abs() < far + wide
                && (middle(key.2) - eye.z).abs() < far + wide
                && has_any[key.0 as usize]
        };
        self.tiles.retain(|key, _| near(key));
        self.jobs.retain(|key, job| {
            let stays = near(key);
            if !stays {
                job.cancel();
            }
            stays
        });
        if jobs.is_manual() {
            jobs.run_all();
        }
        let done: Vec<Key> = self
            .jobs
            .iter()
            .filter(|(_, job)| wait || job.status().is_finished())
            .map(|(key, _)| *key)
            .collect();
        for key in done {
            let job = self.jobs.remove(&key).expect("its key was there");
            if let Ok(plants) = job.wait() {
                self.tiles.insert(key, tile_of(key.0 as usize, plants));
                stale.retain(|k| *k != key);
            }
        }
        let mut at_once = if stale.is_empty() { 0 } else { AT_ONCE };
        self.missing = false;
        for (_, key) in wanted {
            let changed = stale.contains(&key);
            let is_shown = self.tiles.contains_key(&key);
            if self.jobs.contains_key(&key) {
                self.missing |= !is_shown;
                continue;
            }
            if is_shown && !changed {
                continue;
            }
            let square = square_of(key.0 as usize, &kinds[key.0 as usize], (key.1, key.2));
            if wait || (changed && at_once > 0) {
                at_once = at_once.saturating_sub(1);
                let made = plants.in_square(land, &square);
                self.tiles.insert(key, tile_of(square.kind, made));
                continue;
            }
            // An old one is shown until the new one is there.
            self.missing |= !changed;
            if self.jobs.len() >= IN_FLIGHT {
                if changed {
                    self.tiles.remove(&key);
                }
                continue;
            }
            let (plants, land): (Plants, Land) = (plants.plants.clone(), (**land).clone());
            let make = move |_: &_| Ok::<_, JobError>(plants.in_square(&land, &square));
            if let Ok(job) = jobs.spawn(make) {
                self.jobs.insert(key, job);
            }
        }
    }
}

/// `Extract`: finds out which plants are seen.
#[allow(clippy::type_complexity)]
pub(crate) fn view_foliage(
    mut all: Query<(
        Entity,
        &TerrainLand,
        &TerrainPlants,
        &GlobalTransform,
        &InLevel,
        Option<&mut FoliageView>,
    )>,
    eye: crate::eye::Eye,
    quality: Option<Res<FoliageQuality>>,
    jobs: Res<EngineJobs>,
    mut commands: Commands,
) {
    if all.is_empty() {
        return;
    }
    let quality = quality.map_or_else(FoliageQuality::default, |q| *q);
    let ((at, wait), seen) = (eye.get(), eye.level());
    for (entity, land, plants, place, level, view) in &mut all {
        let eye_in = TerrainLand::inside(place, at);
        if *level != seen || !eye_in.is_finite() {
            continue;
        }
        if let Some(mut view) = view {
            view.update(land, plants, &jobs, eye_in, quality, wait);
        } else {
            let mut view = FoliageView::default();
            view.update(land, plants, &jobs, eye_in, quality, wait);
            commands.entity(entity).insert(view);
        }
    }
}
