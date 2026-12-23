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
mod names;
pub(crate) mod record;
mod sleep;
mod things;

pub use format::{Checked, ReadableFiles, SaveFormat, SavePart};
pub use quasar_components::Persistent;
use quasar_storage::slots::NewCopy;
pub use quasar_storage::slots::{PICTURE, SaveInfo, Saved, Slots};
pub use record::{Above, Components, Node, Record};
pub use sleep::Sleepers;
pub use things::{Commit, ThingNews, ThingPlace, ThingSaves};

#[cfg(feature = "multiplayer")]
use crate::multiplayer::Remembered;
use crate::scenes::{self, Opened, Scenes};
use format::{Folder, Format};
use names::file_name;
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use quasar_components::Resting;
use quasar_components::position::{OriginSystems, catch_up, set_origin};
use quasar_components::{GlobalTransform, InLevel, propagate_transforms};
use quasar_ecs::prelude::*;
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
use quasar_ecs::query::Allow;
use quasar_jobs::JobHandle;
use quasar_reflect::{TypeRegistry, reflect_resource, reflect_set_resource, short_name};
use quasar_runtime::{
    AfterTick, App, Clock, EngineJobs, InputSchedule, JobsPlugin, Plugin, PostTick, Shutdown,
};
use record::{Placer, level_called};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sleep::Region;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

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
            app.add_plugins(JobsPlugin { workers: Some(0) });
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

/// The changes to a land, and those to its plants.
#[cfg(feature = "terrain")]
type SavedLand = (quasar_terrain::Changes, Option<quasar_terrain::Plants>);

struct Writing {
    slot: String,
    auto: bool,
    /// The world it is of is gone: another one was opened, or another game.
    is_past: bool,
    /// Scenes of it that were closed since.
    closed: Vec<String>,
    /// What has to be written again if this fails.
    things: BTreeSet<Region>,
    built: BTreeMap<String, BTreeSet<[i32; 2]>>,
    job: JobHandle<Result<Done, String>>,
}

struct Done {
    path: PathBuf,
    files: BTreeSet<String>,
    /// Regions whose file could not be read, and is that of the save before.
    unread: BTreeSet<Region>,
    problems: Vec<String>,
}

struct Loading {
    slot: String,
    stage: LoadStage,
}

enum LoadStage {
    Reading(JobHandle<Result<Found, String>>),
    /// Its scenes are on their way, asked for with that number.
    Scenes(Box<Found>, u64),
    /// All is there, but the scenes may still wait for something.
    Settling(GameLoaded),
}

/// A save that was read.
struct Found {
    saved: Saved,
    folder: Folder,
    /// Its files, by the names that Quasar has for them.
    files: BTreeSet<String>,
    is_older: bool,
    data: WorldFile,
    blocks: BTreeMap<String, Vec<Built>>,
    tiles: BTreeMap<String, SavedTiles>,
    lands: BTreeMap<String, SavedLands>,
}

/// What was built in a part of a block world.
#[cfg(feature = "voxel")]
type Built = quasar_voxel_world::live::VoxelChanges;
#[cfg(not(feature = "voxel"))]
type Built = ();

#[cfg(feature = "voxel")]
fn read_built(format: &Format, folder: &Folder, name: &str) -> Result<Built, String> {
    let (part, bytes) = format.bytes(folder, name)?;
    let built = format.0.read_blocks(&part, bytes);
    built.map_err(|e| format!("{}: {e}", format.0.file(&part)))
}
#[cfg(not(feature = "voxel"))]
fn read_built(_: &Format, _: &Folder, _: &str) -> Result<Built, String> {
    Ok(())
}

/// The changes of a map, and the texts of the parts of a big tile world.
#[cfg(feature = "tilemap")]
type SavedTiles = (Option<crate::tilemap::GridChanges>, Vec<String>);
#[cfg(not(feature = "tilemap"))]
type SavedTiles = ();

/// Adds the file with a whole map, or with a part of one.
#[cfg(feature = "tilemap")]
fn read_tiles(tiles: &mut SavedTiles, text: String, is_whole: bool) -> serde_json::Result<()> {
    if is_whole {
        tiles.0 = Some(serde_json::from_str(&text)?);
    } else {
        // What it says is for the map, which is not there yet.
        serde_json::from_str::<serde::de::IgnoredAny>(&text)?;
        tiles.1.push(text);
    }
    Ok(())
}
#[cfg(not(feature = "tilemap"))]
fn read_tiles(_: &mut SavedTiles, _: String, _: bool) -> serde_json::Result<()> {
    Ok(())
}

/// The changed ground and plants of a landscape.
#[cfg(feature = "terrain")]
type SavedLands = crate::terrain::RestoredLand;
#[cfg(not(feature = "terrain"))]
type SavedLands = ();

#[cfg(feature = "terrain")]
fn read_land(land: &mut SavedLands, text: &str, is_ground: bool) -> Result<(), String> {
    let list = match is_ground {
        true => &mut land.land,
        false => &mut land.plants,
    };
    list.push(quasar_terrain::Squares::from_json(text).map_err(|e| e.to_string())?);
    Ok(())
}
#[cfg(not(feature = "terrain"))]
fn read_land(_: &mut SavedLands, _: &str, _: bool) -> Result<(), String> {
    Ok(())
}

/// `world.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct WorldFile {
    version: u32,
    /// The highest ID that was given to an entity.
    last_id: u64,
    scenes: Vec<Opened>,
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

fn failed(world: &mut World, slot: String, problem: String) {
    eprintln!("saves: {slot}: {problem}");
    world.resource_mut::<Saves>().problem = Some(problem.clone());
    world.write_message(SaveFailed { slot, problem });
}

/// A file of a save: the name that Quasar has for it, and its content.
type NewFile = (String, Content);

/// What makes the content of a file, when it is written.
enum Content {
    Text(Box<dyn FnOnce() -> Result<String, String> + Send>),
    #[cfg(feature = "voxel")]
    Blocks(quasar_voxel_world::live::VoxelSnapshot),
    /// From the files of another save.
    #[cfg(feature = "voxel")]
    Copied(Box<dyn FnOnce() -> Result<Built, String> + Send>),
}

impl Content {
    fn text(make: impl FnOnce() -> Result<String, String> + Send + 'static) -> Self {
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
fn start_saving(world: &mut World, auto: bool) {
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
fn written(world: &mut World, writing: Writing, done: Result<Done, String>) {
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

/// The name that a block world or a map has in a save.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
fn name_in_save(world: &World, entity: Entity) -> Option<String> {
    let of = world.get::<crate::scenes::OfScene>(entity);
    let node = world.get::<quasar_scene::ecs::SceneId>(entity);
    if let (Some(of), Some(node)) = (of, node) {
        let name = [&*of.0, &*node.0].map(file_name).join("~");
        return Some(name);
    }
    let id = world.get::<GameUuid>(entity)?;
    Some(format!("{:x}", id.0))
}

/// Notes the blocks that were changed. Returns the block worlds and which
/// parts of them are written.
#[cfg(feature = "voxel")]
fn save_blocks(
    world: &mut World,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
    use crate::voxel::Voxels;
    use grids::region_of;
    let mut worlds = BTreeMap::new();
    let mut waiting =
        world.query_filtered::<Entity, (With<crate::voxel::RestoredBlocks>, Allow<Resting>)>();
    let waiting: Vec<Entity> = waiting.iter(world).collect();
    for entity in &waiting {
        if let Some(name) = name_in_save(world, *entity) {
            keep_files(world, &format!("blocks/{name}/"), same);
            worlds.insert(name, BTreeSet::new());
        }
    }
    let mut all = world.query_filtered::<Entity, (With<Voxels>, Allow<Resting>)>();
    let all: Vec<Entity> = all.iter(world).filter(|e| !waiting.contains(e)).collect();
    for entity in all {
        let Some(name) = name_in_save(world, entity) else {
            continue;
        };
        // The game saves it itself, or not at all.
        if grids::is_apart(world, entity) {
            continue;
        }
        let mut voxels = world.get_mut::<Voxels>(entity).expect("just found");
        let edited = voxels.take_edited();
        let mut saves = world.resource_mut::<Saves>();
        let mut regions = saves.built.remove(&name).unwrap_or_default();
        regions.extend(edited.into_iter().map(region_of));
        let base = saves.base.as_ref().map(|(_, files)| files);
        let is_new = base.is_none();
        let folder = format!("blocks/{name}/");
        for file in base.into_iter().flatten() {
            if file.starts_with(&folder) {
                same.insert(file.clone());
            }
        }
        let voxels = world.get::<Voxels>(entity).expect("just found");
        if is_new {
            regions.extend(voxels.volume().edited_chunks().into_iter().map(region_of));
        }
        let part = |region| voxels.snapshot(|chunk| region_of(chunk) == region);
        grids::write(&name, &regions, part, files, same);
        worlds.insert(name, regions);
    }
    worlds
}

/// Notes the blocks of what sleeps. Returns which parts are written.
#[cfg(feature = "voxel")]
fn save_sleeping(
    world: &mut World,
    files: &mut Vec<NewFile>,
    same: &mut BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
    let mut built = std::mem::take(&mut world.resource_mut::<Saves>().built);
    let sleepers = world.resource::<Sleepers>();
    let last = world.resource::<Saves>().base.as_ref();
    let from = sleepers.base.as_ref().map(|b| (b, sleepers.format()));
    let written = sleepers.grids.save(
        |name| built.remove(name).unwrap_or_default(),
        last.map(|(_, files)| files),
        from,
        files,
        same,
    );
    world.resource_mut::<Saves>().built = built;
    written
}

#[cfg(not(feature = "voxel"))]
fn save_blocks(
    _: &mut World,
    _: &mut Vec<NewFile>,
    _: &mut BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<[i32; 2]>> {
    BTreeMap::new()
}

/// Keeps the files of a block world or a map whose changes were loaded, but
/// that has yet to start: nobody was near, or its level rests.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
fn keep_files(world: &World, start: &str, same: &mut BTreeSet<String>) {
    let base = world.resource::<Saves>().base.as_ref();
    let files = base.into_iter().flat_map(|(_, files)| files);
    same.extend(files.filter(|f| f.starts_with(start)).cloned());
}

/// A chunk of a tile world and where it is.
#[cfg(feature = "tilemap")]
type PlacedChunk = ((i32, i32), crate::tilemap::TileChunk);

/// Notes the tiles that were changed.
#[cfg(feature = "tilemap")]
fn save_tiles(world: &mut World, files: &mut Vec<NewFile>, same: &mut BTreeSet<String>) {
    use crate::tilemap::world::{RestoredChunks, write_chunks};
    use crate::tilemap::{RestoredTiles, TileGrid, TileWorldState};
    /// Chunks along the sides of a part of a big world that has a file.
    const PART: i32 = 8;
    let mut waiting = world.query_filtered::<Entity, (
        Or<(With<RestoredTiles>, With<RestoredChunks>)>,
        Allow<Resting>,
    )>();
    let waiting: Vec<Entity> = waiting.iter(world).collect();
    for entity in &waiting {
        if let Some(name) = name_in_save(world, *entity) {
            keep_files(world, &format!("tiles/{name}.json"), same);
            keep_files(world, &format!("tiles/{name}/"), same);
        }
    }
    let mut all = world.query_filtered::<Entity, (With<TileGrid>, Allow<Resting>)>();
    let all: Vec<Entity> = all.iter(world).filter(|e| !waiting.contains(e)).collect();
    let old = std::mem::take(&mut world.resource_mut::<Saves>().tiles);
    let mut tiles = BTreeMap::new();
    for entity in all {
        let Some(name) = name_in_save(world, entity) else {
            continue;
        };
        let mut note = |name: String, now: (u64, u64), content: Content| {
            let file = format!("tiles/{name}.json");
            if old.get(&name) == Some(&now) {
                same.insert(file);
            } else {
                files.push((file, content));
            }
            tiles.insert(name, now);
        };
        let mut both =
            world.query_filtered::<(&mut TileGrid, &mut TileWorldState), Allow<Resting>>();
        if let Ok((mut grid, mut state)) = both.get_mut(world, entity) {
            // Changed are only the notes on what changed.
            let grid = grid.bypass_change_detection();
            let mut parts: BTreeMap<(i32, i32), (u64, Vec<PlacedChunk>)> = BTreeMap::new();
            for (at, (chunk, number)) in state.changed(grid).into_iter().flatten() {
                let part = parts.entry((at.0.div_euclid(PART), at.1.div_euclid(PART)));
                let (newest, chunks) = part.or_default();
                *newest = number.max(*newest);
                chunks.push((at, chunk));
            }
            for ((x, y), (newest, chunks)) in parts {
                let content = move || write_chunks(&chunks);
                note(
                    format!("{name}/{x}.{y}"),
                    (grid.id(), newest),
                    Content::text(content),
                );
            }
            continue;
        }
        let grid = world.get::<TileGrid>(entity).expect("just found");
        if !grid.differs() {
            continue;
        }
        let now = (grid.id(), grid.version() + grid.liquid_version());
        let grid = grid.clone();
        let content = move || {
            let changes = grid.changes();
            if changes.is_empty() {
                return Ok(String::new());
            }
            serde_json::to_string(&changes).map_err(|e| e.to_string())
        };
        note(name, now, Content::text(content));
    }
    world.resource_mut::<Saves>().tiles = tiles;
}

#[cfg(not(feature = "tilemap"))]
fn save_tiles(_: &mut World, _: &mut Vec<NewFile>, _: &mut BTreeSet<String>) {}

/// Notes the ground and the plants that were changed while playing.
#[cfg(feature = "terrain")]
fn save_lands(world: &mut World, files: &mut Vec<NewFile>, same: &mut BTreeSet<String>) {
    use crate::foliage::TerrainPlants;
    use crate::terrain::{RestoredLand, TerrainLand};
    use quasar_components::Terrain;
    use quasar_terrain::Squares;
    /// Squares along the sides of a part that has a file.
    const PART: i32 = 8;
    type Place = (i32, i32);
    /// The squares of each part, and whether one is not as it was.
    fn parts(
        squares: &BTreeSet<Place>,
        is_new: impl Fn(Place) -> bool,
    ) -> BTreeMap<Place, (bool, Vec<Place>)> {
        let mut parts: BTreeMap<Place, (bool, Vec<Place>)> = BTreeMap::new();
        for at in squares {
            let part = parts.entry((at.0.div_euclid(PART), at.1.div_euclid(PART)));
            let (new, all) = part.or_default();
            *new |= is_new(*at);
            all.push(*at);
        }
        parts
    }
    fn write(all: &[Place], one: impl Fn(Place) -> Option<String>) -> Result<String, String> {
        let mut squares = Squares::default();
        for at in all {
            if let Some(text) = one(*at) {
                let square = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                squares.set(*at, Some(square));
            }
        }
        Ok(squares.to_json())
    }
    let mut all = world.query_filtered::<(Entity, &Terrain), Allow<Resting>>();
    // Those with a folder of their own save themselves.
    let all = all.iter(world).filter(|(_, t)| t.saves.is_empty());
    let all: Vec<Entity> = all.map(|(e, _)| e).collect();
    let old = std::mem::take(&mut world.resource_mut::<Saves>().lands);
    let mut lands = BTreeMap::new();
    for entity in all {
        let Some(name) = name_in_save(world, entity) else {
            continue;
        };
        let land = world.get::<TerrainLand>(entity);
        let Some(land) = land.filter(|_| world.get::<RestoredLand>(entity).is_none()) else {
            keep_files(world, &format!("land/{name}/"), same);
            keep_files(world, &format!("plants/{name}/"), same);
            continue;
        };
        let old = old.get(&name);
        let mut note = |file: String, is_new: bool, content: Content| {
            if is_new {
                files.push((file, content));
            } else {
                same.insert(file);
            }
        };
        let changes = land.changes().clone();
        let is_new = |at| old.is_none_or(|(old, _)| !old.is_same(&changes, at));
        for ((x, z), (new, all)) in parts(land.unsaved(), is_new) {
            let (changes, grounds) = (changes.clone(), land.shared_grounds());
            let content = move || write(&all, |at| changes.to_json(at, &grounds));
            note(
                format!("land/{name}/{x}.{z}.json"),
                new,
                Content::text(content),
            );
        }
        let plants = world.get::<TerrainPlants>(entity);
        let plants = plants.filter(|p| !p.saves_itself());
        if let Some(plants) = plants {
            let old = old.and_then(|(_, plants)| plants.as_ref());
            let is_new = |at| old.is_none_or(|old| !old.is_same(plants, at));
            for ((x, z), (new, all)) in parts(plants.unsaved(), is_new) {
                let of = (**plants).clone();
                let content = move || write(&all, |at| of.to_json(at));
                note(
                    format!("plants/{name}/{x}.{z}.json"),
                    new,
                    Content::text(content),
                );
            }
        }
        lands.insert(name, (changes, plants.map(|p| (**p).clone())));
    }
    world.resource_mut::<Saves>().lands = lands;
}

#[cfg(not(feature = "terrain"))]
fn save_lands(_: &mut World, _: &mut Vec<NewFile>, _: &mut BTreeSet<String>) {}

/// Reads a save, or the one before if the newest is damaged.
fn read(slots: &Slots, slot: &str, copy: Option<u32>, setup: &Setup) -> Result<Found, String> {
    let copies = slots.copies(slot).map_err(|e| e.to_string())?;
    let newest = copies.first().map(|c| c.copy);
    let damaged = slots.is_damaged(slot).unwrap_or(false);
    let what = match damaged {
        true => "the save is damaged",
        false => "there is no save",
    };
    let mut problem = format!("{what} in \"{slot}\"");
    for saved in copies {
        if copy.is_some_and(|c| c != saved.copy) {
            continue;
        }
        // In place there is only one.
        let in_place = saved.copy == 0;
        let is_older = copy.is_none() && !in_place && (newest != Some(saved.copy) || damaged);
        match read_copy(saved, is_older, setup) {
            Ok(found) => return Ok(found),
            Err(Wrong::Newer(e)) => return Err(e),
            Err(Wrong::Damaged(e)) => {
                eprintln!("saves: {slot}: {e}");
                problem = e;
            }
        }
    }
    Err(problem)
}

/// Why a copy can't be loaded.
enum Wrong {
    /// Perhaps the one before it can.
    Damaged(String),
    /// An older copy may work, but what was played since would be lost
    /// without a word: that is for the player to choose, by its number.
    Newer(String),
}

impl From<String> for Wrong {
    fn from(problem: String) -> Self {
        Self::Damaged(problem)
    }
}

fn read_copy(saved: Saved, is_older: bool, setup: &Setup) -> Result<Found, Wrong> {
    let Setup {
        upgrades, format, ..
    } = setup;
    let (folder, files) = format.open(saved.path.clone(), saved.info.files.keys());
    let read = |name: &str| format.text(&folder, name);
    let text = read("world.json")?;
    let mut data: WorldFile =
        serde_json::from_str(&text).map_err(|e| format!("world.json: {e}"))?;
    if data.version > upgrades.version {
        return Err(Wrong::Newer(format!(
            "it was saved by a newer version of the game ({}, this is {})",
            data.version, upgrades.version
        )));
    }
    Upgrades::run(&upgrades.resources, data.version, &mut data.resources);
    data.entities.iter_mut().for_each(|r| r.upgrade(upgrades));
    #[cfg(feature = "multiplayer")]
    data.players.each_record(|r| r.upgrade(upgrades));
    let mut blocks: BTreeMap<String, Vec<Built>> = BTreeMap::new();
    for world in &mut data.block_worlds {
        *world = names::renamed(world);
        blocks.insert(world.clone(), Vec::new());
    }
    let mut tiles: BTreeMap<String, SavedTiles> = BTreeMap::new();
    let mut lands: BTreeMap<String, SavedLands> = BTreeMap::new();
    for file in &files {
        let mut parts = file.split('/');
        match (parts.next(), parts.next()) {
            (Some("blocks"), Some(world)) => {
                // The others are read when they wake up.
                let Some(built) = blocks.get_mut(world) else {
                    continue;
                };
                built.push(read_built(format, &folder, file)?);
            }
            (Some("tiles"), Some(map)) => {
                let whole = parts.next().is_none();
                let map = map.trim_end_matches(".json").to_owned();
                let read = read_tiles(tiles.entry(map).or_default(), read(file)?, whole);
                read.map_err(|e| format!("{file}: {e}"))?;
            }
            (Some(what @ ("land" | "plants")), Some(terrain)) => {
                let land = lands.entry(terrain.to_owned()).or_default();
                let read = read_land(land, &read(file)?, what == "land");
                read.map_err(|e| format!("{file}: {e}"))?;
            }
            _ => {}
        }
    }
    Ok(Found {
        saved,
        folder,
        files,
        is_older,
        data,
        blocks,
        tiles,
        lands,
    })
}

/// Goes on with a saved game that is on its way. Also called when scenes
/// have just appeared, so that nobody sees them as they are in their files.
pub(crate) fn go_on_loading(world: &mut World) {
    let Some(loading) = world.resource_mut::<Saves>().loading.take() else {
        return;
    };
    let Loading { slot, stage } = loading;
    let stage = match stage {
        LoadStage::Reading(job) => {
            let found = if in_background(world) {
                match job.try_take() {
                    None => {
                        let stage = LoadStage::Reading(job);
                        world.resource_mut::<Saves>().loading = Some(Loading { slot, stage });
                        return;
                    }
                    Some(found) => found.unwrap_or_else(|e| Err(e.message().to_owned())),
                }
            } else {
                wait(world, &job)
            };
            match found {
                Err(e) => return failed(world, slot, e),
                Ok(found) if found.data.scenes.is_empty() => {
                    if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
                        scenes.forget_all();
                    }
                    scenes::clear(world, None, true);
                    LoadStage::Settling(put_back(world, found))
                }
                Ok(found) => {
                    let Some(mut scenes) = world.get_resource_mut::<Scenes>() else {
                        let problem = "it has scenes, and the game has no ScenesPlugin";
                        return failed(world, slot, problem.into());
                    };
                    let load = scenes.reopen(&found.data.scenes);
                    LoadStage::Scenes(Box::new(found), load)
                }
            }
        }
        LoadStage::Scenes(found, load) => {
            let scenes = world.resource::<Scenes>();
            if scenes.is_reopened(load) {
                LoadStage::Settling(put_back(world, *found))
            } else if scenes.is_reopening(load) {
                LoadStage::Scenes(found, load)
            } else {
                return failed(world, slot, "its scenes could not be opened".into());
            }
        }
        LoadStage::Settling(loaded) => {
            if world
                .get_resource::<Scenes>()
                .is_some_and(Scenes::is_loading)
            {
                LoadStage::Settling(loaded)
            } else {
                world.write_message(loaded);
                return;
            }
        }
    };
    world.resource_mut::<Saves>().loading = Some(Loading { slot, stage });
}

/// Puts everything of a save in its place. The scenes are there.
fn put_back(world: &mut World, found: Found) -> GameLoaded {
    let Found {
        saved,
        folder,
        files,
        is_older,
        data,
        blocks,
        tiles,
        lands,
    } = found;
    let mut problems = Vec::new();
    let picture = saved.picture().and_then(|p| std::fs::read(p).ok());
    let mut sleepers = world.resource_mut::<Sleepers>();
    sleepers.start(
        folder.clone(),
        files.iter().filter_map(|f| Region::from_file(f)),
    );
    sleepers.widest = data.widest;
    #[cfg(feature = "voxel")]
    sleepers.grids.start(&files, &data.block_worlds);
    let mut saves = world.resource_mut::<Saves>();
    saves.forget();
    #[cfg(feature = "multiplayer")]
    {
        saves.game += 1;
    }
    saves.is_over = false;
    saves.slot = Some(saved.slot.clone());
    saves.name = saved.info.name;
    saves.details = saved.info.details;
    saves.picture = picture;
    saves.played = Duration::try_from_secs_f64(saved.info.played).unwrap_or_default();
    saves.since_save = Duration::ZERO;
    saves.base = Some((folder, files));

    #[cfg(feature = "multiplayer")]
    crate::multiplayer::remember(world, data.players);
    world.resource_mut::<Uuids>().skip_to(data.last_id);
    for (name, value) in data.resources {
        if let Err(e) = reflect_set_resource(world, &name, value) {
            eprintln!("saves: {name}: {e}");
            problems.push(format!("{name}: {e}"));
        }
    }
    let mut placer = Placer::new(world, &mut problems);
    let mut hanging = Vec::new();
    // Every level counts from where it did before things are put in it, so
    // that all their numbers are good as they are.
    let (levels, others): (Vec<_>, Vec<_>) = data
        .entities
        .into_iter()
        .partition(|r| r.components.contains_key("Level"));
    let mut counted = BTreeSet::new();
    if let Some(r) = levels.iter().chain(&others).find(|r| r.on.is_none()) {
        set_origin(world, InLevel::MAIN, r.origin);
    }
    for record in levels.into_iter().chain(others) {
        if let Some(Above::Level(name)) = &record.on
            && !counted.contains(name)
            && let Some(level) = level_called(world, name)
        {
            counted.insert(name.clone());
            set_origin(world, InLevel::new(level), record.origin);
        }
        let (on, origin) = (record.on.clone(), record.origin);
        let entity = placer.place(world, record);
        hanging.push((entity, on, origin));
    }
    for (entity, on, origin) in hanging {
        if let Some(on) = on {
            placer.hang(world, entity, &on);
        }
        catch_up(world, entity, origin);
    }
    placer.finish(world);
    propagate_transforms(world);
    // Until `sleep_and_wake` had a look.
    if let Some(mut scenes) = world.get_resource_mut::<Scenes>()
        && scenes.is_settling()
    {
        scenes.wait_for("things", 0, 1);
    }
    restore_blocks(world, blocks, &mut problems);
    restore_tiles(world, tiles, &mut problems);
    restore_lands(world, lands, &mut problems);
    GameLoaded {
        slot: saved.slot,
        is_older,
        problems,
    }
}

/// The entities that have a name in saves, by it.
#[cfg(any(feature = "voxel", feature = "tilemap", feature = "terrain"))]
fn by_name<C: Component>(world: &mut World) -> std::collections::HashMap<String, Entity> {
    let mut all = world.query_filtered::<Entity, (With<C>, Allow<Resting>)>();
    let all: Vec<Entity> = all.iter(world).collect();
    let named = |e| Some((name_in_save(world, e)?, e));
    all.into_iter().filter_map(named).collect()
}

#[cfg(feature = "voxel")]
fn restore_blocks(
    world: &mut World,
    blocks: BTreeMap<String, Vec<Built>>,
    problems: &mut Vec<String>,
) {
    use crate::voxel::{RestoredBlocks, VoxelWorld, begin_with};
    let entities = by_name::<VoxelWorld>(world);
    for (name, changes) in blocks {
        let Some(entity) = entities.get(&name).copied() else {
            // A world that nobody changed is no loss.
            if !changes.is_empty() {
                problems.push(names::homeless("blocks", &name));
            }
            continue;
        };
        // A body never is without its blocks.
        if world.get::<VoxelWorld>(entity).is_some_and(|w| w.whole) {
            match begin_with(world, entity, &changes) {
                Ok(()) => continue,
                Err(e) => problems.push(e),
            }
        }
        world.entity_mut(entity).insert(RestoredBlocks(changes));
    }
}

#[cfg(not(feature = "voxel"))]
fn restore_blocks(_: &mut World, _: BTreeMap<String, Vec<Built>>, _: &mut Vec<String>) {}

#[cfg(feature = "tilemap")]
fn restore_tiles(
    world: &mut World,
    tiles: BTreeMap<String, SavedTiles>,
    problems: &mut Vec<String>,
) {
    use crate::tilemap::{RestoredTiles, TileMap, world::RestoredChunks};
    let entities = by_name::<TileMap>(world);
    for (name, (all, chunks)) in tiles {
        let Some(entity) = entities.get(&name) else {
            problems.push(names::homeless("tiles", &name));
            continue;
        };
        if !chunks.is_empty() {
            world.entity_mut(*entity).insert(RestoredChunks(chunks));
        }
        if let Some(changes) = all {
            world.entity_mut(*entity).insert(RestoredTiles(changes));
        }
    }
}

#[cfg(not(feature = "tilemap"))]
fn restore_tiles(_: &mut World, _: BTreeMap<String, SavedTiles>, _: &mut Vec<String>) {}

#[cfg(feature = "terrain")]
fn restore_lands(
    world: &mut World,
    lands: BTreeMap<String, SavedLands>,
    problems: &mut Vec<String>,
) {
    let entities = by_name::<quasar_components::Terrain>(world);
    for (name, land) in lands {
        match entities.get(&name) {
            Some(entity) => {
                world.entity_mut(*entity).insert(land);
            }
            None => problems.push(names::homeless("ground and plants", &name)),
        }
    }
}

#[cfg(not(feature = "terrain"))]
fn restore_lands(_: &mut World, _: BTreeMap<String, SavedLands>, _: &mut Vec<String>) {}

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

#[cfg(feature = "save-tools")]
mod tools {
    use super::*;
    use quasar_tools::{ConsoleExt, RemoteExt};
    use serde_json::json;

    /// The console commands `save` and `load`, and the remote query `saves`.
    pub fn add(app: &mut App) {
        let help = "save [slot]: save the game, in its slot or another";
        app.add_console_command("save", help, |world, args| {
            let mut saves = world.resource_mut::<Saves>();
            match args {
                [] if saves.slot.is_none() => return Err("name a slot: save <slot>".into()),
                [] => {}
                [slot] if saves.slot.is_none() => saves.start(slot, slot),
                [slot] if saves.slot.as_ref() == Some(slot) => {}
                [slot] => saves.go_on_in(slot, slot),
                _ => return Err("usage: save [slot]".into()),
            }
            saves.save();
            Ok(String::new())
        })
        .add_console_command("load", "load <slot>: load a saved game", |world, args| {
            let mut saves = world.resource_mut::<Saves>();
            let list = saves.list();
            match args {
                [slot] if list.iter().any(|s| s.slot == *slot) => {
                    saves.load(slot);
                    Ok(String::new())
                }
                _ => {
                    let all: Vec<_> = list.iter().map(|s| s.slot.as_str()).collect();
                    Err(format!("usage: load <slot>; there is {}", all.join(", ")))
                }
            }
        })
        .add_remote_query("saves", |world, _| {
            let saves = world.resource::<Saves>();
            let list = saves.list();
            let list = list.iter().map(|s| {
                json!({
                    "slot": s.slot,
                    "name": s.info.name,
                    "saved_at": s.info.saved_at,
                    "played": s.info.played,
                    "details": s.info.details,
                    "path": s.path,
                })
            });
            Ok(json!({
                "slot": saves.slot(),
                "saving": saves.is_saving(),
                "loading": saves.is_loading(),
                "asleep": world.resource::<Sleepers>().count(),
                "list": list.collect::<Vec<_>>(),
            }))
        });
    }
}
