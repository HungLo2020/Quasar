//! Proves that a changed game does exactly the same as before: every tick is
//! compared, and the first difference is named.
//!
//! For a game that moves its own code onto Quasar part by part, swaps a part
//! for a faster one, or takes in an update that may change nothing. The other
//! version is either there too ([`SideBySide`]) or was recorded in a file
//! ([`CheckPlugin`]).
//!
//! A [`Compared`] says what counts: every registered component of
//! every entity, the resources it is told of, and each block and light level
//! of the block worlds. Numbers have to be the same to the last digit.
//!
//! ```
//! use quasar_components::Transform;
//! use quasar_ecs::prelude::*;
//! use quasar_math::Vec3;
//! use quasar_runtime::{App, FixedTick};
//! use quasar_test::check::{Compared, SideBySide};
//!
//! fn game(speed: fn(u64) -> f32) -> App {
//!     let mut app = App::new();
//!     app.add_plugins(quasar_components::ComponentsPlugin);
//!     app.world_mut().spawn((Name::new("ball"), Transform::default()));
//!     app.add_systems(
//!         FixedTick,
//!         move |mut balls: Query<&mut Transform>, clock: Res<quasar_runtime::Clock>| {
//!             for mut at in &mut balls {
//!                 at.translation += Vec3::X * speed(clock.tick());
//!             }
//!         },
//!     );
//!     app
//! }
//!
//! let old = game(|_| 2.0);
//! let new = game(|tick| if tick < 5 { 2.0 } else { 2.5 });
//! let mut both = SideBySide::new(old, new, Compared::new());
//! let wrong = both.run(20).unwrap_err();
//! assert_eq!(
//!     wrong.to_string(),
//!     "tick 5: Transform.translation[0] of ball is 10.5, should be 10.0"
//! );
//! ```
use quasar_components::{Resting, Turn};
use quasar_ecs::ids::{GameUuid, NetworkId};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_reflect::{TypeRegistry, reflect_entity, reflect_resource, short_name};
use quasar_runtime::{AfterTick, App, Clock, Plugin};
use quasar_scene::ecs::SceneId;
use quasar_systems::scenes::OfScene;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The file format version this module writes.
const FORMAT: u32 = 1;
/// How the chunks of block worlds are called in a [`State`].
const CHUNK: &str = "chunk ";

/// What is known of one thing: the values of its components by name, or
/// what is in the cells of a chunk.
pub type Parts = BTreeMap<String, Value>;

/// Everything that a [`Compared`] saw at one moment, by the names of the
/// things.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State(BTreeMap<String, Arc<Parts>>);

impl State {
    pub fn get(&self, thing: &str) -> Option<&Parts> {
        self.0.get(thing).map(|p| &**p)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Parts)> {
        self.0.iter().map(|(name, parts)| (name.as_str(), &**parts))
    }

    /// Adds something of the game's own, or replaces it.
    pub fn insert(&mut self, thing: impl Into<String>, parts: Parts) {
        self.0.insert(thing.into(), Arc::new(parts));
    }

    pub fn remove(&mut self, thing: &str) {
        self.0.remove(thing);
    }

    /// How a chunk of a block world is called, for a game that adds blocks
    /// which are not in Quasar: with the parts `block`, `block_light` and so
    /// on, made by [`cells`](Self::cells).
    pub fn chunk(world: &str, at: [i32; 3]) -> String {
        let [x, y, z] = at;
        format!("{CHUNK}{world} {x},{y},{z}")
    }

    /// The 4096 cells of a chunk: `x` goes fastest, then `z`, then `y`. In
    /// a file they are `["256 stone", "3840 air"]`.
    pub fn cells(values: impl IntoIterator<Item = String>) -> Value {
        let mut all: Vec<(usize, String)> = Vec::new();
        for value in values {
            match all.last_mut() {
                Some((count, last)) if *last == value => *count += 1,
                _ => all.push((1, value)),
            }
        }
        all.into_iter().map(|(n, v)| format!("{n} {v}")).collect()
    }

    /// How `found` differs from this, which is how it should be: the first
    /// difference of each thing.
    pub fn compare(&self, found: &State) -> Vec<Difference> {
        let names: BTreeSet<&String> = self.0.keys().chain(found.0.keys()).collect();
        let mut all = Vec::new();
        for name in names {
            let there = |is: bool| if is { "there" } else { "not there" }.to_owned();
            match (self.0.get(name), found.0.get(name)) {
                (Some(was), Some(is)) => {
                    if !Arc::ptr_eq(was, is) {
                        all.extend(first_difference(name, was, is));
                    }
                }
                (was, is) => all.push(Difference {
                    what: name.clone(),
                    expected: there(was.is_some()),
                    found: there(is.is_some()),
                }),
            }
        }
        all
    }
}

/// Something that isn't as it should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    /// `Transform.translation[0] of ball`,
    /// `block of the cell (3, 17, -2) of land`.
    pub what: String,
    pub expected: String,
    pub found: String,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            what,
            expected,
            found,
        } = self;
        write!(f, "{what} is {found}, should be {expected}")
    }
}

/// The first tick after which something wasn't as it should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Differences {
    pub tick: u64,
    /// One for each thing that is different. Never empty.
    pub all: Vec<Difference>,
}

impl fmt::Display for Differences {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// More than that is no help.
        const SHOWN: usize = 10;
        write!(f, "tick {}: ", self.tick)?;
        for (i, one) in self.all.iter().take(SHOWN).enumerate() {
            let line = if i == 0 { "" } else { "\n  " };
            write!(f, "{line}{one}")?;
        }
        match self.all.len().saturating_sub(SHOWN) {
            0 => Ok(()),
            more => write!(f, "\n  and {more} more things"),
        }
    }
}

impl std::error::Error for Differences {}

fn first_difference(thing: &str, was: &Parts, is: &Parts) -> Option<Difference> {
    let names: BTreeSet<&String> = was.keys().chain(is.keys()).collect();
    let part = names.into_iter().find(|n| was.get(*n) != is.get(*n))?;
    let (was, is) = (was.get(part), is.get(part));
    if let Some(chunk) = thing.strip_prefix(CHUNK)
        && let Some(found) = first_cell(chunk, part, was, is)
    {
        return Some(found);
    }
    let mut path = part.clone();
    let (was, is) = leaf(&mut path, was, is);
    let text = |v: Option<&Value>| v.map_or("not there".into(), Value::to_string);
    Some(Difference {
        what: format!("{path} of {thing}"),
        expected: text(was),
        found: text(is),
    })
}

/// The first value inside two others that differs, with `path` going there.
fn leaf<'a>(
    path: &mut String,
    was: Option<&'a Value>,
    is: Option<&'a Value>,
) -> (Option<&'a Value>, Option<&'a Value>) {
    let (key, was, is) = match (was, is) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let mut keys = a.keys().chain(b.keys());
            let Some(key) = keys.find(|k| a.get(*k) != b.get(*k)) else {
                return (was, is);
            };
            (format!(".{key}"), a.get(key), b.get(key))
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            let mut places = 0..a.len().max(b.len());
            let Some(i) = places.find(|i| a.get(*i) != b.get(*i)) else {
                return (was, is);
            };
            (format!("[{i}]"), a.get(i), b.get(i))
        }
        _ => return (was, is),
    };
    path.push_str(&key);
    leaf(path, was, is)
}

/// The runs of [`State::cells`]: where each ends, and its value.
fn read_runs(value: Option<&Value>) -> Option<Vec<(usize, &str)>> {
    let mut end = 0;
    let runs = value?.as_array()?.iter().map(|run| {
        let (count, value) = run.as_str()?.split_once(' ')?;
        end += count.parse::<usize>().ok()?;
        Some((end, value))
    });
    runs.collect()
}

fn first_cell(
    chunk: &str,
    channel: &str,
    was: Option<&Value>,
    is: Option<&Value>,
) -> Option<Difference> {
    const N: i32 = 16;
    let (was, is) = (read_runs(was)?, read_runs(is)?);
    let at = |runs: &[(usize, &str)], cell: usize| {
        let run = runs.iter().find(|(end, _)| cell < *end);
        run.map(|(_, value)| (*value).to_owned())
    };
    let starts = was.iter().chain(&is).map(|(end, _)| *end);
    let mut starts: Vec<usize> = std::iter::once(0).chain(starts).collect();
    starts.sort_unstable();
    let cell = starts.into_iter().find(|c| at(&was, *c) != at(&is, *c))?;
    let (expected, found) = (at(&was, cell)?, at(&is, cell)?);
    let (world, place) = chunk.rsplit_once(' ')?;
    let place: Vec<i32> = place.split(',').filter_map(|v| v.parse().ok()).collect();
    let [x, y, z] = place[..] else { return None };
    let i = cell as i32;
    let (x, y, z) = (x * N + i % N, y * N + i / (N * N), z * N + i / N % N);
    Some(Difference {
        what: format!("{channel} of the cell ({x}, {y}, {z}) of {world}"),
        expected,
        found,
    })
}

type Naming = Arc<dyn Fn(&World, Entity) -> Option<String> + Send + Sync>;
type Adding = Arc<dyn Fn(&mut World, &mut State) + Send + Sync>;

/// What of a game counts when it is compared. As it is made it sees every
/// registered component and all blocks.
///
/// Both sides may have one of their own: the old code, which knows no
/// components, says with [`with`](Self::with) what its things are like.
#[derive(Clone, Default)]
pub struct Compared {
    only: BTreeSet<String>,
    without: BTreeSet<String>,
    resources: BTreeMap<String, fn(&mut TypeRegistry)>,
    skip_blocks: bool,
    skip_light: bool,
    naming: Option<Naming>,
    adding: Vec<Adding>,
    #[cfg(feature = "voxel")]
    chunks: Seen,
}

/// The chunks as they were seen last: their revision and what was in them.
#[cfg(feature = "voxel")]
type Seen = HashMap<(Entity, [i32; 3]), (u32, u64, Arc<Parts>)>;

impl Compared {
    pub fn new() -> Self {
        Self::default()
    }

    /// Looks at the components that it is told of this way, and at no
    /// others.
    pub fn only<C: Component>(mut self) -> Self {
        self.only.insert(short_name(std::any::type_name::<C>()));
        self
    }

    /// Doesn't look at this component.
    pub fn without<C: Component>(mut self) -> Self {
        self.without.insert(short_name(std::any::type_name::<C>()));
        self
    }

    /// Looks at a resource too: the time of day, the score.
    pub fn resource<R>(mut self) -> Self
    where
        R: Resource<Mutability = quasar_ecs::component::Mutable> + Serialize + DeserializeOwned,
    {
        let name = short_name(std::any::type_name::<R>());
        self.resources.insert(name, |types| {
            types.register_resource::<R>();
        });
        self
    }

    /// Doesn't look at the block worlds.
    pub fn without_blocks(mut self) -> Self {
        self.skip_blocks = true;
        self
    }

    /// Looks at the blocks but not at their light.
    pub fn without_light(mut self) -> Self {
        self.skip_light = true;
        self
    }

    /// How entities are called, if both sides have names that Quasar can't
    /// know. `None` leaves it to Quasar: the place in a scene, the
    /// [`GameUuid`], the [`Turn`], the [`NetworkId`] or the [`Name`],
    /// whichever comes first.
    pub fn named(
        mut self,
        name: impl Fn(&World, Entity) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.naming = Some(Arc::new(name));
        self
    }

    /// Adds to what is seen, or changes it.
    pub fn with(mut self, add: impl Fn(&mut World, &mut State) + Send + Sync + 'static) -> Self {
        self.adding.push(Arc::new(add));
        self
    }

    fn name(&self, world: &World, entity: Entity) -> String {
        if let Some(name) = self.naming.as_ref().and_then(|n| n(world, entity)) {
            return name;
        }
        let name = world.get::<Name>(entity).map(Name::as_str);
        let called = |what: String| match name {
            Some(name) => format!("{name} ({what})"),
            None => what,
        };
        if let (Some(scene), Some(node)) =
            (world.get::<OfScene>(entity), world.get::<SceneId>(entity))
        {
            format!("{} in {}", node.0, scene.0)
        } else if let Some(id) = world.get::<GameUuid>(entity) {
            called(format!("id {:x}", id.0))
        } else if let Some(turn) = world.get::<Turn>(entity) {
            called(format!("turn {}", turn.0))
        } else if let Some(id) = world.get::<NetworkId>(entity) {
            called(format!("number {}", id.0))
        } else {
            name.unwrap_or("something").to_owned()
        }
    }

    /// Looks at everything.
    pub fn look(&mut self, world: &mut World) -> State {
        world.init_resource::<TypeRegistry>();
        for register in self.resources.values() {
            register(&mut world.resource_mut::<TypeRegistry>());
        }
        let mut state = State::default();
        let mut all = world.query_filtered::<Entity, Allow<Resting>>();
        let mut all: Vec<Entity> = all.iter(world).collect();
        all.sort_unstable();
        let mut names = HashMap::new();
        for entity in &all {
            let mut parts = reflect_entity(world, *entity);
            parts.retain(|name, _| {
                (self.only.is_empty() || self.only.contains(name)) && !self.without.contains(name)
            });
            if parts.is_empty() {
                continue;
            }
            let name = self.name(world, *entity);
            let mut unused = name.clone();
            let mut number = 1;
            while state.0.contains_key(&unused) {
                number += 1;
                unused = format!("{name} #{number}");
            }
            names.insert(*entity, unused.clone());
            state.insert(unused, parts);
        }
        for (entity, name) in &names {
            let parent = world.get::<ChildOf>(*entity).map(ChildOf::parent);
            if let Some(parent) = parent.and_then(|p| names.get(&p)) {
                let parts = state.0.get_mut(name).expect("just added");
                Arc::make_mut(parts).insert("parent".into(), parent.as_str().into());
            }
        }
        let mut resources = Parts::new();
        for name in self.resources.keys() {
            if let Ok(value) = reflect_resource(world, name) {
                resources.insert(name.clone(), value);
            }
        }
        if !resources.is_empty() {
            state.insert("the game", resources);
        }
        #[cfg(feature = "voxel")]
        if !self.skip_blocks {
            self.look_at_blocks(world, &names, &mut state);
        }
        for add in &self.adding {
            add(world, &mut state);
        }
        state
    }

    #[cfg(feature = "voxel")]
    fn look_at_blocks(
        &mut self,
        world: &mut World,
        names: &HashMap<Entity, String>,
        state: &mut State,
    ) {
        use quasar_math::UVec3;
        use quasar_voxel_world::live::{ChunkState, Voxels};

        let mut seen = Seen::new();
        let mut worlds = world.query_filtered::<(Entity, Ref<Voxels>), Allow<Resting>>();
        for (entity, voxels) in worlds.iter(world) {
            let name = names.get(&entity).map_or("something", String::as_str);
            let added = voxels.added().get();
            let volume = voxels.volume();
            let block = voxels.channels().block.index();
            for at in volume.chunk_coords() {
                // Others are kept from an earlier visit, or half ready.
                if voxels.chunk_state(at) != ChunkState::Loaded {
                    continue;
                }
                let Some(chunk) = volume.chunk(at) else {
                    continue;
                };
                let key = (entity, at.to_array());
                let before = self.chunks.remove(&key);
                let parts = match before {
                    Some((of, revision, parts)) if (of, revision) == (added, chunk.revision()) => {
                        parts
                    }
                    _ => {
                        let mut parts = Parts::new();
                        for (i, channel) in volume.schema().channels().iter().enumerate() {
                            if channel.derived && self.skip_light {
                                continue;
                            }
                            let text = |value: u32| match i == block {
                                true => voxels.blocks().name(value as u16).to_owned(),
                                false => value.to_string(),
                            };
                            let schema = volume.schema();
                            let cells = match chunk.channel_data(i).uniform_u32() {
                                Some(value) => {
                                    Value::Array(vec![format!("4096 {}", text(value)).into()])
                                }
                                None => State::cells((0..4096).map(|c| {
                                    let at = UVec3::new(c % 16, c / 256, c / 16 % 16);
                                    text(chunk.get_raw_local(schema, i, at))
                                })),
                            };
                            parts.insert(channel.name.clone(), cells);
                        }
                        Arc::new(parts)
                    }
                };
                seen.insert(key, (added, chunk.revision(), parts.clone()));
                state.0.insert(State::chunk(name, at.to_array()), parts);
            }
        }
        self.chunks = seen;
    }
}

/// Two versions of a game that run together, one tick after the other: the
/// one that is right, and the one to check. Give both the same input.
pub struct SideBySide {
    expected: (App, Compared),
    found: (App, Compared),
    tick: u64,
}

impl SideBySide {
    pub fn new(expected: App, found: App, compared: Compared) -> Self {
        Self {
            expected: (expected, compared.clone()),
            found: (found, compared),
            tick: 0,
        }
    }

    /// Looks at the version that is right in another way.
    pub fn comparing_expected(mut self, compared: Compared) -> Self {
        self.expected.1 = compared;
        self
    }

    /// Both: the one that is right, and the one to check.
    pub fn apps(&mut self) -> [&mut App; 2] {
        [&mut self.expected.0, &mut self.found.0]
    }

    /// Runs up to `ticks` ticks, until something is different.
    pub fn run(&mut self, ticks: u64) -> Result<(), Differences> {
        self.run_with(ticks, |_, _| {})
    }

    /// The same, with something that happens in both before each tick:
    /// input, or a block that is built. It gets the number of the tick.
    pub fn run_with(
        &mut self,
        ticks: u64,
        mut before: impl FnMut(u64, &mut App),
    ) -> Result<(), Differences> {
        for _ in 0..ticks {
            self.tick += 1;
            let mut see = |(app, compared): &mut (App, Compared)| {
                #[cfg(feature = "voxel")]
                wait_for_blocks(app.world_mut());
                before(self.tick, app);
                app.fixed_tick();
                compared.look(app.world_mut())
            };
            let (expected, found) = (see(&mut self.expected), see(&mut self.found));
            let all = expected.compare(&found);
            if !all.is_empty() {
                let tick = self.tick;
                return Err(Differences { tick, all });
            }
        }
        Ok(())
    }
}

/// What is loaded must not depend on how fast that goes.
#[cfg(feature = "voxel")]
fn wait_for_blocks(world: &mut World) {
    world.insert_resource(quasar_systems::voxel::VoxelLoading::Wait);
}

/// The first line of a recording.
#[derive(Serialize, Deserialize)]
struct Head {
    format: u32,
}

/// A line of a recording: what a tick changed.
#[derive(Default, Serialize, Deserialize)]
struct Line {
    tick: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    now: BTreeMap<String, Parts>,
    /// Parts that a thing hasn't any more.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    without: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gone: Vec<String>,
}

impl Line {
    fn new(tick: u64, before: &State, now: &State) -> Self {
        let mut line = Self {
            tick,
            ..Self::default()
        };
        for (name, parts) in &now.0 {
            let Some(old) = before.0.get(name) else {
                line.now.insert(name.clone(), Parts::clone(parts));
                continue;
            };
            if Arc::ptr_eq(old, parts) {
                continue;
            }
            let new = parts.iter().filter(|(k, v)| old.get(*k) != Some(v));
            let new: Parts = new.map(|(k, v)| (k.clone(), v.clone())).collect();
            if !new.is_empty() {
                line.now.insert(name.clone(), new);
            }
            let gone = old.keys().filter(|k| !parts.contains_key(*k));
            let gone: Vec<String> = gone.cloned().collect();
            if !gone.is_empty() {
                line.without.insert(name.clone(), gone);
            }
        }
        let gone = before.0.keys().filter(|name| !now.0.contains_key(*name));
        line.gone.extend(gone.cloned());
        line
    }

    fn apply(self, state: &mut State) {
        for name in &self.gone {
            state.0.remove(name);
        }
        for (name, parts) in self.now {
            Arc::make_mut(state.0.entry(name).or_default()).extend(parts);
        }
        for (name, gone) in self.without {
            let parts = Arc::make_mut(state.0.entry(name).or_default());
            parts.retain(|part, _| !gone.contains(part));
        }
    }
}

enum Work {
    Record(BufWriter<File>),
    Compare(std::io::Lines<BufReader<File>>),
}

/// How a [`CheckPlugin`] is doing (a resource).
#[derive(Resource)]
pub struct Check {
    compared: Compared,
    work: Option<Work>,
    file: PathBuf,
    /// The last tick that was written or read.
    tick: u64,
    state: State,
    result: Result<u64, CheckError>,
}

/// Why a check failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckError {
    Different(Differences),
    /// The recording can't be written or read.
    File(String),
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Different(all) => write!(f, "{all}"),
            Self::File(problem) => write!(f, "{problem}"),
        }
    }
}

impl std::error::Error for CheckError {}

impl Check {
    /// How many ticks were written, or were like the recording; or the
    /// first problem, after which nothing more is looked at.
    pub fn result(&self) -> Result<u64, CheckError> {
        self.result.clone()
    }

    /// Whether it goes on: there was no problem, and the recording has more
    /// ticks.
    pub fn is_on(&self) -> bool {
        self.work.is_some()
    }

    fn step(&mut self, world: &mut World) -> Result<(), CheckError> {
        let tick = world.resource::<Clock>().tick();
        // Time stands still.
        if tick == self.tick {
            return Ok(());
        }
        let wrong =
            |e: &dyn fmt::Display| CheckError::File(format!("{}: {e}", self.file.display()));
        let Some(work) = &mut self.work else {
            return Ok(());
        };
        match work {
            Work::Record(file) => {
                let now = self.compared.look(world);
                let line = serde_json::to_string(&Line::new(tick, &self.state, &now));
                let line = line.map_err(|e| wrong(&e))?;
                writeln!(file, "{line}")
                    .and_then(|()| file.flush())
                    .map_err(|e| wrong(&e))?;
                self.state = now;
            }
            Work::Compare(lines) => {
                let mut last = self.tick;
                while last < tick {
                    let Some(line) = lines.next() else {
                        self.work = None;
                        return Ok(());
                    };
                    let line = line.map_err(|e| wrong(&e))?;
                    let line: Line = serde_json::from_str(&line).map_err(|e| wrong(&e))?;
                    last = line.tick;
                    line.apply(&mut self.state);
                }
                if last > tick {
                    let from = format!("it begins with tick {last}, the game with tick {tick}");
                    return Err(wrong(&from));
                }
                let all = self.state.compare(&self.compared.look(world));
                if !all.is_empty() {
                    return Err(CheckError::Different(Differences { tick, all }));
                }
            }
        }
        self.tick = tick;
        if let Ok(ticks) = &mut self.result {
            *ticks += 1;
        }
        Ok(())
    }
}

/// Writes down what the game is like after each tick, or compares it with
/// such a recording. [`Check`] tells how it goes; the first difference is
/// also printed.
///
/// A recording is a readable file with a line for each tick that says what
/// changed. Record a run with [scripted input](quasar_runtime) before a
/// change, and check the same run after it.
#[derive(Clone)]
pub struct CheckPlugin {
    file: PathBuf,
    records: bool,
    compared: Compared,
}

impl CheckPlugin {
    /// Writes a new recording.
    pub fn record(file: impl Into<PathBuf>, compared: Compared) -> Self {
        Self {
            file: file.into(),
            records: true,
            compared,
        }
    }

    /// Compares the game with a recording.
    pub fn against(file: impl Into<PathBuf>, compared: Compared) -> Self {
        Self {
            file: file.into(),
            records: false,
            compared,
        }
    }

    fn open(&self) -> Result<Work, String> {
        let wrong = |e: &dyn fmt::Display| format!("{}: {e}", self.file.display());
        let head = Head { format: FORMAT };
        if self.records {
            if let Some(folder) = self.file.parent().filter(|f| *f != Path::new("")) {
                std::fs::create_dir_all(folder).map_err(|e| wrong(&e))?;
            }
            let file = File::create(&self.file).map_err(|e| wrong(&e))?;
            let mut file = BufWriter::new(file);
            let head = serde_json::to_string(&head).expect("a number");
            writeln!(file, "{head}").map_err(|e| wrong(&e))?;
            return Ok(Work::Record(file));
        }
        let file = File::open(&self.file).map_err(|e| wrong(&e))?;
        let mut lines = BufReader::new(file).lines();
        let first = lines.next().unwrap_or_else(|| Ok(String::new()));
        let first = first.map_err(|e| wrong(&e))?;
        let found: Head =
            serde_json::from_str(&first).map_err(|_| wrong(&"this is not a recording"))?;
        if found.format != FORMAT {
            return Err(wrong(&format!("unknown format {}", found.format)));
        }
        Ok(Work::Compare(lines))
    }
}

impl Plugin for CheckPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(feature = "voxel")]
        wait_for_blocks(app.world_mut());
        let opened = self.open();
        if let Err(e) = &opened {
            eprintln!("check: {e}");
        }
        let (work, result) = match opened {
            Ok(work) => (Some(work), Ok(0)),
            Err(e) => (None, Err(CheckError::File(e))),
        };
        app.insert_resource(Check {
            compared: self.compared.clone(),
            work,
            file: self.file.clone(),
            tick: 0,
            state: State::default(),
            result,
        })
        .add_systems(AfterTick, check);
    }
}

fn check(world: &mut World) {
    world.resource_scope(|world, mut check: Mut<Check>| {
        if let Err(e) = check.step(world) {
            eprintln!("check: {e}");
            check.work = None;
            check.result = Err(e);
        }
    });
}
