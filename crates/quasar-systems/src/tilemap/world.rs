//! Tile worlds that are only partly in memory: chunks are made, loaded,
//! saved and dropped around the viewers.
use super::*;
use quasar_components::{InLevel, Transform};
use quasar_ecs::message::MessageWriter;
use quasar_jobs::{JobError, JobHandle};
use quasar_tilemap::CHUNK_SIZE;
use quasar_world::{
    Budget, Cell, DirStore, Neighborhood, StoreWorker, StreamConfig, Streamer, TicketId, TicketKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Fills in the tiles of one chunk of a [`TileWorld`].
///
/// It runs on other threads and in no fixed order, so what it makes may
/// depend only on the chunk's place and the seed. A thing bigger than a chunk
/// is drawn whole into every chunk it touches: what falls outside of the one
/// at hand is passed over.
pub trait TileGenerator: Send + Sync + 'static {
    fn generate(&self, chunk: &mut TileChunk);
}

impl<F: Fn(&mut TileChunk) + Send + Sync + 'static> TileGenerator for F {
    fn generate(&self, chunk: &mut TileChunk) {
        self(chunk);
    }
}

type Make = Arc<dyn Fn(&TileWorld) -> Arc<dyn TileGenerator> + Send + Sync>;

/// The generators that [`TileWorld::generator`] can name (a resource).
#[derive(Resource, Clone, Default)]
pub struct TileGenerators(BTreeMap<String, Make>);

impl TileGenerators {
    /// Adds a generator. `make` is called once when a world starts and may
    /// work out what all chunks need, such as where the caves are.
    ///
    /// ```
    /// # use quasar_systems::tilemap::*;
    /// # let mut generators = TileGenerators::default();
    /// generators.add("flat", |world| {
    ///     let ground = 100 + (world.seed % 20) as i32;
    ///     move |chunk: &mut TileChunk| {
    ///         let (Some(layer), Some(dirt)) = (chunk.layer("blocks"), chunk.gid("tiles", 1))
    ///         else {
    ///             return;
    ///         };
    ///         for (x, y) in chunk.places() {
    ///             if y >= ground {
    ///                 chunk.set(layer, x, y, dirt);
    ///             }
    ///         }
    ///     }
    /// });
    /// ```
    pub fn add<G: TileGenerator>(
        &mut self,
        name: impl Into<String>,
        make: impl Fn(&TileWorld) -> G + Send + Sync + 'static,
    ) {
        let make: Make = Arc::new(move |world| Arc::new(make(world)));
        self.0.insert(name.into(), make);
    }

    /// The names of all generators.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

/// A chunk of a [`TileWorld`] is there now: the time to put creatures and
/// things in it.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileChunkLoaded {
    pub map: Entity,
    /// In chunks of [`CHUNK_SIZE`] tiles.
    pub at: (i32, i32),
    /// It was made by the generator just now, not loaded from what was
    /// changed before.
    pub fresh: bool,
}

/// A chunk of a [`TileWorld`] is no longer there.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileChunkUnloaded {
    pub map: Entity,
    pub at: (i32, i32),
}

/// How a [`TileWorld`] is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileWorldStats {
    /// Chunks in memory.
    pub loaded: usize,
    /// Chunks on their way.
    pub loading: usize,
    /// How often the game had to wait, because a viewer was about to be where
    /// nothing was loaded yet.
    pub waits: u64,
}

/// The level name that chunks are saved under.
const LEVEL: &str = "chunks";
/// Tiles around a viewer that the game waits for.
const NEAR: i32 = 12;
/// How far in tiles a viewer goes past a chunk's edge before what is loaded
/// follows, so that walking to and fro on an edge costs nothing.
const SLACK: i32 = 6;
/// The furthest that chunks are loaded, in chunks.
const FURTHEST: u32 = 64;
/// Chunks put into the grid in one tick, besides those waited for.
const ARRIVALS: usize = 6;
/// Changed chunks are saved this long after the first change.
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// What could not be saved is tried again this often.
const RETRY_EVERY: Duration = Duration::from_secs(2);

/// Writes a folder of chunks.
type Worker = Arc<StoreWorker<DirStore>>;

/// Where changed chunks are kept.
#[derive(Clone)]
enum Store {
    Folder(Worker),
    Memory(Arc<Mutex<Kept>>),
}

/// Changed chunks, each with a number that no other change has.
type Kept = BTreeMap<(i32, i32), (TileChunk, u64)>;

/// The chunks that were changed when the game was saved, as texts of
/// [`write_chunks`].
#[derive(Component)]
pub(crate) struct RestoredChunks(pub Vec<String>);

/// Chunks as one readable text.
#[cfg(feature = "saves")]
pub(crate) fn write_chunks(chunks: &[((i32, i32), TileChunk)]) -> Result<String, String> {
    let mut all = BTreeMap::new();
    for ((x, y), chunk) in chunks {
        let chunk: serde_json::Value =
            serde_json::from_str(&chunk.to_json()).map_err(|e| e.to_string())?;
        all.insert(format!("{x},{y}"), chunk);
    }
    serde_json::to_string_pretty(&all).map_err(|e| e.to_string())
}

/// Reads what [`write_chunks`] wrote into chunks like those of `blank`.
fn read_chunks(text: &str, blank: &Grid, kept: &mut Kept) -> Result<(), String> {
    let all: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(text).map_err(|e| e.to_string())?;
    for (at, saved) in all {
        let place = at.split_once(',');
        let place = place.and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
        let place = place.ok_or_else(|| format!("{at} is no place"))?;
        let mut chunk = blank.chunk(place);
        chunk
            .read_json(&saved.to_string())
            .map_err(|e| format!("chunk {at}: {e}"))?;
        chunk.join();
        kept.insert(place, (chunk, next_id()));
    }
    Ok(())
}

/// What it takes to make or load a chunk on any thread.
struct Maker {
    store: Store,
    generator: Option<Arc<dyn TileGenerator>>,
    /// The map as in its file.
    map: Grid,
    /// The same without tiles.
    blank: Grid,
}

struct Made {
    chunk: TileChunk,
    fresh: bool,
    problem: Option<String>,
    /// Its file can't be read. It is left as it is, for someone to mend.
    broken: bool,
}

impl Maker {
    fn make(&self, at: (i32, i32)) -> Made {
        let mut chunk = self.blank.chunk(at);
        let mut problem = None;
        match &self.store {
            Store::Memory(kept) => {
                if let Some((chunk, _)) = kept.lock().expect("kept chunks").get(&at) {
                    return Made {
                        chunk: chunk.clone(),
                        fresh: false,
                        problem,
                        broken: false,
                    };
                }
            }
            Store::Folder(worker) => {
                let read = worker
                    .read_now(LEVEL, cell(at))
                    .map_err(|e| e.to_string())
                    .and_then(|saved| {
                        let Some(saved) = saved else { return Ok(false) };
                        let bytes = saved.bytes();
                        let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                        chunk.read_json(text).map_err(|e| e.to_string())?;
                        Ok(true)
                    });
                match read {
                    Ok(true) => {
                        chunk.join();
                        return Made {
                            chunk,
                            fresh: false,
                            problem,
                            broken: false,
                        };
                    }
                    Ok(false) => {}
                    Err(e) => problem = Some(format!("the saved chunk {at:?} can't be read: {e}")),
                }
            }
        }
        let broken = problem.is_some();
        if let Some(generator) = &self.generator {
            generator.generate(&mut chunk);
        }
        chunk.lay_over(&self.map);
        chunk.join();
        if problem.is_none() {
            problem = chunk
                .problem()
                .map(|p| format!("the generator, at chunk {at:?}: {p}"));
        }
        Made {
            chunk,
            fresh: true,
            problem,
            broken,
        }
    }
}

struct Viewer {
    cell: (i32, i32),
    radius: u32,
    ticket: TicketId,
}

/// What is loaded of the [`TileWorld`] on the same entity. The tiles
/// themselves are in its [`TileGrid`].
#[derive(Component)]
pub struct TileWorldState {
    world: TileWorld,
    maker: Arc<Maker>,
    streamer: Streamer,
    tick: u64,
    viewers: BTreeMap<Entity, Viewer>,
    jobs: BTreeMap<(i32, i32), JobHandle<Made>>,
    /// Changed since they were last saved.
    unsaved: BTreeMap<(i32, i32), TileChunk>,
    since: Option<Instant>,
    /// The worker of the world's folder, if it has one, and those of folders
    /// it had before that are not saved yet.
    folders: Vec<(String, Worker)>,
    /// When something could not be saved.
    failed_at: Option<Instant>,
    broken: BTreeSet<(i32, i32)>,
    problems: Vec<String>,
    stats: TileWorldStats,
}

fn cell((x, y): (i32, i32)) -> Cell {
    Cell::new(x, y, 0)
}

/// The chunks that a square of tiles touches.
fn around((x, y): (i32, i32), range: i32) -> impl Iterator<Item = (i32, i32)> {
    let part = |v: i32| v.div_euclid(CHUNK_SIZE);
    let columns = part(x.saturating_sub(range))..=part(x.saturating_add(range));
    let rows = part(y.saturating_sub(range))..=part(y.saturating_add(range));
    rows.flat_map(move |y| columns.clone().map(move |x| (x, y)))
}

impl TileWorldState {
    fn new(
        world: &TileWorld,
        map: &Grid,
        generators: &TileGenerators,
        restored: Option<&RestoredChunks>,
        mut folders: Vec<(String, Worker)>,
    ) -> Self {
        let mut problems = Vec::new();
        let end = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let size = match world.size {
            [0, _] | [_, 0] => None,
            [w, h] => Some([end(w), end(h)]),
        };
        let generator = generators.0.get(&world.generator).map(|g| g(world));
        if generator.is_none() && !world.generator.is_empty() {
            problems.push(format!("no generator is called {}", world.generator));
        }
        let blank = map.open(size);
        // One worker for each folder, which also knows what isn't saved yet.
        let known = folders.iter().find(|(path, _)| *path == world.saves);
        let folder = match known {
            Some((_, worker)) => Some(Ok(worker.clone())),
            None => (!world.saves.is_empty()).then(|| {
                let store = DirStore::new(&world.saves).with_extension("json");
                let worker = Arc::new(StoreWorker::named(store, "tile worlds")?);
                folders.push((world.saves.clone(), worker.clone()));
                std::io::Result::Ok(worker)
            }),
        };
        let store = match folder {
            Some(Ok(worker)) => Store::Folder(worker),
            other => {
                if let Some(Err(e)) = other {
                    problems.push(format!("nothing will be saved: {e}"));
                }
                let mut kept = Kept::new();
                for text in restored.iter().flat_map(|r| &r.0) {
                    if let Err(e) = read_chunks(text, &blank, &mut kept) {
                        problems.push(format!("saved tiles can't be read: {e}"));
                    }
                }
                Store::Memory(Arc::new(Mutex::new(kept)))
            }
        };
        let config = StreamConfig {
            budget: Budget {
                loads_per_update: 32,
                unloads_per_update: 16,
                max_in_flight: 96,
                ..Budget::default()
            },
            ..StreamConfig::new(Neighborhood::Plane, FURTHEST, 0)
        };
        for problem in &problems {
            eprintln!("tile worlds: {problem}");
        }
        Self {
            world: world.clone(),
            maker: Arc::new(Maker {
                store,
                generator,
                map: map.clone(),
                blank,
            }),
            streamer: Streamer::new(config),
            tick: 0,
            viewers: BTreeMap::new(),
            jobs: BTreeMap::new(),
            unsaved: BTreeMap::new(),
            since: None,
            folders,
            failed_at: None,
            broken: BTreeSet::new(),
            problems,
            stats: TileWorldStats::default(),
        }
    }

    pub fn stats(&self) -> TileWorldStats {
        self.stats
    }

    /// What went wrong so far.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    fn problem(&mut self, problem: String) {
        // A mistake in the generator would come back for every chunk.
        if self.problems.len() < 32 && !self.problems.contains(&problem) {
            eprintln!("tile worlds: {problem}");
            self.problems.push(problem);
        }
    }

    /// Remembers what the game changed in the grid.
    fn note(&mut self, grid: &mut Grid) {
        for at in grid.take_changed() {
            if grid.is_loaded(at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE) {
                self.unsaved.insert(at, grid.chunk(at));
                self.since.get_or_insert_with(Instant::now);
            }
        }
    }

    fn save_chunk(&mut self, at: (i32, i32), chunk: TileChunk) {
        if self.broken.contains(&at) {
            self.problem(format!(
                "chunk {at:?} is not saved, because its file can't be read"
            ));
            return;
        }
        match &self.maker.store {
            Store::Folder(worker) => {
                worker.save_with(LEVEL, cell(at), move || chunk.to_json().into_bytes())
            }
            Store::Memory(kept) => {
                let mut kept = kept.lock().expect("kept chunks");
                kept.insert(at, (chunk, next_id()));
            }
        }
    }

    /// Sends what changed to the store.
    fn save(&mut self) {
        self.since = None;
        for (at, chunk) in std::mem::take(&mut self.unsaved) {
            self.save_chunk(at, chunk);
        }
    }

    /// All chunks that were ever changed, for a save of the game, each with a
    /// number that is another one after every change. None when the world has
    /// a folder of its own for them.
    #[cfg(feature = "saves")]
    pub(crate) fn changed(&mut self, grid: &mut TileGrid) -> Option<Kept> {
        self.note(&mut grid.grid);
        if matches!(self.maker.store, Store::Memory(_)) {
            self.save();
        }
        match &self.maker.store {
            Store::Folder(_) => None,
            Store::Memory(kept) => Some(kept.lock().expect("kept chunks").clone()),
        }
    }

    /// Waits until everything that was changed is in its file, also what could
    /// not be saved before. On an error the changes are kept: they are tried
    /// again every few seconds, and by the next call.
    ///
    /// Call it before you remove the world or its entity, and keep them until
    /// it works, or the player has agreed to lose the rest.
    pub fn flush(&mut self) -> Result<(), String> {
        self.save();
        self.take_errors();
        let results: Vec<_> = (self.folders.iter()).map(|(_, w)| w.flush()).collect();
        self.take_errors();
        results.into_iter().collect()
    }

    /// How many changed chunks could not be saved so far.
    /// [`problems`](Self::problems) says why.
    pub fn not_saved(&self) -> usize {
        let failed = self.folders.iter().map(|(_, w)| w.failed_writes().len());
        failed.sum()
    }

    /// Gives up the changes that could not be saved ([`not_saved`](Self::not_saved)).
    /// Their files stay as they are, and so do the tiles that are loaded.
    pub fn forget_not_saved(&mut self) {
        for (_, worker) in &self.folders {
            worker.forget_failed();
        }
    }

    /// Tells what went wrong while saving.
    fn take_errors(&mut self) {
        let errors: Vec<_> = (self.folders.iter())
            .flat_map(|(_, worker)| worker.take_errors())
            .collect();
        for (level, c, e) in errors {
            self.problem(if level.is_empty() {
                format!("the saved chunks may not be on the disk yet: {e}")
            } else {
                format!("chunk {:?} was not saved: {e}", (c.x, c.y))
            });
        }
    }

    /// Tries again what could not be saved, now and then.
    fn retry(&mut self) {
        self.take_errors();
        // A folder from before is done once it is saved.
        let now = &self.world.saves;
        (self.folders)
            .retain(|(path, w)| path == now || !w.is_idle() || !w.failed_writes().is_empty());
        if self.not_saved() == 0 {
            self.failed_at = None;
        } else if self.failed_at.get_or_insert_with(Instant::now).elapsed() >= RETRY_EVERY {
            self.failed_at = None;
            for (_, worker) in &self.folders {
                worker.retry_failed();
            }
        }
    }

    /// Moves the viewers' tickets to where they are, in tiles.
    fn follow(&mut self, viewers: &[(Entity, u32, (i32, i32))]) {
        let gone: Vec<_> = self
            .viewers
            .keys()
            .filter(|e| viewers.iter().all(|(v, ..)| v != *e))
            .copied()
            .collect();
        for e in gone {
            let old = self.viewers.remove(&e).expect("its key was there");
            self.streamer.remove_ticket(old.ticket);
        }
        for &(e, range, (x, y)) in viewers {
            let radius = range
                .saturating_add(SLACK as u32)
                .div_ceil(CHUNK_SIZE as u32)
                .min(FURTHEST);
            if let Some(old) = self.viewers.get(&e) {
                let inside = |v: i32, c: i32| {
                    let start = c * CHUNK_SIZE;
                    (start - SLACK..start + CHUNK_SIZE + SLACK).contains(&v)
                };
                if old.radius == radius && inside(x, old.cell.0) && inside(y, old.cell.1) {
                    continue;
                }
                self.streamer.remove_ticket(old.ticket);
            }
            let at = (x.div_euclid(CHUNK_SIZE), y.div_euclid(CHUNK_SIZE));
            let kind = TicketKind::new("viewer");
            let ticket = self.streamer.add_source(kind, cell(at), radius);
            let viewer = Viewer {
                cell: at,
                radius,
                ticket,
            };
            self.viewers.insert(e, viewer);
        }
    }

    /// An empty chunk, which is better than asking for ever.
    fn failed(&mut self, at: (i32, i32), e: &JobError) -> Made {
        self.problem(format!("the generator, at chunk {at:?}: {e}"));
        Made {
            chunk: self.maker.blank.chunk(at),
            fresh: true,
            problem: None,
            broken: true,
        }
    }

    /// Puts chunks from another computer in, as [`write_chunks`] wrote them.
    #[cfg(feature = "multiplayer")]
    pub(crate) fn put(&mut self, grid: &mut TileGrid, text: &str) -> Result<(), String> {
        let mut new = Kept::new();
        read_chunks(text, &self.maker.blank, &mut new)?;
        let Store::Memory(kept) = &self.maker.store else {
            return Err("a shared `TileWorld` can't have a folder of its own".into());
        };
        for (at, (chunk, number)) in new {
            if grid.grid.has_chunk(at) {
                grid.grid.insert_chunk(chunk.clone());
            }
            let mut kept = kept.lock().expect("kept chunks");
            kept.insert(at, (chunk, number));
        }
        Ok(())
    }

    fn arrive(&mut self, grid: &mut Grid, at: (i32, i32), mut made: Made) -> bool {
        if let Store::Memory(kept) = &self.maker.store
            && let Some((chunk, _)) = kept.lock().expect("kept chunks").get(&at)
        {
            // It may have come while this one was made.
            made.chunk = chunk.clone();
            made.fresh = false;
        }
        self.streamer.complete(cell(at), made.chunk.bytes() as u64);
        if let Some(problem) = made.problem {
            self.problem(problem);
        }
        if made.broken {
            self.broken.insert(at);
        }
        grid.insert_chunk(made.chunk);
        made.fresh
    }
}

impl Drop for TileWorldState {
    fn drop(&mut self) {
        self.save();
        for (path, worker) in &self.folders {
            if let Err(e) = worker.flush() {
                eprintln!("tile worlds: not everything is saved in {path}: {e}");
            }
        }
    }
}

fn ends(size: Option<[i32; 2]>, (x, y): (i32, i32)) -> bool {
    size.is_some_and(|[w, h]| {
        x < 0 || y < 0 || x > (w - 1).div_euclid(CHUNK_SIZE) || y > (h - 1).div_euclid(CHUNK_SIZE)
    })
}

/// Where an entity is right now. Its `GlobalTransform` is from the last tick,
/// and one that was just spawned has none.
fn place_of(places: &Query<(&Transform, Option<&ChildOf>)>, entity: Entity) -> GlobalTransform {
    let mut place = GlobalTransform::default();
    let mut next = Some(entity);
    while let Some((transform, parent)) = next.and_then(|e| places.get(e).ok()) {
        place.0 = transform.affine() * place.0;
        next = parent.map(ChildOf::parent);
    }
    place
}

/// `PreTick`, after the maps are loaded: brings chunks in and out around the
/// viewers.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn stream_tile_worlds(
    generators: Res<TileGenerators>,
    jobs: Res<EngineJobs>,
    mut worlds: Query<(
        Entity,
        &TileMap,
        &TileWorld,
        &mut TileGrid,
        Option<&mut TileWorldState>,
        Option<&RestoredChunks>,
        Option<&InLevel>,
    )>,
    viewers: Query<(Entity, &TileViewer, Option<&InLevel>)>,
    places: Query<(&Transform, Option<&ChildOf>)>,
    orphans: Query<
        Entity,
        (
            With<TileWorldState>,
            Or<(Without<TileWorld>, Without<TileGrid>)>,
        ),
    >,
    mut loaded: MessageWriter<TileChunkLoaded>,
    mut unloaded: MessageWriter<TileChunkUnloaded>,
    mut commands: Commands,
) {
    for e in &orphans {
        // Without its world, what is left of the grid is of no use; it is
        // loaded again as a plain map.
        commands.entity(e).remove::<(TileWorldState, TileGrid)>();
    }
    let level_of = |level: Option<&InLevel>| level.copied().unwrap_or_default();
    for (entity, map, world, mut grid, state, restored, level) in &mut worlds {
        let level = level_of(level);
        if restored.is_some() {
            commands.entity(entity).remove::<RestoredChunks>();
        }
        let place = place_of(&places, entity);
        let Some(mut state) = state else {
            let state = TileWorldState::new(world, &grid.grid, &generators, restored, Vec::new());
            grid.grid = state.maker.blank.clone();
            commands.entity(entity).insert(state);
            // The first chunks come in the same tick.
            commands.run_system_cached(first_chunks);
            continue;
        };
        let state = &mut *state;
        if state.world != *world || !grid.is_open() || restored.is_some() {
            // Another world, or the map's file was changed.
            if grid.has_changed() {
                state.note(&mut grid.grid);
            }
            let base = if grid.is_open() {
                state.maker.map.clone()
            } else {
                grid.grid.clone()
            };
            let gone: Vec<_> = grid.loaded().collect();
            unloaded.write_batch(
                gone.into_iter()
                    .map(|at| TileChunkUnloaded { map: entity, at }),
            );
            let flushed = state.flush();
            // What could not be saved goes on being tried.
            let folders = std::mem::take(&mut state.folders);
            *state = TileWorldState::new(world, &base, &generators, restored, folders);
            if let Err(e) = flushed {
                state.problem(format!("not everything was saved: {e}"));
            }
            grid.grid = state.maker.blank.clone();
        }
        let around_whom: Vec<_> = viewers
            .iter()
            .filter(|(.., other)| level_of(*other) == level)
            .map(|(e, viewer, _)| {
                let at = place_of(&places, e).translation();
                (e, viewer.range, grid.tile_at(map, &place, at))
            })
            .collect();
        let mut arrived = Vec::new();
        let mut gone = Vec::new();
        step(
            state,
            &mut grid,
            &jobs,
            &around_whom,
            &mut arrived,
            &mut gone,
        );
        loaded.write_batch(arrived.into_iter().map(|(at, fresh)| TileChunkLoaded {
            map: entity,
            at,
            fresh,
        }));
        unloaded.write_batch(
            gone.into_iter()
                .map(|at| TileChunkUnloaded { map: entity, at }),
        );
    }
}

/// Runs [`stream_tile_worlds`] again for worlds that have just started.
fn first_chunks(world: &mut World) {
    let _ = world.run_system_cached(stream_tile_worlds);
}

fn step(
    state: &mut TileWorldState,
    grid: &mut Mut<TileGrid>,
    jobs: &EngineJobs,
    viewers: &[(Entity, u32, (i32, i32))],
    arrived: &mut Vec<((i32, i32), bool)>,
    gone: &mut Vec<(i32, i32)>,
) {
    if grid.has_changed() {
        state.note(&mut grid.bypass_change_detection().grid);
    }
    state.follow(viewers);
    state.tick += 1;
    let plan = state.streamer.update(state.tick);
    for c in plan.unload {
        let at = (c.x, c.y);
        if let Some(job) = state.jobs.remove(&at) {
            job.cancel();
        }
        if !grid.is_open() || !grid.has_chunk(at) {
            continue;
        }
        if let Some(chunk) = state.unsaved.remove(&at) {
            state.save_chunk(at, chunk);
        }
        grid.grid.remove_chunk(at);
        gone.push(at);
    }
    let size = state.maker.blank.size();
    for c in plan.load {
        let at = (c.x, c.y);
        if ends(size, at) || grid.has_chunk(at) {
            state.streamer.complete(c, 0);
            continue;
        }
        let maker = state.maker.clone();
        match jobs.spawn(move |_| Ok::<_, JobError>(maker.make(at))) {
            Ok(job) => {
                state.jobs.insert(at, job);
            }
            // The pool is full; it is asked for again.
            Err(_) => state.streamer.fail(c),
        }
    }
    if jobs.is_manual() {
        jobs.run_all();
    }
    // Nobody may fall through ground that is not there yet.
    let mut near = BTreeSet::new();
    for &(_, range, at) in viewers {
        near.extend(around(at, NEAR.min(range as i32)));
    }
    let mut waited = false;
    for at in near {
        if grid.has_chunk(at) || ends(size, at) {
            continue;
        }
        let made = match state.jobs.remove(&at) {
            Some(job) => {
                waited |= !job.status().is_finished();
                job.wait().unwrap_or_else(|e| state.failed(at, &e))
            }
            None => {
                waited = true;
                state.maker.make(at)
            }
        };
        let fresh = state.arrive(&mut grid.grid, at, made);
        arrived.push((at, fresh));
    }
    state.stats.waits += u64::from(waited);
    let done: Vec<_> = state
        .jobs
        .iter()
        .filter(|(_, job)| job.status().is_finished())
        .map(|(at, _)| *at)
        .take(ARRIVALS)
        .collect();
    for at in done {
        let job = state.jobs.remove(&at).expect("its key was there");
        let made = match job.try_take() {
            Some(Ok(made)) => made,
            Some(Err(e)) => state.failed(at, &e),
            None => continue,
        };
        let fresh = state.arrive(&mut grid.grid, at, made);
        arrived.push((at, fresh));
    }
    if state.since.is_some_and(|s| s.elapsed() >= SAVE_AFTER) {
        state.save();
    }
    state.retry();
    state.stats.loaded = grid.loaded().count();
    state.stats.loading = state.jobs.len();
}

/// `Shutdown`: everything that was changed is in its file.
pub(super) fn save_tile_worlds(mut worlds: Query<(&mut TileGrid, &mut TileWorldState)>) {
    for (mut grid, mut state) in &mut worlds {
        state.note(&mut grid.bypass_change_detection().grid);
        if let Err(e) = state.flush() {
            state.problem(format!("not everything was saved: {e}"));
        }
    }
}
