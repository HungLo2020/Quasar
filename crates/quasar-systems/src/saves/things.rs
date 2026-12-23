//! Things that the game saves and loads itself, when it wants.
use super::format::Folder;
use super::record::{self, Placer, Record};
use super::{SaveFormat, SaveInfo, SavePart, Setup, Slots, in_background, wait};
use quasar_components::level::level_name;
use quasar_components::position::catch_up;
use quasar_components::{GlobalTransform, InLevel, Origins, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_jobs::JobHandle;
use quasar_math::DVec3;
use quasar_runtime::EngineJobs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a save that failed waits before it is tried again.
const PAUSE: Duration = Duration::from_secs(5);
/// The highest ID that was given to an entity, among the details of a save.
const LAST_ID: &str = "last_id";

/// Where a saved thing is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThingPlace {
    /// The name of its level; none for the main one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub at: DVec3,
    /// How far its voxel grids reach from there, at most.
    pub reach: f64,
}

/// What a save changes: see [`ThingSaves::save`]. All of it is saved, or
/// none.
#[derive(Clone, Debug, Default)]
pub struct Commit {
    things: Vec<Entity>,
    gone: Vec<GameUuid>,
    files: BTreeMap<String, Option<Vec<u8>>>,
}

impl Commit {
    pub fn new() -> Self {
        Self::default()
    }

    /// A thing as it is now, with everything below it.
    pub fn put(mut self, thing: Entity) -> Self {
        self.things.push(thing);
        self
    }

    /// A thing that is not to be in the save any more.
    pub fn remove(mut self, thing: GameUuid) -> Self {
        self.gone.push(thing);
        self
    }

    /// A file of the game's own, for [`ThingSaves::read_file`]. `name` may
    /// have folders in it.
    pub fn file(mut self, name: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.files.insert(name.into(), Some(bytes));
        self
    }

    /// Takes a file of the game's own out again.
    pub fn remove_file(mut self, name: impl Into<String>) -> Self {
        self.files.insert(name.into(), None);
        self
    }
}

/// What came of saving and loading: see [`ThingSaves::update`].
#[derive(Clone, Debug, PartialEq)]
pub enum ThingNews {
    /// What [`ThingSaves::save`] returned this number for is on the disk.
    Saved(u64),
    /// Something could not be written. The save before is still there, and
    /// this one is tried again.
    SaveFailed(String),
    /// A thing is in the world again. `problems` says what of it could not
    /// be read.
    Loaded {
        id: GameUuid,
        entity: Entity,
        problems: Vec<String>,
    },
    /// A thing could not be loaded. It stays in the save.
    LoadFailed { id: GameUuid, problem: String },
}

/// A file that is to be written, or to go.
enum Piece {
    Thing(SavePart, Box<Record>),
    #[cfg(feature = "voxel")]
    Blocks(SavePart, quasar_voxel_world::live::VoxelSnapshot),
    Bytes(Vec<u8>),
    Gone,
}

impl Piece {
    /// Works out its bytes, if that has not been done. On a mistake it stays
    /// as it was.
    fn ready(&mut self, format: &dyn SaveFormat) -> Result<(), String> {
        let bytes = match self {
            Self::Thing(part, record) => {
                let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
                Some(format.write(part, text + "\n")?)
            }
            #[cfg(feature = "voxel")]
            Self::Blocks(part, blocks) => {
                let changes = blocks.changes();
                // What is empty needs no file.
                let has = !changes.is_empty();
                has.then(|| format.write_blocks(part, &changes))
                    .transpose()?
            }
            Self::Bytes(_) | Self::Gone => return Ok(()),
        };
        *self = bytes.map_or(Self::Gone, Self::Bytes);
        Ok(())
    }
}

/// What was noted for one save, by the names of the files.
#[derive(Default)]
struct Batch {
    numbers: Vec<u64>,
    pieces: BTreeMap<String, Piece>,
    things: BTreeSet<GameUuid>,
    last_id: u64,
}

struct Writing {
    /// Stays here until it is on the disk.
    batch: Arc<Mutex<Batch>>,
    job: JobHandle<Result<PathBuf, String>>,
}

#[cfg(feature = "voxel")]
type Blocks = quasar_voxel_world::live::VoxelChanges;
#[cfg(not(feature = "voxel"))]
type Blocks = ();

type Read = Result<(Record, BTreeMap<String, Vec<Blocks>>), String>;

struct Known {
    place: ThingPlace,
    /// Its voxel grids, by their names in the save.
    grids: Vec<String>,
}

/// Things that the game saves and loads itself, one or a few at a time and
/// whenever it wants, in a slot of their own: ships, vehicles, anything with
/// [voxel grids](quasar_components::voxel::VoxelWorld::whole) or without.
///
/// Everything [`Persistent`](super::Persistent) is saved with the whole game
/// by [`Saves`](super::Saves). Don't mark what is saved here. It needs the
/// [`SavesPlugin`](super::SavesPlugin), whose format, version and upgrades
/// count here too.
///
/// ```
/// # use quasar_components::ComponentsPlugin;
/// # use quasar_runtime::prelude::*;
/// # use quasar_systems::saves::{Commit, SavesPlugin, Slots, ThingNews, ThingSaves};
/// # let folder = tempfile::tempdir().unwrap();
/// # let mut app = App::new();
/// # app.add_plugins((ComponentsPlugin, SavesPlugin::new(folder.path().join("saves"))));
/// # let world = app.world_mut();
/// // The world that the player picked, with other files of the game in it.
/// let slots = Slots::new(folder.path().join("worlds")).in_place(".quasar");
/// let mut things = ThingSaves::open(world, slots, "north")?;
///
/// let cart = world.spawn(Name::new("cart")).id();
/// things.save(world, Commit::new().put(cart).file("score", vec![3]))?;
/// // It is noted: the game can go on, or take the cart out of the world.
/// world.despawn(cart);
/// // In every tick:
/// for news in things.update(world) {
///     assert_eq!(news, ThingNews::Saved(1));
/// }
///
/// let (id, _place) = things.things().next().expect("just saved");
/// things.load(id);
/// let news = things.update(world);
/// assert!(matches!(news[..], [ThingNews::Loaded { .. }]));
/// # Ok::<(), String>(())
/// ```
pub struct ThingSaves {
    slots: Slots,
    slot: String,
    /// The folder of the last save.
    base: Option<PathBuf>,
    things: BTreeMap<GameUuid, Known>,
    /// The parts of each grid that have a file, or will have one.
    grids: BTreeMap<String, BTreeSet<[i32; 2]>>,
    /// Files of the game's own on the disk.
    files: BTreeSet<String>,
    /// Those, and the ones that were noted since.
    noted: BTreeSet<String>,
    problems: Vec<String>,
    number: u64,
    waiting: Option<Batch>,
    writing: Option<Writing>,
    not_before: Option<Instant>,
    asked: Vec<GameUuid>,
    reading: Vec<(GameUuid, JobHandle<Read>)>,
}

fn grid_file(name: &str, at: [i32; 2]) -> SavePart {
    SavePart::Blocks {
        world: name.to_owned(),
        at,
    }
}

impl ThingSaves {
    /// Opens the things in a slot, or starts it. What a stopped program left
    /// half done is finished or dropped here, so files of the game's own
    /// that belong to the save are best opened after this.
    pub fn open(
        world: &mut World,
        slots: impl Into<Slots>,
        slot: impl Into<String>,
    ) -> Result<Self, String> {
        let (slots, slot) = (slots.into(), slot.into());
        let setup = world.get_resource::<Setup>();
        let setup = setup.ok_or("the game has no SavesPlugin")?.clone();
        let format = &setup.format;
        let saved = slots.newest(&slot).map_err(|e| e.to_string())?;
        if saved.is_none() && slots.is_damaged(&slot).map_err(|e| e.to_string())? {
            return Err(format!("the save \"{slot}\" is damaged"));
        }
        let mut open = Self {
            slots,
            slot,
            base: None,
            things: BTreeMap::new(),
            grids: BTreeMap::new(),
            files: BTreeSet::new(),
            noted: BTreeSet::new(),
            problems: Vec::new(),
            number: 0,
            waiting: None,
            writing: None,
            not_before: None,
            asked: Vec::new(),
            reading: Vec::new(),
        };
        let Some(saved) = saved else {
            return Ok(open);
        };
        if saved.info.version > setup.upgrades.version {
            return Err(format!(
                "\"{}\" was saved by a newer version of the game ({}, this is {})",
                open.slot, saved.info.version, setup.upgrades.version
            ));
        }
        let picture = saved.picture();
        let folder = saved.path.clone().into();
        let last_id = saved.info.details.get(LAST_ID).and_then(|v| v.as_u64());
        for file in saved.info.files.keys() {
            match format.0.part(file) {
                Some(SavePart::Thing { id }) => {
                    let text = format.text(&folder, &SavePart::Thing { id }.file());
                    let record = text.and_then(|text| {
                        let record = serde_json::from_str::<Record>(&text);
                        record.map_err(|e| format!("{file}: {e}"))
                    });
                    let record = match record {
                        Ok(record) => record,
                        Err(e) => {
                            eprintln!("saves: {}: {e}", open.slot);
                            open.problems.push(e);
                            continue;
                        }
                    };
                    let known = Known {
                        place: record.place.unwrap_or_default(),
                        grids: record.grids,
                    };
                    open.things.insert(id, known);
                }
                Some(SavePart::Blocks { world, at }) => {
                    open.grids.entry(world).or_default().insert(at);
                }
                _ if picture.as_ref() == Some(&saved.path.join(file)) => {}
                _ => {
                    open.files.insert(file.clone());
                }
            }
        }
        world
            .resource_mut::<Uuids>()
            .skip_to(last_id.unwrap_or_default());
        open.noted = open.files.clone();
        open.base = Some(saved.path);
        Ok(open)
    }

    /// Everything that is saved here or about to be, and where it is: to
    /// find what has to be [loaded](Self::load).
    pub fn things(&self) -> impl Iterator<Item = (GameUuid, &ThingPlace)> {
        self.things.iter().map(|(id, known)| (*id, &known.place))
    }

    /// Why some things of the save are not among [`things`](Self::things):
    /// they could not be read when it was opened. Their files stay.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// The files of the game's own that are on the disk.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(String::as_str)
    }

    /// Reads a file of the game's own as it was last written to the disk.
    pub fn read_file(&self, name: &str) -> io::Result<Vec<u8>> {
        match &self.base {
            Some(base) if self.files.contains(name) => std::fs::read(base.join(name)),
            _ => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{name}: not in this save"),
            )),
        }
    }

    /// Whether something still has to be written or loaded.
    pub fn is_busy(&self) -> bool {
        self.waiting.is_some()
            || self.writing.is_some()
            || !self.asked.is_empty()
            || !self.reading.is_empty()
    }

    /// Notes what is to be saved, as it is now; [`update`](Self::update) has
    /// it written in the background. What `commit` doesn't name stays as it
    /// is, and of a voxel grid only the parts that changed are written.
    /// Returns the number for [`ThingNews::Saved`]. If this fails, nothing is
    /// noted.
    pub fn save(&mut self, world: &mut World, commit: Commit) -> Result<u64, String> {
        let setup = world.resource::<Setup>().clone();
        for thing in &commit.things {
            if world.get_entity(*thing).is_err() {
                return Err(format!("{thing} is not there"));
            }
            check_blocks(world, *thing)?;
        }
        for (name, bytes) in &commit.files {
            if setup.format.0.part(name).is_some() {
                return Err(format!("{name}: a file of the save has this name"));
            }
            if bytes.is_some() && !self.noted.contains(name) {
                let check = self.slots.check(&self.slot, name);
                check.map_err(|e| e.to_string())?;
            }
        }
        let mut pieces = BTreeMap::new();
        let mut before = Vec::new();
        for id in &commit.gone {
            if let Some(known) = self.things.remove(id) {
                before.extend(known.grids);
            }
            self.asked.retain(|a| a != id);
            pieces.insert(
                setup.format.0.file(&SavePart::Thing { id: *id }),
                Piece::Gone,
            );
        }
        let mut things: BTreeSet<GameUuid> = commit.gone.iter().copied().collect();
        for thing in &commit.things {
            super::give_ids(world, [*thing].into_iter());
            let id = *world.get::<GameUuid>(*thing).expect("just given");
            let grids = self.note_blocks(world, *thing, &*setup.format.0, &mut pieces);
            let mut record = record::write_short(world, *thing);
            let place = place_of(world, *thing);
            record.version = setup.upgrades.version;
            record.place = Some(place.clone());
            record.grids.clone_from(&grids);
            let part = SavePart::Thing { id };
            pieces.insert(
                setup.format.0.file(&part),
                Piece::Thing(part, Box::new(record)),
            );
            if let Some(known) = self.things.insert(id, Known { place, grids }) {
                let now = &self.things[&id].grids;
                before.extend(known.grids.into_iter().filter(|g| !now.contains(g)));
            }
            things.insert(id);
        }
        // A grid may have gone from one thing to another.
        if !before.is_empty() {
            let grids = self.things.values().flat_map(|t| &t.grids);
            let still: BTreeSet<&String> = grids.collect();
            for grid in before.iter().filter(|g| !still.contains(g)) {
                for at in self.grids.remove(grid).into_iter().flatten() {
                    pieces.insert(setup.format.0.file(&grid_file(grid, at)), Piece::Gone);
                }
            }
        }
        for (name, bytes) in commit.files {
            match bytes {
                Some(_) => self.noted.insert(name.clone()),
                None => self.noted.remove(&name),
            };
            pieces.insert(name, bytes.map_or(Piece::Gone, Piece::Bytes));
        }
        self.number += 1;
        let batch = Batch {
            numbers: vec![self.number],
            pieces,
            things,
            last_id: world.resource::<Uuids>().last(),
        };
        self.add(batch);
        Ok(self.number)
    }

    /// Has it written after what is waiting already.
    fn add(&mut self, batch: Batch) {
        let waiting = self.waiting.get_or_insert_default();
        waiting.numbers.extend(batch.numbers);
        waiting.pieces.extend(batch.pieces);
        waiting.things.extend(batch.things);
        waiting.last_id = batch.last_id;
    }

    /// Notes the blocks of the grids in a thing. Returns the grids.
    #[cfg(feature = "voxel")]
    fn note_blocks(
        &mut self,
        world: &mut World,
        thing: Entity,
        format: &dyn SaveFormat,
        pieces: &mut BTreeMap<String, Piece>,
    ) -> Vec<String> {
        use super::grids::{grids_in, region_of};
        use crate::voxel::Voxels;
        let mut names = Vec::new();
        for (grid, name) in grids_in(world, thing) {
            let mut voxels = world.get_mut::<Voxels>(grid).expect("it was checked");
            let edited = voxels.take_edited().into_iter().map(region_of);
            let mut parts: BTreeSet<[i32; 2]> = edited.collect();
            let known = self.grids.entry(name.clone()).or_insert_with(|| {
                parts.extend(voxels.volume().edited_chunks().into_iter().map(region_of));
                BTreeSet::new()
            });
            for at in parts {
                let blocks = voxels.snapshot(|chunk| region_of(chunk) == at);
                let part = grid_file(&name, at);
                pieces.insert(format.file(&part), Piece::Blocks(part, blocks));
                known.insert(at);
            }
            names.push(name);
        }
        names
    }

    #[cfg(not(feature = "voxel"))]
    fn note_blocks(
        &mut self,
        _: &mut World,
        _: Entity,
        _: &dyn SaveFormat,
        _: &mut BTreeMap<String, Piece>,
    ) -> Vec<String> {
        Vec::new()
    }

    /// Asks for a thing to be put into the world. It is read in the
    /// background, and [`ThingNews::Loaded`] says when it is there.
    pub fn load(&mut self, id: GameUuid) {
        if !self.asked.contains(&id) && self.reading.iter().all(|r| r.0 != id) {
            self.asked.push(id);
        }
    }

    /// Goes on with what was asked for: call it in every tick. In a game
    /// that is stepped (tests, replays) it waits for the disk, as
    /// [`Saves::background`](super::Saves::background) says.
    pub fn update(&mut self, world: &mut World) -> Vec<ThingNews> {
        let mut news = Vec::new();
        self.go_on_writing(world, in_background(world), false, &mut news);
        self.go_on_loading(world, &mut news);
        news
    }

    /// Writes everything that was noted, and waits for it: before the game
    /// ends or opens another world. What could not be written is still
    /// waiting after an error.
    pub fn finish(&mut self, world: &mut World) -> Result<(), String> {
        // One that is being written, and what was noted since.
        for _ in 0..2 {
            let mut news = Vec::new();
            self.go_on_writing(world, false, true, &mut news);
            for news in news {
                if let ThingNews::SaveFailed(problem) = news {
                    return Err(problem);
                }
            }
        }
        Ok(())
    }

    fn go_on_writing(
        &mut self,
        world: &mut World,
        background: bool,
        is_last: bool,
        news: &mut Vec<ThingNews>,
    ) {
        if self.writing.is_none() {
            let is_early = !is_last && self.not_before.is_some_and(|t| Instant::now() < t);
            // What is being read must not be cleared away.
            if self.waiting.is_none() || is_early || !(self.reading.is_empty() || is_last) {
                return;
            }
            self.start_writing(world, news);
        }
        let Some(writing) = &self.writing else {
            return;
        };
        let done = match background {
            true => match writing.job.try_take() {
                None => return,
                Some(done) => done.unwrap_or_else(|e| Err(e.message().to_owned())),
            },
            false => wait(world, &writing.job),
        };
        let writing = self.writing.take().expect("just seen");
        let batch = &mut *writing.batch.lock().unwrap_or_else(PoisonError::into_inner);
        let batch = std::mem::take(batch);
        match done {
            Ok(base) => {
                self.base = Some(base);
                self.not_before = None;
                let format = world.resource::<Setup>().format.clone();
                let newer = self.waiting.as_ref().map(|b| &b.pieces);
                for (file, piece) in batch.pieces {
                    let is_gone = matches!(piece, Piece::Gone);
                    match format.0.part(&file) {
                        None if is_gone => {
                            self.files.remove(&file);
                        }
                        None => {
                            self.files.insert(file);
                        }
                        Some(SavePart::Blocks { world, at })
                            if is_gone && newer.is_none_or(|n| !n.contains_key(&file)) =>
                        {
                            if let Some(parts) = self.grids.get_mut(&world) {
                                parts.remove(&at);
                            }
                        }
                        Some(_) => {}
                    }
                }
                news.extend(batch.numbers.into_iter().map(ThingNews::Saved));
            }
            Err(problem) => self.try_again(batch, problem, news),
        }
    }

    fn try_again(&mut self, batch: Batch, problem: String, news: &mut Vec<ThingNews>) {
        eprintln!("saves: {}: {problem}", self.slot);
        self.not_before = Some(Instant::now() + PAUSE);
        let newer = self.waiting.take();
        self.waiting = Some(batch);
        newer.into_iter().for_each(|batch| self.add(batch));
        news.push(ThingNews::SaveFailed(problem));
    }

    fn start_writing(&mut self, world: &World, news: &mut Vec<ThingNews>) {
        let Some(batch) = self.waiting.take() else {
            return;
        };
        let setup = world.resource::<Setup>().clone();
        let batch = Arc::new(Mutex::new(batch));
        let (slots, slot, base) = (self.slots.clone(), self.slot.clone(), self.base.clone());
        let work = {
            let batch = batch.clone();
            move || {
                let batch = &mut *batch.lock().unwrap_or_else(PoisonError::into_inner);
                write(&slots, &slot, base.as_ref(), batch, &setup)
            }
        };
        let jobs = world.resource::<EngineJobs>();
        match jobs.spawn(move |_| Ok::<_, io::Error>(work())) {
            Ok(job) => self.writing = Some(Writing { batch, job }),
            Err(e) => {
                let batch =
                    std::mem::take(&mut *batch.lock().unwrap_or_else(PoisonError::into_inner));
                self.try_again(batch, e.message().to_owned(), news);
            }
        }
    }

    fn go_on_loading(&mut self, world: &mut World, news: &mut Vec<ThingNews>) {
        let background = in_background(world);
        // A save that waits for its turn goes first.
        if self.waiting.is_none() || self.writing.is_some() || self.not_before.is_some() {
            let asked = std::mem::take(&mut self.asked);
            for id in asked {
                if self.is_pending(id) {
                    self.asked.push(id);
                } else {
                    self.start_reading(world, id, news);
                }
            }
        }
        let mut ready = Vec::new();
        self.reading.retain(|(id, job)| {
            let done = match background {
                true => job.try_take(),
                false => Some(Ok(wait(world, job))),
            };
            let Some(done) = done else {
                return true;
            };
            let done = done.unwrap_or_else(|e| Err(e.message().to_owned()));
            ready.push((*id, done));
            false
        });
        if ready.is_empty() {
            return;
        }
        for (id, read) in ready {
            // It may have been taken out of the save meanwhile.
            let read = match self.things.contains_key(&id) {
                true => read,
                false => Err("it is not in this save".into()),
            };
            news.push(match read.and_then(|read| place(world, id, read)) {
                Ok((entity, problems)) => ThingNews::Loaded {
                    id,
                    entity,
                    problems,
                },
                Err(problem) => {
                    eprintln!("saves: {id:?}: {problem}");
                    ThingNews::LoadFailed { id, problem }
                }
            });
        }
        propagate_transforms(world);
    }

    /// Whether the files of a thing are still to be written.
    fn is_pending(&self, id: GameUuid) -> bool {
        let waits = self
            .waiting
            .as_ref()
            .is_some_and(|b| b.things.contains(&id));
        // The job has the lock while it writes.
        waits
            || self.writing.as_ref().is_some_and(|w| {
                let batch = w.batch.try_lock();
                batch.map_or(true, |b| b.things.contains(&id))
            })
    }

    fn start_reading(&mut self, world: &World, id: GameUuid, news: &mut Vec<ThingNews>) {
        let mut fail = |problem: String| news.push(ThingNews::LoadFailed { id, problem });
        let (Some(known), Some(base)) = (self.things.get(&id), self.base.clone()) else {
            return fail("it is not in this save".into());
        };
        let parts = |grid: &String| {
            let parts = self.grids.get(grid).cloned().unwrap_or_default();
            (grid.clone(), parts)
        };
        let grids: Vec<_> = known.grids.iter().map(parts).collect();
        let setup = world.resource::<Setup>().clone();
        let jobs = world.resource::<EngineJobs>();
        match jobs.spawn(move |_| Ok::<_, io::Error>(read(&base.into(), id, grids, &setup))) {
            Ok(job) => self.reading.push((id, job)),
            // Too many jobs: the next tick tries again.
            Err(_) => self.asked.push(id),
        }
    }
}

impl Drop for ThingSaves {
    fn drop(&mut self) {
        if self.waiting.is_some() {
            eprintln!(
                "saves: {}: not all was written, call `ThingSaves::finish` first",
                self.slot
            );
        }
    }
}

/// Writes a batch as the next save.
fn write(
    slots: &Slots,
    slot: &str,
    base: Option<&PathBuf>,
    batch: &mut Batch,
    setup: &Setup,
) -> Result<PathBuf, String> {
    let wrong = |e: io::Error| e.to_string();
    let mut copy = slots
        .begin(slot, base.map(PathBuf::as_path))
        .map_err(wrong)?;
    for (file, piece) in &mut batch.pieces {
        piece
            .ready(&*setup.format.0)
            .map_err(|e| format!("{file}: {e}"))?;
        if let Piece::Bytes(bytes) = piece {
            copy.write(file, bytes).map_err(wrong)?;
        }
    }
    let stays = |file: &str| !batch.pieces.contains_key(file);
    copy.reuse_rest(stays).map_err(wrong)?;
    let mut info = SaveInfo::new(slot);
    info.version = setup.upgrades.version;
    info.details.insert(LAST_ID.into(), batch.last_id.into());
    copy.finish(info, setup.copies).map_err(wrong)
}

/// Reads the files of a thing.
fn read(
    base: &Folder,
    id: GameUuid,
    grids: Vec<(String, BTreeSet<[i32; 2]>)>,
    setup: &Setup,
) -> Read {
    let text = setup.format.text(base, &SavePart::Thing { id }.file())?;
    let mut record: Record = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    record.upgrade(&setup.upgrades);
    let mut blocks = BTreeMap::new();
    for (grid, parts) in grids {
        let mut all = Vec::new();
        for at in parts {
            let part = grid_file(&grid, at);
            all.push(super::parts::blocks::read_built(
                &setup.format,
                base,
                &part.file(),
            )?);
        }
        blocks.insert(grid, all);
    }
    Ok((record, blocks))
}

/// Puts a thing that was read into the world.
fn place(
    world: &mut World,
    id: GameUuid,
    (mut record, blocks): (Record, BTreeMap<String, Vec<Blocks>>),
) -> Result<(Entity, Vec<String>), String> {
    if world.resource::<Uuids>().get(id).is_some() {
        return Err("it is in the world already".into());
    }
    record.grids.clear();
    record.place = None;
    let (on, origin) = (record.on.clone(), record.origin);
    let mut problems = Vec::new();
    let mut placer = match record.from {
        Some(_) => Placer::new(world, &mut problems),
        None => Placer::without_nodes(world, &mut problems),
    };
    let entity = placer.place_unmarked(world, record);
    if let Err(e) = give_blocks(world, entity, &blocks) {
        world.despawn(entity);
        return Err(e);
    }
    if let Some(on) = on {
        placer.hang(world, entity, &on);
    }
    drop(placer);
    catch_up(world, entity, origin);
    Ok((entity, problems))
}

#[cfg(feature = "voxel")]
fn give_blocks(
    world: &mut World,
    thing: Entity,
    blocks: &BTreeMap<String, Vec<Blocks>>,
) -> Result<(), String> {
    for (grid, name) in super::grids::grids_in(world, thing) {
        let saved = blocks.get(&name).map_or(&[][..], Vec::as_slice);
        crate::voxel::begin_with(world, grid, saved)?;
    }
    Ok(())
}

#[cfg(not(feature = "voxel"))]
fn give_blocks(_: &mut World, _: Entity, _: &BTreeMap<String, Vec<Blocks>>) -> Result<(), String> {
    Ok(())
}

/// Gives the grids in a thing the IDs that their files are named after, and
/// makes sure that their blocks are there.
#[cfg(feature = "voxel")]
fn check_blocks(world: &mut World, thing: Entity) -> Result<(), String> {
    super::grids::name_grids_in(world, thing);
    let grids = super::grids::grids_in(world, thing);
    match grids
        .iter()
        .find(|(grid, _)| world.get::<crate::voxel::Voxels>(*grid).is_none())
    {
        Some((grid, _)) => Err(format!("the blocks of {grid} are still to come")),
        None => Ok(()),
    }
}

#[cfg(not(feature = "voxel"))]
fn check_blocks(_: &mut World, _: Entity) -> Result<(), String> {
    Ok(())
}

fn place_of(world: &World, thing: Entity) -> ThingPlace {
    let level = world.get::<InLevel>(thing).copied().unwrap_or_default();
    let name = level_name(world, level);
    let origins = world.get_resource::<Origins>();
    let origin = origins.map_or(DVec3::ZERO, |o| o.of(level));
    let here = world.get::<GlobalTransform>(thing);
    let here = here.map_or(DVec3::ZERO, |at| at.0.translation.as_dvec3());
    #[cfg_attr(not(feature = "voxel"), expect(unused_mut))]
    let mut reach: f64 = 0.0;
    #[cfg(feature = "voxel")]
    for (grid, _) in super::grids::grids_in(world, thing) {
        let at = crate::global(world, grid);
        let (turn, from) = (at.matrix3.as_dmat3(), at.translation.as_dvec3());
        for corner in super::grids::corners(world, grid).into_iter().flatten() {
            reach = reach.max((from + turn * corner).distance(here));
        }
    }
    ThingPlace {
        level: (!name.is_empty()).then(|| name.to_owned()),
        at: origin + here,
        reach,
    }
}
