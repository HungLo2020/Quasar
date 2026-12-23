//! Saved games: slots to save in, load, copy and delete, and what goes in
//! them.
//!
//! Mark what is progress as [`Persistent`]: the player, a chest, a door that
//! can be open. With [`Saves`] the game saves those entities with everything
//! below them, which scenes are open, the blocks, tiles, ground and plants that were changed,
//! and the resources that [`SavesPlugin::with_resource`] names. Loading opens
//! the scenes again and puts everything back.
//!
//! ```
//! use quasar_components::{ComponentsPlugin, Persistent};
//! use quasar_reflect::ReflectExt;
//! use quasar_runtime::prelude::*;
//! use quasar_systems::saves::{Saves, SavesPlugin, load_now, save_now};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Component, Serialize, Deserialize)]
//! struct Health(u32);
//!
//! #[derive(Resource, Default, Serialize, Deserialize)]
//! struct Coins(u32);
//!
//! # let folder = tempfile::tempdir().unwrap();
//! # let folder = folder.path().join("saves");
//! let mut app = App::new();
//! app.add_plugins(ComponentsPlugin)
//!     .register_component::<Health>()
//!     .init_resource::<Coins>()
//!     .add_plugins(SavesPlugin::new(folder).with_resource::<Coins>());
//! app.world_mut().spawn((Persistent, Name::new("player"), Health(7)));
//! app.world_mut().resource_mut::<Coins>().0 = 3;
//!
//! // In a game: `saves.start(..)`, `saves.save()` and `saves.load(..)`,
//! // which don't make it wait.
//! app.world_mut().resource_mut::<Saves>().start("first", "My first world");
//! save_now(app.world_mut()).unwrap();
//!
//! app.world_mut().resource_mut::<Coins>().0 = 0;
//! let player = app.world_mut().query_filtered::<Entity, With<Health>>().single(app.world()).unwrap();
//! app.world_mut().despawn(player);
//! load_now(app.world_mut(), "first").unwrap();
//! assert_eq!(app.world().resource::<Coins>().0, 3);
//! assert_eq!(app.world_mut().query::<&Health>().single(app.world()).unwrap().0, 7);
//! ```
//!
//! # What a save looks like
//!
//! A folder of readable files, see [`Slots`]. `world.json` has the scenes,
//! the resources and the entities; `blocks/` and `tiles/` what was built;
//! `things/` the entities of a big world by where they are, one on each line.
//! Every save is a new copy beside the last ones, so that nothing is lost
//! when the game stops in the middle of it.
//!
//! To save single things apart from the whole game, see [`ThingSaves`].
//!
//! With [`SavesPlugin::with_format`] a game writes some or all of these files
//! in a [format](SaveFormat) of its own.
//!
//! # A game that changes
//!
//! Fields that are new take their default (`#[serde(default)]`), components
//! that are gone are left out. For the rest, raise
//! [`SavesPlugin::with_version`] and say with
//! [`SavesPlugin::upgrade_entities`] how to bring an old entity up to date.

mod format;
#[cfg(feature = "voxel")]
mod grids;
mod load;
mod names;
mod parts;
pub(crate) mod record;
mod sleep;
mod things;
#[cfg(feature = "save-tools")]
mod tools;
mod write;

pub use format::{Checked, ReadableFiles, SaveFormat, SavePart};
pub use quasar_components::Persistent;
use quasar_storage::SaveProblem;
pub use quasar_storage::slots::{PICTURE, SaveInfo, Saved, Slots};
pub use record::{Above, Components, Node, Record};
pub use sleep::Sleepers;
pub use things::{Commit, ThingNews, ThingPlace, ThingSaves};

#[cfg(feature = "multiplayer")]
use crate::multiplayer::Remembered;
use crate::scenes::{self, Opened, PersistentNodes, Scenes};
use format::{Folder, Format};
pub(crate) use load::go_on_loading;
use load::{LoadStage, Loading, read};
use names::file_name;
#[cfg(feature = "terrain")]
use parts::lands::SavedLand;
use quasar_components::position::OriginSystems;
use quasar_ecs::prelude::*;
use quasar_jobs::JobHandle;
use quasar_reflect::{TypeRegistry, short_name};
use quasar_runtime::{
    AfterTick, App, Clock, EngineJobs, InputSchedule, JobsPlugin, Plugin, PostTick, Shutdown,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::Duration;
use write::{Writing, start_saving, written};

/// Changes the components of an entity, or the resources, of an old save.
type Upgrade = fn(&mut Components);

/// How to read what older versions of the game wrote.
#[derive(Clone, Debug, Default)]
pub struct Upgrades {
    version: u32,
    entities: Vec<(u32, Upgrade)>,
    resources: Vec<(u32, Upgrade)>,
}

impl Upgrades {
    fn run(steps: &[(u32, Upgrade)], from: u32, what: &mut Components) {
        for (version, step) in steps {
            if *version >= from {
                step(what);
            }
        }
    }

    fn entity(&self, from: u32, components: &mut Components) {
        Self::run(&self.entities, from, components);
    }
}

/// Lets a game save and load: see [the module](self).
#[derive(Clone, Default)]
pub struct SavesPlugin {
    slots: Slots,
    copies: usize,
    upgrades: Upgrades,
    format: Format,
    resources: BTreeSet<String>,
    register: Vec<fn(&mut TypeRegistry)>,
}

impl SavesPlugin {
    /// Slots are folders in the folder given, such as `GamePaths::save`. For
    /// saves in place, give `Slots::new(folder).in_place(".quasar")`. The
    /// game can choose others while it runs: [`Saves::set_slots`].
    pub fn new(slots: impl Into<Slots>) -> Self {
        Self {
            slots: slots.into(),
            copies: 3,
            ..Self::default()
        }
        .with_resource::<quasar_components::Turns>()
    }

    /// How many copies of the game a slot has, the last ones it was saved
    /// as. 3 by default.
    pub fn keeping(mut self, copies: usize) -> Self {
        self.copies = copies.max(1);
        self
    }

    /// Saves a resource with the game: the time of day, a quest log. It is
    /// registered too.
    pub fn with_resource<R>(mut self) -> Self
    where
        R: Resource + Serialize + DeserializeOwned,
    {
        self.resources
            .insert(short_name(std::any::type_name::<R>()));
        self.register.push(|types| {
            types.register_resource::<R>();
        });
        self
    }

    /// Writes the files in another format than Quasar's own readable one:
    /// one that the game had before, or a smaller one. See [`SaveFormat`].
    pub fn with_format(mut self, format: impl SaveFormat) -> Self {
        self.format = Format(std::sync::Arc::new(format));
        self
    }

    /// The version of what the game saves. Raise it when old saves need an
    /// upgrade.
    pub fn with_version(mut self, version: u32) -> Self {
        self.upgrades.version = version;
        self
    }

    /// How to bring an entity from version `from` to the next one, given its
    /// components as they are in the file. A save that is several versions
    /// old goes through one after the other.
    pub fn upgrade_entities(mut self, from: u32, upgrade: Upgrade) -> Self {
        self.upgrades.entities.push((from, upgrade));
        self.upgrades.entities.sort_by_key(|(v, _)| *v);
        self
    }

    /// How to bring the resources from version `from` to the next one, given
    /// all of them by name.
    pub fn upgrade_resources(mut self, from: u32, upgrade: Upgrade) -> Self {
        self.upgrades.resources.push((from, upgrade));
        self.upgrades.resources.sort_by_key(|(v, _)| *v);
        self
    }
}

/// What the plugin was told.
#[derive(Resource, Clone)]
struct Setup {
    copies: usize,
    upgrades: Upgrades,
    format: Format,
    resources: BTreeSet<String>,
}

/// The systems that save, load, and put things to sleep, in `AfterTick`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SaveSystems;

impl Plugin for SavesPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<EngineJobs>() {
            app.add_plugins(JobsPlugin::default());
        }
        app.insert_resource(Setup {
            copies: self.copies.max(1),
            upgrades: self.upgrades.clone(),
            format: self.format.clone(),
            resources: self.resources.clone(),
        })
        .init_resource::<TypeRegistry>()
        .init_resource::<Uuids>()
        .insert_resource(Sleepers::in_format(self.format.clone()))
        .insert_resource(Saves::new(self.slots.clone()))
        .add_message::<GameSaved>()
        .add_message::<GameLoaded>()
        .add_message::<SaveFailed>();
        app.add_systems(InputSchedule, step.in_set(SaveSystems))
            .add_systems(
                AfterTick,
                (sleep::sleep_and_wake, step)
                    .chain()
                    .in_set(SaveSystems)
                    .after(OriginSystems),
            )
            .add_systems(PostTick, count_time)
            .add_systems(Shutdown, finish);
        app.world_mut().add_observer(name_persistent);
        let mut types = app.world_mut().resource_mut::<TypeRegistry>();
        for register in &self.register {
            register(&mut types);
        }
        types.register_component::<Persistent>();
        #[cfg(feature = "save-tools")]
        tools::add(app);
    }
}

/// Every [`Persistent`] entity has an ID that it keeps, for others to
/// remember it by.
fn name_persistent(
    t: On<Insert<Persistent>>,
    known: Query<Has<GameUuid>>,
    mut ids: ResMut<Uuids>,
    mut commands: Commands,
) {
    if known.get(t.entity) == Ok(false) {
        commands.entity(t.entity).try_insert(ids.allocate());
    }
}

/// Gives an ID to those that were made before the plugin was added.
fn give_ids(world: &mut World, entities: impl Iterator<Item = Entity>) {
    for entity in entities {
        if world.get::<GameUuid>(entity).is_none() {
            let id = world.resource_mut::<Uuids>().allocate();
            world.entity_mut(entity).insert(id);
        }
    }
}

/// The game was saved (a message).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct GameSaved {
    pub slot: String,
    /// Whether that was by itself, after [`Saves::autosave`].
    pub auto: bool,
}

/// A saved game is there again (a message): its scenes are ready, and what
/// was near the player when it was saved is awake.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct GameLoaded {
    pub slot: String,
    /// The newest copy was damaged, and this is an older one.
    pub is_older: bool,
    /// What could not be read, and was left out.
    pub problems: Vec<String>,
}

/// The game could not be saved or loaded, and goes on as it was (a message).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct SaveFailed {
    pub slot: String,
    pub problem: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Save { auto: bool },
    Load { slot: String, copy: Option<u32> },
}

/// How it stands with the picture of the next save.
#[derive(Clone, Copy, Debug)]
enum View {
    /// Nothing draws the game.
    Nobody,
    /// Something does.
    Ready,
    /// A save waits for its picture, for that many steps.
    Asked(u32),
    Taken,
}

/// How many steps a save waits for its picture.
const PATIENCE: u32 = 30;

/// Saves and loads the game (a resource): see [the module](self).
#[derive(Resource)]
pub struct Saves {
    slots: Slots,
    slot: Option<String>,
    /// What the player calls the game that is played.
    pub name: String,
    /// What else a list of saves shows of it: the level, the day.
    pub details: BTreeMap<String, Value>,
    /// The picture for the next save, as the bytes of a PNG file. It stays
    /// until there is another.
    pub picture: Option<Vec<u8>>,
    /// How large a picture the renderer takes for every save, without what
    /// is on the screen. None is taken without a size; a game that sets
    /// [`picture`](Self::picture) wants that.
    pub picture_size: Option<(u32, u32)>,
    view: View,
    /// Saves by itself when that much time was played since the last save.
    pub autosave: Option<Duration>,
    /// Whether files are written and read in the background. By itself a
    /// game in a window or a server does that; one that is stepped (tests,
    /// replays, `--ticks`) waits.
    pub background: Option<bool>,
    played: Duration,
    since_save: Duration,
    asks: Vec<Ask>,
    /// Goes up with every game that is started, loaded or left.
    #[cfg(feature = "multiplayer")]
    game: u64,
    /// What sleeps belongs to a game that is over.
    is_over: bool,
    /// Why the last save or load failed, if it did.
    problem: Option<String>,
    /// The save that is being written.
    writing: Option<Writing>,
    loading: Option<Loading>,
    /// The folder of the last save, and the files in it.
    base: Option<(Folder, BTreeSet<String>)>,
    /// Parts of block worlds that differ from the last save, by the name of
    /// the world.
    built: BTreeMap<String, BTreeSet<[i32; 2]>>,
    /// The tiles of the last save, by the name of the map: which loading of
    /// it, and its version.
    tiles: BTreeMap<String, (u64, u64)>,
    /// The changed ground and plants of the last save, by the name of the
    /// terrain.
    #[cfg(feature = "terrain")]
    lands: BTreeMap<String, SavedLand>,
}

/// `world.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct WorldFile {
    version: u32,
    /// The highest ID that was given to an entity.
    last_id: u64,
    scenes: Vec<Opened>,
    /// Which nodes the scenes had for `entities`. Those that are not there
    /// were gone, and others are new in the scenes since. Older saves don't
    /// say.
    #[serde(skip_serializing_if = "Option::is_none")]
    nodes: Option<PersistentNodes>,
    /// The names of the block worlds that `blocks` is about. The other
    /// names there are of grids that are part of what is in `things`.
    block_worlds: Vec<String>,
    /// How far a grid in `things` reaches from its cell, at most.
    #[serde(skip_serializing_if = "is_nothing")]
    widest: f32,
    resources: Components,
    /// What players had who joined.
    #[cfg(feature = "multiplayer")]
    #[serde(default, skip_serializing_if = "Remembered::is_empty")]
    players: Remembered,
    entities: Vec<Record>,
}

fn is_nothing(widest: &f32) -> bool {
    *widest == 0.0
}

impl Saves {
    fn new(slots: Slots) -> Self {
        Self {
            slots,
            slot: None,
            name: String::new(),
            details: BTreeMap::new(),
            picture: None,
            picture_size: Some((320, 180)),
            view: View::Nobody,
            autosave: None,
            background: None,
            played: Duration::ZERO,
            since_save: Duration::ZERO,
            asks: Vec::new(),
            #[cfg(feature = "multiplayer")]
            game: 0,
            is_over: false,
            problem: None,
            writing: None,
            loading: None,
            base: None,
            built: BTreeMap::new(),
            tiles: BTreeMap::new(),
            #[cfg(feature = "terrain")]
            lands: BTreeMap::new(),
        }
    }

    /// The slots on the disk, to list, copy and delete them. Leave the one
    /// that is played alone: [`leave`](Self::leave) it first.
    pub fn slots(&self) -> &Slots {
        &self.slots
    }

    /// Saves and loads in other slots from now on: a folder, or [`Slots`]
    /// that say more. For a game that keeps its saves in a place of its own,
    /// beside its other files of the world that the player picked.
    /// [Leaves](Self::leave) the game that is played;
    /// [`start`](Self::start) or [`load`](Self::load) one after this.
    pub fn set_slots(&mut self, slots: impl Into<Slots>) {
        self.leave();
        self.slots = slots.into();
    }

    /// The newest save of every slot, the last saved first: for a menu.
    /// [`Slots::damaged`] has those that can't be read.
    pub fn list(&self) -> Vec<Saved> {
        self.slots.list().unwrap_or_else(|e| {
            eprintln!("saves: {}: {e}", self.slots.root().display());
            Vec::new()
        })
    }

    /// The slot of the game that is played.
    pub fn slot(&self) -> Option<&str> {
        self.slot.as_deref()
    }

    /// How long this game was played, without the time it stood still.
    pub fn played(&self) -> Duration {
        self.played
    }

    /// A new game that will be saved in `slot`, under the name `name`. What
    /// is in the slot goes with the first saves; [`Slots::free`] finds one
    /// that is empty.
    pub fn start(&mut self, slot: &str, name: &str) {
        let is_first = self.slot.is_none() && !self.is_over;
        self.leave();
        // Without a game before it, what sleeps is of this one.
        self.is_over = !is_first;
        self.slot = Some(slot.to_owned());
        name.clone_into(&mut self.name);
    }

    /// The game is over, and nothing is saved any more: back in the menu.
    /// To save it one last time, call [`save`](Self::save), wait until
    /// [`is_saving`](Self::is_saving) says no, and leave then.
    pub fn leave(&mut self) {
        self.slot = None;
        self.name.clear();
        self.details.clear();
        self.picture = None;
        self.played = Duration::ZERO;
        self.since_save = Duration::ZERO;
        self.loading = None;
        #[cfg(feature = "multiplayer")]
        {
            self.game += 1;
        }
        self.is_over = true;
        self.forget();
    }

    /// Another number for each game that is started or loaded.
    #[cfg(feature = "multiplayer")]
    pub(crate) fn game(&self) -> u64 {
        self.game
    }

    /// The world is another one: nothing in it is in the last save.
    pub(crate) fn forget(&mut self) {
        if let Some(writing) = &mut self.writing {
            writing.is_past = true;
        }
        self.base = None;
        self.built.clear();
        self.tiles.clear();
        #[cfg(feature = "terrain")]
        self.lands.clear();
    }

    /// The same for what belongs to one scene.
    pub(crate) fn forget_scene(&mut self, scene: &str) {
        if let Some(writing) = &mut self.writing {
            writing.closed.push(scene.to_owned());
        }
        if let Some((_, files)) = &mut self.base {
            forget_files(files, scene);
        }
        let of = format!("{}~", file_name(scene));
        self.built.retain(|name, _| !name.starts_with(&of));
        self.tiles.retain(|name, _| !name.starts_with(&of));
        #[cfg(feature = "terrain")]
        self.lands.retain(|name, _| !name.starts_with(&of));
    }

    /// Goes on in another slot, under another name, from the next save on.
    /// The one it was in stays as it was last saved.
    pub fn go_on_in(&mut self, slot: &str, name: &str) {
        self.slot = Some(slot.to_owned());
        name.clone_into(&mut self.name);
    }

    /// Saves the game in its [`slot`](Self::slot), after this tick. Only
    /// taking note of everything is done at once; the files are written in
    /// the background. A [`GameSaved`] or [`SaveFailed`] message follows.
    pub fn save(&mut self) {
        if !self.asks.iter().any(|a| matches!(a, Ask::Save { .. })) {
            self.asks.push(Ask::Save { auto: false });
        }
    }

    /// Loads the newest save of a slot, or the one before if that is
    /// damaged. The game goes on until it is there; then a [`GameLoaded`]
    /// message says so.
    pub fn load(&mut self, slot: &str) {
        self.ask_to_load(slot, None);
    }

    /// Loads one copy of a slot: see [`Slots::copies`].
    pub fn load_copy(&mut self, slot: &str, copy: u32) {
        self.ask_to_load(slot, Some(copy));
    }

    fn ask_to_load(&mut self, slot: &str, copy: Option<u32>) {
        self.asks.retain(|a| !matches!(a, Ask::Load { .. }));
        self.asks.push(Ask::Load {
            slot: slot.to_owned(),
            copy,
        });
    }

    /// Why the game could not be saved or loaded the last time.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// For what draws the game, once a frame: the size of the picture it
    /// has to [`show`](Self::show) now, if any. Without such calls saves go
    /// without a new picture.
    pub fn picture_wanted(&mut self) -> Option<(u32, u32)> {
        match self.view {
            View::Nobody => self.view = View::Ready,
            View::Asked(_) => return self.picture_size,
            _ => {}
        }
        None
    }

    /// The picture that was [wanted](Self::picture_wanted), as a PNG file.
    pub fn show(&mut self, png: Vec<u8>) {
        self.picture = Some(png);
        if matches!(self.view, View::Asked(_)) {
            self.view = View::Taken;
        }
    }

    /// Whether a save is being written, or about to be.
    pub fn is_saving(&self) -> bool {
        self.writing.is_some() || self.asks.iter().any(|a| matches!(a, Ask::Save { .. }))
    }

    /// Whether a saved game is there but for what its scenes wait for.
    fn is_settling(&self) -> bool {
        let stage = self.loading.as_ref().map(|l| &l.stage);
        matches!(stage, Some(LoadStage::Settling(_)))
    }

    /// Whether a saved game is on its way.
    pub fn is_loading(&self) -> bool {
        self.loading.is_some() || self.asks.iter().any(|a| matches!(a, Ask::Load { .. }))
    }
}

/// Whether files are for the background.
fn in_background(world: &World) -> bool {
    let background = world.resource::<Saves>().background;
    background.unwrap_or_else(|| scenes::is_live(world))
}

/// Takes out the files about blocks, tiles and ground of one scene.
fn forget_files(files: &mut BTreeSet<String>, scene: &str) {
    let of = format!("{}~", file_name(scene));
    files.retain(|f| {
        !f.split('/')
            .nth(1)
            .is_some_and(|name| name.starts_with(&of))
    });
}

/// Forgets what slept in a game that is over.
fn end(world: &mut World) {
    if std::mem::take(&mut world.resource_mut::<Saves>().is_over) {
        world.resource_mut::<Sleepers>().clear();
    }
}

fn count_time(clock: Res<Clock>, mut saves: ResMut<Saves>) {
    if saves.slot.is_none() || saves.loading.is_some() {
        return;
    }
    let step = clock.step_duration();
    saves.played += step;
    saves.since_save += step;
    if saves
        .autosave
        .is_some_and(|every| saves.since_save >= every)
        && !saves.is_saving()
    {
        saves.asks.push(Ask::Save { auto: true });
    }
}

/// Does what is left to save when the game ends. It doesn't wait for a
/// picture any more.
fn finish(world: &mut World) {
    finish_writing(world);
    let mut saves = world.resource_mut::<Saves>();
    // One that waits behind a load is about the game that was to be loaded.
    if saves.loading.is_none()
        && let Some(Ask::Save { auto }) = saves.asks.first().cloned()
    {
        saves.asks.remove(0);
        save_asked(world, auto);
        finish_writing(world);
    }
}

/// Waits for the save that is being written.
fn finish_writing(world: &mut World) {
    if let Some(writing) = world.resource_mut::<Saves>().writing.take() {
        let done = wait(world, &writing.job);
        written(world, writing, done);
    }
}

fn wait<T: Send + 'static>(world: &World, job: &JobHandle<Result<T, String>>) -> Result<T, String> {
    let pool = world.resource::<EngineJobs>();
    if pool.is_manual() {
        pool.run_all();
    }
    job.wait().unwrap_or_else(|e| Err(e.message().to_owned()))
}

/// Why the game can't be saved, if it can't.
fn refusal(world: &World) -> Option<&'static str> {
    // Who joined has only a part of the game: its host saves it.
    #[cfg(feature = "multiplayer")]
    if world.get_resource() == Some(&quasar_runtime::Role::Client) {
        return Some("the host saves this game");
    }
    let is_played = world.resource::<Saves>().slot.is_some();
    (!is_played).then_some("no game is played: `Saves::start` one, or load it")
}

/// Starts a save that was asked for, or says why not.
fn save_asked(world: &mut World, auto: bool) {
    world.resource_mut::<Saves>().problem = None;
    match refusal(world) {
        Some(problem) => failed(world, String::new(), problem.into()),
        None => start_saving(world, auto),
    }
}

/// Goes on with what was asked for.
fn step(world: &mut World) {
    end(world);
    let mut saves = world.resource_mut::<Saves>();
    if let Some(writing) = &saves.writing
        && let Some(done) = writing.job.try_take()
    {
        let writing = saves.writing.take().expect("just seen");
        let done = done.unwrap_or_else(|e| Err(e.message().to_owned()));
        written(world, writing, done);
    }
    go_on_loading(world);
    // One after the other, in the order they were asked for.
    loop {
        let mut saves = world.resource_mut::<Saves>();
        if saves.asks.is_empty() || saves.writing.is_some() {
            return;
        }
        match saves.asks[0].clone() {
            Ask::Save { .. } if saves.loading.is_some() => return,
            Ask::Save { auto } => {
                if refusal(world).is_none() && in_background(world) && !has_picture(world) {
                    return;
                }
                world.resource_mut::<Saves>().asks.remove(0);
                save_asked(world, auto);
            }
            Ask::Load { slot, copy } => {
                saves.asks.remove(0);
                saves.problem = None;
                let slots = saves.slots.clone();
                let (of, setup) = (slot.clone(), world.resource::<Setup>().clone());
                let job = world
                    .resource::<EngineJobs>()
                    .spawn(move |_| Ok::<_, io::Error>(read(&slots, &of, copy, &setup)));
                match job {
                    Ok(job) => {
                        let stage = LoadStage::Reading(job);
                        world.resource_mut::<Saves>().loading = Some(Loading { slot, stage });
                        go_on_loading(world);
                    }
                    Err(e) => failed(world, slot, e.message().to_owned()),
                }
            }
        }
    }
}

/// Whether the save can go on: its picture is there, or none will come.
fn has_picture(world: &mut World) -> bool {
    let mut saves = world.resource_mut::<Saves>();
    if saves.picture_size.is_none() {
        return true;
    }
    match saves.view {
        View::Nobody => return true,
        View::Ready => saves.view = View::Asked(0),
        View::Asked(steps) if steps < PATIENCE => saves.view = View::Asked(steps + 1),
        // The window is hidden, for example.
        View::Asked(_) | View::Taken => {
            saves.view = View::Nobody;
            return true;
        }
    }
    false
}

/// Why something was not written, in words for the player.
fn wrong(e: io::Error) -> String {
    match SaveProblem::of(&e) {
        SaveProblem::DiskFull => "the disk is full".into(),
        _ => e.to_string(),
    }
}

fn failed(world: &mut World, slot: String, problem: String) {
    eprintln!("saves: {slot}: {problem}");
    world.resource_mut::<Saves>().problem = Some(problem.clone());
    world.write_message(SaveFailed { slot, problem });
}

/// [`Saves::save`] at once, waiting until it is on the disk: before the game
/// ends, for tests and tools.
pub fn save_now(world: &mut World) -> Result<(), String> {
    finish_writing(world);
    end(world);
    if let Some(problem) = refusal(world) {
        return Err(problem.into());
    }
    at_once(world, |world| {
        start_saving(world, false);
        true
    })
}

/// [`Saves::load`] at once, waiting for everything but what sleeps.
pub fn load_now(world: &mut World, slot: &str) -> Result<(), String> {
    finish_writing(world);
    let mut saves = world.resource_mut::<Saves>();
    saves.load(slot);
    at_once(world, |world| {
        step(world);
        if world.contains_resource::<Scenes>() {
            scenes::step(world);
        }
        !world.resource::<Saves>().is_loading()
    })
}

/// Goes on with `work` until it is done, without the background.
fn at_once(world: &mut World, mut work: impl FnMut(&mut World) -> bool) -> Result<(), String> {
    let mut saves = world.resource_mut::<Saves>();
    let before = saves.background.replace(false);
    saves.problem = None;
    let scenes = world.get_resource_mut::<Scenes>();
    let scenes = scenes.map(|mut s| s.background.replace(false));
    while !work(world) {
        let waits = world.get_resource::<Scenes>();
        if waits.is_some_and(|s| s.is_settling()) && world.resource::<Saves>().is_settling() {
            // What it still waits for needs ticks.
            break;
        }
    }
    let mut saves = world.resource_mut::<Saves>();
    saves.background = before;
    let problem = saves.problem.clone();
    if let Some(before) = scenes {
        world.resource_mut::<Scenes>().background = before;
    }
    problem.map_or(Ok(()), Err)
}
