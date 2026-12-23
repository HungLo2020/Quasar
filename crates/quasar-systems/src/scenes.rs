//! Going from one scene to the next: from the menu to a level, from there to
//! another, or a house added to the town around it.
//!
//! Ask [`Scenes`] for a scene by the name of its file. It is read in the
//! background, with the pictures, models and sounds in it, while the game
//! goes on; then it appears all at once, in place of what was there or
//! beside it, and a [`SceneReady`] message says so.
//!
//! ```
//! use quasar_components::ComponentsPlugin;
//! use quasar_runtime::prelude::*;
//! use quasar_scene::Scene;
//! use quasar_systems::scenes::{Keep, SceneReady, Scenes, ScenesPlugin};
//!
//! let mut app = App::new();
//! // The files are `scenes/*.scene.json`.
//! app.add_plugins((ComponentsPlugin, ScenesPlugin::new("scenes")));
//! # let transform = serde_json::json!({});
//! # let cave = Scene::builder("cave").node("entrance", |n| n.component("Transform", transform)).build();
//! // One made by code works as well.
//! app.world_mut().resource_mut::<Scenes>().define("cave", cave);
//!
//! // The player goes on to the next level, the rest goes with this one.
//! let player = app.world_mut().spawn((Transform::IDENTITY, Keep)).id();
//! # use quasar_components::Transform;
//! let tree = app.world_mut().spawn(Transform::IDENTITY).id();
//! app.add_systems(FixedTick, move |mut ready: MessageReader<SceneReady>, mut commands: Commands| {
//!     for scene in ready.read() {
//!         if let Some(entrance) = scene.node("entrance") {
//!             commands.entity(player).insert(ChildOf(entrance));
//!         }
//!     }
//! });
//!
//! app.world_mut().resource_mut::<Scenes>().open("cave");
//! app.run_ticks(3);
//! assert!(app.world().get_entity(tree).is_err());
//! assert!(app.world().get::<ChildOf>(player).is_some());
//! ```
//!
//! With states (`App::init_state`) a game needs little of its own for
//! menus and a loading screen: [`SceneAppExt::add_state_scene`] shows a scene
//! for as long as the game is in a state, and [`LoadingState`] goes on to the
//! next state when everything is there.

use quasar_assets::AssetFiles;
use quasar_components::level::move_to_level;
use quasar_components::position::{Origins, WorldPosition, catch_up, set_origin};
use quasar_components::sound::Sound;
use quasar_components::ui::{
    UiBar, UiButton, UiChoice, UiLabel, UiPanel, UiPicture, UiSlider, UiSlots, UiTextBox, UiToggle,
};
use quasar_components::{
    AssetRoot, GlobalTransform, InLevel, Level, Persistent, Preloads, Resting, Transform,
};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_ecs::states::{NextState, OnEnter, State, States};
use quasar_jobs::{JobHandle, JobPool};
use quasar_math::DVec3;
use quasar_reflect::{Prepared, TypeRegistry};
use quasar_runtime::{
    App, EngineJobs, FrameTime, FrozenTick, InputSchedule, JobsPlugin, Plugin, TickDeadline,
    TickEnd, TimeSource, WindowState,
};
use quasar_scene::ecs::{SceneId, unknown_fields};
use quasar_scene::{Migrations, Scene};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What scene files end with.
const ENDING: &str = ".scene.json";

/// Lets [`Scenes`] open the scene files of a folder.
#[derive(Clone, Debug, Default)]
pub struct ScenesPlugin {
    folder: Option<AssetFiles>,
    migrations: Migrations,
}

impl ScenesPlugin {
    /// Scenes are the files in `folder` that end with `.scene.json`: a path,
    /// or [`AssetFiles`] that may be packed. What they refer to is in the
    /// [`AssetRoot`].
    pub fn new(folder: impl Into<AssetFiles>) -> Self {
        Self {
            folder: Some(folder.into()),
            migrations: Migrations::new(),
        }
    }

    /// Brings scenes that an older version of the game wrote up to date.
    pub fn with_migrations(mut self, migrations: Migrations) -> Self {
        self.migrations = migrations;
        self
    }
}

/// The systems that bring scenes in, in `Input` and after every tick.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneSystems;

impl Plugin for ScenesPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<EngineJobs>() {
            app.add_plugins(JobsPlugin::default());
        }
        let mut scenes = Scenes::default();
        scenes.files.folder = self.folder.clone();
        scenes.files.migrations = self.migrations.clone();
        app.init_resource::<TypeRegistry>()
            .init_resource::<AssetRoot>()
            .init_resource::<Preloads>()
            .insert_resource(scenes)
            .add_message::<SceneReady>()
            .add_message::<SceneFailed>()
            .add_systems(
                InputSchedule,
                (|w: &mut World| go_on(w, When::Input)).in_set(SceneSystems),
            )
            .add_systems(TickEnd, step.in_set(SceneSystems))
            .add_systems(
                FrozenTick,
                (|w: &mut World| go_on(w, When::Frozen)).in_set(SceneSystems),
            );
        let mut types = app.world_mut().resource_mut::<TypeRegistry>();
        types.register_component::<Keep>().with_default::<Keep>();
        #[cfg(feature = "scene-tools")]
        tools::add(app);
    }
}

/// Lets an entity, with everything below it, stay when [`Scenes::open`] or
/// [`Scenes::close`] takes away what is around it: the player, music that
/// goes on.
///
/// It stays where it was. What it hung on or stood in may be gone: then it
/// is in the main level, on its own. When the scene it came from opens
/// again, it is not made a second time.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keep;

/// The name of the open scene that an entity came with. Its place in the
/// scene is its [`SceneId`].
#[derive(Component, Clone, Debug, PartialEq, Eq, Hash)]
#[component(immutable)]
pub struct OfScene(pub Arc<str>);

/// The components that a scene gave to an entity.
#[derive(Component, Clone, Debug)]
#[component(immutable)]
pub(crate) struct Made(#[cfg_attr(not(feature = "saves"), expect(dead_code))] pub Vec<String>);

/// A scene that was asked for is there (a message).
#[derive(Message, Clone, Debug, PartialEq)]
pub struct SceneReady {
    pub name: String,
    /// It is back because a saved game was loaded: who is in it stays where
    /// the save has them.
    pub loaded: bool,
    nodes: Arc<BTreeMap<String, Entity>>,
}

impl SceneReady {
    /// The entity of the node with the ID `id`; `house/door` for the door in
    /// a prefab.
    pub fn node(&self, id: &str) -> Option<Entity> {
        self.nodes.get(id).copied()
    }

    /// All of them, by ID.
    pub fn nodes(&self) -> impl Iterator<Item = (&str, Entity)> {
        self.nodes.iter().map(|(id, e)| (id.as_str(), *e))
    }
}

/// A scene that was asked for could not be loaded, and all is as before (a
/// message).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct SceneFailed {
    pub name: String,
    pub problem: String,
}

/// Where scenes come from.
#[derive(Clone, Debug, Default)]
struct Files {
    folder: Option<AssetFiles>,
    migrations: Migrations,
    made: BTreeMap<String, Arc<Scene>>,
}

/// How a scene was opened: what [`Scenes::open`] got.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    pub scene: String,
    /// What it is called while it is open.
    pub name: String,
    /// The level it is in, if it has one of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<Level>,
    /// Where it was put.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Transform>,
    /// Those opened first come first.
    #[serde(skip)]
    order: u64,
}

/// Of each scene, by the name it is open under, the nodes in its file that
/// are [`Persistent`] or below one that is.
#[cfg(feature = "saves")]
pub(crate) type PersistentNodes = BTreeMap<String, BTreeSet<String>>;

/// The game's scenes (a resource): which are open, which are on their way,
/// and what to do next. What is asked for happens in that order.
#[derive(Resource, Default)]
pub struct Scenes {
    files: Files,
    open: BTreeMap<String, Opened>,
    /// The nodes of each scene that a save has, as of its file.
    #[cfg(feature = "saves")]
    persistent: PersistentNodes,
    /// How many were ever opened.
    count: u64,
    /// How often [`reopen`](Self::reopen) was called.
    #[cfg(feature = "saves")]
    loads: u64,
    queue: VecDeque<Request>,
    /// How many of the queue are done since it was last empty.
    done: usize,
    /// Of those, whether one failed.
    failed: bool,
    waits: BTreeMap<String, (u32, u32)>,
    /// Whether scenes load in the background. By itself a game in a window
    /// or a server does that; one that is stepped (tests, replays,
    /// `--ticks`) waits, so that every run is the same.
    pub background: Option<bool>,
}

/// A scene that was asked for: say more about it with its methods.
pub struct Request {
    /// The file.
    scene: String,
    name: String,
    kind: Kind,
    level: Option<Level>,
    at: Option<Transform>,
    stage: Stage,
    /// Appears at the same moment as the next one.
    together: bool,
    /// Which [`reopen`](Scenes::reopen) asked for it, for a save or another
    /// host's game. Then what was [`Persistent`] goes even when it has [`Keep`].
    load: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Add,
    Close,
    CloseAll,
}

enum Stage {
    Asked,
    Reading(JobHandle<Result<Read, String>>),
    /// Reads the files in it: how many there are, and what is left.
    Files(Read, usize, Vec<JobHandle<()>>),
    /// It is there, and waits for [`Scenes::wait_for`].
    /// With the frame it appeared in.
    Settling(Arc<BTreeMap<String, Entity>>, u64),
    Failed(String),
}

impl Request {
    /// Gives it another name than that of its file, to add one scene
    /// several times.
    pub fn called(&mut self, name: impl Into<String>) -> &mut Self {
        self.name = name.into();
        self
    }

    /// Makes it a place of its own, beside the main one.
    pub fn as_level(&mut self, level: Level) -> &mut Self {
        self.level = Some(level);
        self
    }

    /// Puts its middle there.
    pub fn at(&mut self, at: Transform) -> &mut Self {
        self.at = Some(at);
        self
    }

    fn fraction(&self) -> f32 {
        match &self.stage {
            Stage::Files(_, all, left) if *all > 0 => {
                0.1 + 0.8 * (all - left.len()) as f32 / *all as f32
            }
            Stage::Files(..) | Stage::Settling(..) => 0.9,
            _ => 0.0,
        }
    }

    fn cancel(self) {
        match self.stage {
            Stage::Reading(job) => job.cancel(),
            Stage::Files(_, _, jobs) => jobs.iter().for_each(JobHandle::cancel),
            _ => {}
        }
    }
}

impl Scenes {
    /// Opens a scene in place of everything there is: when it is loaded,
    /// all entities with a place, on the screen or from a scene go, in all
    /// levels. Only those with [`Keep`] stay, and those that
    /// belong to a state (`OnlyIn`) and not to a scene.
    ///
    /// What was asked for before and isn't there yet is forgotten.
    pub fn open(&mut self, scene: &str) -> &mut Request {
        self.call_off();
        self.ask(scene, Kind::Open)
    }

    /// Takes away all that [`open`](Self::open) does, and brings nothing:
    /// back to the menu. Unlike [`close`](Self::close) this includes what
    /// was spawned while the game ran.
    pub fn close_all(&mut self) {
        self.call_off();
        self.ask("", Kind::CloseAll);
    }

    /// Forgets what isn't there yet.
    fn call_off(&mut self) {
        // One that is there already is only waiting to say so.
        let settling = |r: &Request| matches!(r.stage, Stage::Settling(..));
        let queue = std::mem::take(&mut self.queue);
        for request in queue {
            if settling(&request) {
                self.queue.push_back(request);
            } else {
                request.cancel();
            }
        }
    }

    /// Adds a scene to what is there.
    pub fn add(&mut self, scene: &str) -> &mut Request {
        self.ask(scene, Kind::Add)
    }

    /// Takes away the entities that came with a scene and those below them,
    /// but for those with [`Keep`]. What was spawned since stays, unless it
    /// is below one of them: see [`close_all`](Self::close_all).
    pub fn close(&mut self, name: &str) {
        self.ask(name, Kind::Close);
    }

    fn ask(&mut self, scene: &str, kind: Kind) -> &mut Request {
        let scene = scene.strip_suffix(ENDING).unwrap_or(scene);
        if self.queue.is_empty() || matches!(kind, Kind::Open | Kind::CloseAll) {
            self.failed = false;
        }
        self.queue.push_back(Request {
            scene: scene.to_owned(),
            name: scene.to_owned(),
            kind,
            level: None,
            at: None,
            stage: Stage::Asked,
            together: false,
            load: None,
        });
        self.queue.back_mut().expect("just added")
    }

    fn note(&mut self, request: &Request) {
        self.count += 1;
        let opened = Opened {
            scene: request.scene.clone(),
            name: request.name.clone(),
            level: request.level.clone(),
            at: request.at,
            order: self.count,
        };
        self.open.insert(request.name.clone(), opened);
    }

    /// Gives a scene made by code a name to open it by, as if it were a
    /// file.
    pub fn define(&mut self, name: impl Into<String>, scene: Scene) {
        self.files.made.insert(name.into(), Arc::new(scene));
    }

    /// The names of the scenes that are open, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.open.keys().map(String::as_str)
    }

    /// Whether the scene called `name` is open.
    pub fn is_open(&self, name: &str) -> bool {
        self.open.contains_key(name)
    }

    /// Opens scenes as a save remembers them, all at the same moment. Returns
    /// a number to ask [`is_reopened`](Self::is_reopened) with.
    #[cfg(feature = "saves")]
    pub(crate) fn reopen(&mut self, scenes: &[Opened]) -> u64 {
        self.loads += 1;
        let load = self.loads;
        for (i, opened) in scenes.iter().enumerate() {
            let request = if i == 0 {
                self.open(&opened.scene)
            } else {
                self.add(&opened.scene)
            };
            request.name.clone_from(&opened.name);
            request.level.clone_from(&opened.level);
            request.at = opened.at;
            request.together = i + 1 < scenes.len();
            request.load = Some(load);
        }
        load
    }

    /// Whether the scenes of that [`reopen`](Self::reopen) have just appeared,
    /// and not others that settle before them.
    #[cfg(feature = "saves")]
    pub(crate) fn is_reopened(&self, load: u64) -> bool {
        let first = self.queue.front();
        self.is_settling() && first.is_some_and(|r| r.load == Some(load))
    }

    /// Whether they are here or still to come. If not, one was missing, or
    /// others were asked for since.
    #[cfg(feature = "saves")]
    pub(crate) fn is_reopening(&self, load: u64) -> bool {
        self.queue.iter().any(|r| r.load == Some(load))
    }

    /// Forgets all that was asked for: a save without scenes is loaded.
    #[cfg(feature = "saves")]
    pub(crate) fn forget_all(&mut self) {
        self.queue.drain(..).for_each(Request::cancel);
        self.done = 0;
    }

    /// What [`reopen`](Self::reopen) takes to have the same scenes again.
    #[cfg(feature = "saves")]
    pub(crate) fn opened(&self) -> Vec<Opened> {
        let mut all: Vec<Opened> = self.open.values().cloned().collect();
        all.sort_by_key(|o| o.order);
        all
    }

    /// Which nodes of the open scenes a save has, unless they are gone.
    #[cfg(feature = "saves")]
    pub(crate) fn persistent(&self) -> PersistentNodes {
        let open = |(name, _): &(&String, _)| self.open.contains_key(*name);
        let all = self.persistent.iter().filter(open);
        all.map(|(name, nodes)| (name.clone(), nodes.clone()))
            .collect()
    }

    /// The file of the open scene called `name`.
    #[cfg(feature = "multiplayer")]
    pub(crate) fn file_of(&self, name: &str) -> Option<String> {
        self.open.get(name).map(|o| o.scene.clone())
    }

    /// Whether there is anything still to come.
    pub fn is_loading(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Whether one of the scenes that were last asked for could not be
    /// loaded.
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    /// The name of the scene that comes next.
    pub fn next(&self) -> Option<&str> {
        self.queue.front().map(|r| r.name.as_str())
    }

    /// How much of what was asked for is there, from 0 to 1: for a bar on a
    /// loading screen.
    pub fn progress(&self) -> f32 {
        if self.queue.is_empty() {
            return 1.0;
        }
        let all = (self.done + self.queue.len()) as f32;
        let started: f32 = self.queue.iter().map(Request::fraction).sum();
        let (done, of) = self
            .waits
            .values()
            .fold((0, 0), |sum, w| (sum.0 + w.0, sum.1 + w.1));
        let waiting = if of == 0 {
            0.0
        } else {
            done as f32 / of as f32
        };
        ((self.done as f32 + started + 0.1 * waiting) / all).min(1.0)
    }

    /// Whether a scene has just appeared, and is only [ready](SceneReady)
    /// when nothing has to be [waited for](Self::wait_for).
    pub fn is_settling(&self) -> bool {
        let first = self.queue.front();
        first.is_some_and(|r| matches!(r.stage, Stage::Settling(..)))
    }

    /// Makes a new scene wait until something in it is done: ground that
    /// has to grow, a server that has to answer. Call it again with how far
    /// it is; it is over when `done` is `of`. The blocks around the player
    /// of a `VoxelWorld` are waited for like this.
    ///
    /// Do this while a scene [is settling](Self::is_settling).
    pub fn wait_for(&mut self, what: &str, done: u32, of: u32) {
        if done >= of {
            self.waits.remove(what);
        } else {
            self.waits.insert(what.to_owned(), (done, of));
        }
    }

    /// The names of all scenes there are to open, in order.
    pub fn all(&self) -> Vec<String> {
        let mut found: BTreeSet<String> = self.files.made.keys().cloned().collect();
        let files = self.files.folder.iter().flat_map(|f| f.list("", true));
        let names = files.flatten();
        found.extend(names.filter_map(|f| Some(f.strip_suffix(ENDING)?.to_owned())));
        found.into_iter().collect()
    }
}

/// A scene with all that can be done to it outside of the world.
struct Read {
    nodes: Vec<Node>,
    /// The files it names.
    files: Vec<String>,
}

struct Node {
    /// The names of its components.
    made: Vec<String>,
    path: String,
    parent: Option<String>,
    name: String,
    components: Vec<Prepared>,
}

/// What reading a scene takes, to do it on another thread.
#[derive(Clone)]
struct Reader {
    files: Files,
    assets: AssetFiles,
    types: TypeRegistry,
}

impl Reader {
    fn of(world: &World, scenes: &Scenes) -> Self {
        let root = world.get_resource::<AssetRoot>().cloned();
        let types = world.get_resource::<TypeRegistry>().cloned();
        Self {
            files: scenes.files.clone(),
            assets: root.unwrap_or_default().0,
            types: types.unwrap_or_default(),
        }
    }

    fn read(&self, scene: &str) -> Result<Read, String> {
        let made = match self.files.made.get(scene) {
            Some(made) => made.clone(),
            None => {
                let path = format!("{scene}{ENDING}");
                let files = self.files.folder.as_ref();
                let files = files.ok_or("the ScenesPlugin has no folder")?;
                let text = files.read_text(&path).map_err(|e| e.to_string())?;
                let scene = Scene::from_text_migrated(&text, &self.files.migrations);
                Arc::new(scene.map_err(|e| e.to_string())?)
            }
        };
        let flat = made.flatten(&self.assets).map_err(|e| e.to_string())?;
        for problem in unknown_fields(&self.types, &flat) {
            eprintln!("scene {scene}: {problem}");
        }
        let mut files = BTreeSet::new();
        let mut nodes = Vec::new();
        for node in flat {
            let made = node.components.keys().cloned().collect();
            let mut components = Vec::new();
            for (name, value) in node.components {
                if name != "Text" {
                    find_paths(&value, &mut files);
                }
                let ready = self.types.prepare(&name, value);
                components.push(ready.map_err(|e| format!("{}: {name}: {e}", node.path))?);
            }
            nodes.push(Node {
                made,
                path: node.path,
                parent: node.parent,
                name: node.name,
                components,
            });
        }
        Ok(Read {
            nodes,
            files: files.into_iter().collect(),
        })
    }
}

/// Everything in `value` that may be the path of a file.
fn find_paths(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::String(s) if s.contains('.') && !s.contains(char::is_control) => {
            found.insert(s.clone());
        }
        Value::Object(map) => map.values().for_each(|v| find_paths(v, found)),
        Value::Array(items) => items.iter().for_each(|v| find_paths(v, found)),
        _ => {}
    }
}

/// Whether the game runs in real time, and not as fast as it can.
pub(crate) fn is_live(world: &World) -> bool {
    matches!(world.get_resource(), Some(TimeSource::Real))
        && (world.contains_resource::<WindowState>() || world.contains_resource::<TickDeadline>())
}

/// Goes on with what was asked for.
pub(crate) fn step(world: &mut World) {
    go_on(world, When::Tick);
}

/// When scenes go on. A new one is ready once everyone had the time to say
/// that it has to [wait](Scenes::wait_for).
enum When {
    /// Before the ticks of a frame, of which there may be none.
    Input,
    Tick,
    /// In place of a tick in a game that stands still, where the systems of
    /// ticks don't run but those of `Extract` do, once a frame.
    Frozen,
}

fn frame(world: &World) -> u64 {
    world.get_resource::<FrameTime>().map_or(0, |t| t.frame)
}

fn go_on(world: &mut World, when: When) {
    let mut scenes = world.resource_mut::<Scenes>();
    if scenes.queue.is_empty() {
        return;
    }
    let background = scenes.background;
    let mut queue = std::mem::take(&mut scenes.queue);
    let background = background.unwrap_or_else(|| is_live(world));
    let reader = Reader::of(world, world.resource::<Scenes>());
    let preloads = world.resource::<Preloads>().clone();
    let pool = world.resource::<EngineJobs>().0.clone();
    if background {
        for request in &mut queue {
            advance(request, &reader, &preloads, &pool);
        }
        if pool.is_manual() {
            pool.run_all();
        }
    }
    while let Some(first) = queue.front() {
        if first.kind == Kind::Close {
            let name = first.name.clone();
            clear(world, Some(&name), false);
            world.resource_mut::<Scenes>().open.remove(&name);
        } else if first.kind == Kind::CloseAll {
            clear(world, None, false);
        } else if let Stage::Settling(nodes, since) = &first.stage {
            let seen = match when {
                When::Input => false,
                When::Tick => true,
                When::Frozen => *since < frame(world),
            };
            // Nobody waits for what a saved game is about to replace.
            let is_new = |r: &Request| !matches!(r.stage, Stage::Settling(..));
            let goes = queue.iter().any(|r| r.load.is_some() && is_new(r));
            if !seen || !(goes || world.resource::<Scenes>().waits.is_empty()) {
                break;
            }
            let ready = SceneReady {
                name: first.name.clone(),
                loaded: first.load.is_some(),
                nodes: nodes.clone(),
            };
            world.write_message(ready);
        } else {
            // Those that appear together.
            let count = 1 + queue.iter().take_while(|r| r.together).count();
            let count = count.min(queue.len());
            let mut all: Vec<Request> = queue.drain(..count).collect();
            for request in &mut all {
                if matches!(request.stage, Stage::Asked) && !background {
                    request.stage = match reader.read(&request.scene) {
                        Ok(read) => Stage::Files(read, 0, Vec::new()),
                        Err(e) => Stage::Failed(e),
                    };
                }
            }
            let is_done = |r: &Request| match &r.stage {
                Stage::Files(_, _, left) => left.is_empty(),
                stage => matches!(stage, Stage::Failed(_)),
            };
            if !all.iter().all(is_done) {
                all.into_iter().rev().for_each(|r| queue.push_front(r));
                break;
            }
            if all[0].kind == Kind::Add && world.resource::<Scenes>().is_open(&all[0].name) {
                all[0].stage = Stage::Failed("it is open already".into());
            }
            let failed = all.iter().position(|r| matches!(r.stage, Stage::Failed(_)));
            if let Some(failed) = failed {
                let request = all.swap_remove(failed);
                if let Stage::Failed(problem) = request.stage {
                    fail(world, request.name, problem);
                }
                world.resource_mut::<Scenes>().done += count;
                continue;
            }
            for request in &mut all {
                appear(world, request);
            }
            all.into_iter().rev().for_each(|r| queue.push_front(r));
            // Others see it first, and may want it to be waited for.
            break;
        }
        queue.pop_front();
        world.resource_mut::<Scenes>().done += 1;
    }
    let mut scenes = world.resource_mut::<Scenes>();
    // What was asked for while this ran, by a hook of a component.
    queue.append(&mut scenes.queue);
    scenes.queue = queue;
    if scenes.queue.is_empty() {
        scenes.done = 0;
    }
    #[cfg(feature = "saves")]
    if scenes.is_settling() && world.contains_resource::<crate::saves::Saves>() {
        crate::saves::go_on_loading(world);
    }
}

/// Puts a scene that was read into the world.
fn appear(world: &mut World, request: &mut Request) {
    let Stage::Files(read, ..) = std::mem::replace(&mut request.stage, Stage::Asked) else {
        return;
    };
    if request.kind == Kind::Open {
        clear(world, None, request.load.is_some());
    }
    let nodes = bring_in(world, request, read);
    // What loads around a player looks at where they are before the next tick
    // works it out.
    quasar_components::propagate_transforms(world);
    request.stage = Stage::Settling(Arc::new(nodes), frame(world));
    let mut scenes = world.resource_mut::<Scenes>();
    scenes.waits.clear();
    scenes.note(request);
}

fn fail(world: &mut World, name: String, problem: String) {
    eprintln!("scene {name}: {problem}");
    world.resource_mut::<Scenes>().failed = true;
    world.write_message(SceneFailed { name, problem });
}

/// Reads on in the background, without waiting.
fn advance(request: &mut Request, reader: &Reader, preloads: &Preloads, pool: &JobPool) {
    if matches!(request.kind, Kind::Close | Kind::CloseAll) {
        return;
    }
    request.stage = match std::mem::replace(&mut request.stage, Stage::Asked) {
        Stage::Asked => {
            let (reader, scene) = (reader.clone(), request.scene.clone());
            let job = pool.spawn(move |_| Ok::<_, std::io::Error>(reader.read(&scene)));
            // A full queue is asked again next time.
            job.map_or(Stage::Asked, Stage::Reading)
        }
        Stage::Reading(job) => match job.try_take() {
            None => Stage::Reading(job),
            Some(Ok(Ok(read))) => {
                let known = read.files.iter().filter(|f| preloads.knows(f));
                let jobs: Vec<_> = known
                    .filter_map(|file| {
                        let (preloads, file) = (preloads.clone(), file.clone());
                        let assets = reader.assets.clone();
                        // One that finds no room is read when it is needed.
                        pool.spawn(move |_| {
                            preloads.read(&assets, &file);
                            Ok::<_, std::io::Error>(())
                        })
                        .ok()
                    })
                    .collect();
                Stage::Files(read, jobs.len(), jobs)
            }
            Some(Ok(Err(e))) => Stage::Failed(e),
            Some(Err(e)) => Stage::Failed(e.message().to_owned()),
        },
        Stage::Files(read, all, mut left) => {
            left.retain(|job| job.try_take().is_none());
            Stage::Files(read, all, left)
        }
        other => other,
    };
}

/// Makes the entities of a scene.
fn bring_in(world: &mut World, request: &Request, read: Read) -> BTreeMap<String, Entity> {
    let of = OfScene(request.name.as_str().into());
    let mut kept = world.query_filtered::<(Entity, &SceneId, &OfScene), Allow<Resting>>();
    let kept: BTreeMap<String, Entity> = kept
        .iter(world)
        .filter(|(_, _, scene)| **scene == of)
        .map(|(e, id, _)| (id.0.clone(), e))
        .collect();
    let mut root = None;
    if let Some(level) = &request.level {
        root = Some(world.spawn((level.clone(), of.clone())).id());
    }
    if let Some(at) = request.at {
        let mut place = world.spawn((at, Name::new(request.name.clone()), of.clone()));
        if let Some(level) = root {
            place.insert(ChildOf(level));
        }
        root = Some(place.id());
    }
    // A scene file says where things are in the world.
    let origins = world.get_resource::<Origins>();
    let origin = origins.map_or(DVec3::ZERO, |o| o.of(InLevel::MAIN));
    let far = root.is_none() && origin != DVec3::ZERO;
    #[cfg(feature = "saves")]
    {
        let mut persistent = BTreeSet::new();
        for node in &read.nodes {
            let is_below = (node.parent.as_ref()).is_some_and(|p| persistent.contains(p));
            if is_below || node.made.iter().any(|c| c == "Persistent") {
                persistent.insert(node.path.clone());
            }
        }
        let mut scenes = world.resource_mut::<Scenes>();
        scenes.persistent.insert(request.name.clone(), persistent);
    }
    let mut nodes = BTreeMap::new();
    let mut open = Vec::new();
    let mut stayed = HashSet::new();
    for node in read.nodes {
        let below = node.parent.as_ref().is_some_and(|p| stayed.contains(p));
        if let Some(entity) = kept.get(&node.path) {
            nodes.insert(node.path.clone(), *entity);
            stayed.insert(node.path);
            continue;
        }
        if below {
            // It went while its parent stayed: a crate picked up and eaten.
            stayed.insert(node.path);
            continue;
        }
        let mut entity = world.spawn((SceneId(node.path.clone()), of.clone(), Made(node.made)));
        if !node.name.is_empty() {
            entity.insert(Name::new(node.name));
        }
        let parent = node.parent.as_ref().and_then(|p| nodes.get(p).copied());
        if let Some(parent) = parent.or(root) {
            entity.insert(ChildOf(parent));
        }
        for component in node.components {
            component.insert(&mut entity);
        }
        let id = entity.id();
        if far {
            if parent.is_none()
                && !entity.contains::<WorldPosition>()
                && let Some(at) = entity.get::<Transform>()
            {
                let at = at.translation.as_dvec3();
                entity.insert(WorldPosition(at));
            }
            open.push(id);
        }
        nodes.insert(node.path, id);
    }
    for entity in open {
        catch_up(world, entity, DVec3::ZERO);
    }
    nodes
}

type Goes = Or<(
    With<Transform>,
    With<Level>,
    With<SceneId>,
    With<OfScene>,
    With<Sound>,
    With<UiPanel>,
    With<UiLabel>,
    With<UiButton>,
    With<UiPicture>,
    Or<(
        With<UiBar>,
        With<UiSlider>,
        With<UiToggle>,
        With<UiTextBox>,
        With<UiChoice>,
        With<UiSlots>,
    )>,
)>;

/// Takes away one scene, or everything.
///
/// `afresh`: a save brings back what is [`Persistent`], so it goes whatever
/// else is on it.
pub(crate) fn clear(world: &mut World, only: Option<&str>, afresh: bool) {
    let mut found = world.query_filtered::<(Entity, Option<&OfScene>), (Goes, Allow<Resting>)>();
    let mut going: Vec<Entity> = found
        .iter(world)
        .filter(|(_, of)| only.is_none_or(|name| of.is_some_and(|of| &*of.0 == name)))
        .map(|(e, _)| e)
        .collect();
    if afresh {
        let mut saved = world.query_filtered::<Entity, (With<Persistent>, Allow<Resting>)>();
        going.extend(saved.iter(world));
    }
    // The same in every run.
    going.sort_by_key(|e| e.index());
    let mut found = world.query_filtered::<
        (Entity, Has<Keep>, Has<OfScene>, Has<Persistent>),
        (Or<(With<Keep>, With<OnlyIn>)>, Allow<Resting>),
    >();
    let mut staying: Vec<Entity> = found
        .iter(world)
        .filter(|(_, keep, of_scene, persists)| {
            !(afresh && *persists) && (*keep || (only.is_none() && !of_scene))
        })
        .map(|(e, ..)| e)
        .collect();
    staying.sort_by_key(|e| e.index());
    let stay: HashSet<Entity> = staying.iter().copied().collect();
    let is_below = |world: &World, entity: Entity, those: &HashSet<Entity>| {
        let mut next = Some(entity);
        while let Some(entity) = next {
            if those.contains(&entity) {
                return true;
            }
            next = world.get::<ChildOf>(entity).map(ChildOf::parent);
        }
        false
    };
    going.retain(|e| !is_below(world, *e, &stay));
    let go: HashSet<Entity> = going.iter().copied().collect();
    for entity in staying {
        let above = world.get::<ChildOf>(entity).map(ChildOf::parent);
        let Some(above) = above else { continue };
        if is_below(world, above, &stay) || !is_below(world, above, &go) {
            continue;
        }
        match world.get::<GlobalTransform>(entity) {
            Some(at) if world.get::<Transform>(entity).is_some() => {
                let (scale, rotation, translation) = at.0.to_scale_rotation_translation();
                let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
                let origins = world.get_resource_or_init::<Origins>();
                let place = origins.to_world(level, translation);
                let at = Transform {
                    translation: origins.to_local(InLevel::MAIN, place),
                    rotation,
                    scale,
                };
                move_to_level(world, entity, InLevel::MAIN, at);
            }
            _ => {
                world.entity_mut(entity).remove::<ChildOf>();
            }
        }
    }
    #[cfg(feature = "saves")]
    forget_saves(world, only, &going);
    for entity in going {
        // Its parent may have taken it along.
        if let Ok(entity) = world.get_entity_mut(entity) {
            entity.despawn();
        }
    }
    if only.is_none() {
        if let Some(mut scenes) = world.get_resource_mut::<Scenes>() {
            scenes.open.clear();
        }
        // What comes next starts where its file says.
        set_origin(world, InLevel::MAIN, DVec3::ZERO);
    }
}

/// What goes is not to be saved, nor what slept beside it.
#[cfg(feature = "saves")]
fn forget_saves(world: &mut World, only: Option<&str>, going: &[Entity]) {
    use crate::saves::{Saves, Sleepers};
    let level = |e: &Entity| world.get::<Level>(*e).map(|l| l.name.clone());
    let levels: Vec<String> = going.iter().filter_map(level).collect();
    if let Some(mut sleepers) = world.get_resource_mut::<Sleepers>() {
        match only {
            None => sleepers.clear(),
            Some(_) => levels.iter().for_each(|l| sleepers.forget(l)),
        }
    }
    if let Some(mut saves) = world.get_resource_mut::<Saves>() {
        match only {
            None => saves.forget(),
            Some(scene) => saves.forget_scene(scene),
        }
    }
}

/// [`Scenes::open`] at once, waiting for everything: for the first scene,
/// tests and tools. Returns its entities, by the ID of their node.
pub fn open_now(world: &mut World, scene: &str) -> Result<BTreeMap<String, Entity>, String> {
    let scenes = world.get_resource::<Scenes>();
    let scenes = scenes.ok_or("the ScenesPlugin has no folder")?;
    let scene = scene.strip_suffix(ENDING).unwrap_or(scene);
    let read = Reader::of(world, scenes).read(scene)?;
    let mut request = Scenes::default();
    let request = request.ask(scene, Kind::Open);
    clear(world, None, false);
    let nodes = bring_in(world, request, read);
    let mut scenes = world.resource_mut::<Scenes>();
    scenes.note(request);
    world.write_message(SceneReady {
        name: scene.to_owned(),
        loaded: false,
        nodes: Arc::new(nodes.clone()),
    });
    Ok(nodes)
}

/// Another one of a node, with all below it, as it is in the scene file. It
/// belongs to no scene and hangs on nothing.
#[cfg(feature = "multiplayer")]
pub(crate) fn copy_node(world: &mut World, scene: &str, node: &str) -> Result<Entity, String> {
    let scenes = world.get_resource::<Scenes>();
    let scenes = scenes.ok_or("the ScenesPlugin has no folder")?;
    let read = Reader::of(world, scenes).read(scene)?;
    let mut made: BTreeMap<String, Entity> = BTreeMap::new();
    for part in read.nodes {
        let parent = part.parent.as_ref().and_then(|p| made.get(p).copied());
        if part.path != node && parent.is_none() {
            continue;
        }
        let mut entity = world.spawn_empty();
        if !part.name.is_empty() {
            entity.insert(Name::new(part.name));
        }
        if let Some(parent) = parent {
            entity.insert(ChildOf(parent));
        }
        for component in part.components {
            component.insert(&mut entity);
        }
        made.insert(part.path, entity.id());
    }
    let first = made.get(node).copied();
    let first = first.ok_or_else(|| format!("scene {scene} has no {node}"))?;
    // A scene file says where things are in the world.
    let at = world
        .get::<Transform>(first)
        .map(|t| t.translation.as_dvec3());
    let origin = world.get_resource_or_init::<Origins>().of(InLevel::MAIN);
    if let Some(at) = at.filter(|_| origin != DVec3::ZERO) {
        if world.get::<WorldPosition>(first).is_none() {
            world.entity_mut(first).insert(WorldPosition(at));
        }
        catch_up(world, first, DVec3::ZERO);
    }
    Ok(first)
}

/// Scenes that go with the state of a game.
pub trait SceneAppExt {
    /// Shows a scene for as long as the game is in `state`: a menu, a
    /// loading screen, the display over the game, the pause menu. It is
    /// there at once, so keep it small; [`Scenes::open`] is for levels, and
    /// leaves it alone.
    fn add_state_scene<S: States>(&mut self, state: S, scene: &str) -> &mut Self;
}

impl SceneAppExt for App {
    fn add_state_scene<S: States>(&mut self, state: S, scene: &str) -> &mut Self {
        let scene = scene.strip_suffix(ENDING).unwrap_or(scene).to_owned();
        let only = OnlyIn::state(state.clone());
        self.add_systems(OnEnter(state), move |world: &mut World| {
            let scenes = world.get_resource::<Scenes>();
            let read = scenes.map_or(Err("the ScenesPlugin has no folder".into()), |s| {
                Reader::of(world, s).read(&scene)
            });
            match read {
                Ok(read) => show(world, read, &only),
                Err(e) => eprintln!("scene {scene}: {e}"),
            }
        })
    }
}

/// Makes the entities of a scene that belongs to a state.
fn show(world: &mut World, read: Read, only: &OnlyIn) {
    let mut nodes: BTreeMap<String, Entity> = BTreeMap::new();
    for node in read.nodes {
        let mut entity = world.spawn(SceneId(node.path.clone()));
        if !node.name.is_empty() {
            entity.insert(Name::new(node.name));
        }
        match node.parent.as_ref().and_then(|p| nodes.get(p)) {
            Some(parent) => entity.insert(ChildOf(*parent)),
            None => entity.insert(only.clone()),
        };
        for component in node.components {
            component.insert(&mut entity);
        }
        nodes.insert(node.path, entity.id());
    }
}

/// Leaves a state when all scenes that were asked for are there. With
/// [`SceneAppExt::add_state_scene`] for the loading screen, going to a level
/// is two lines: ask for the scene, and go to the state.
///
/// ```
/// # use quasar_components::ComponentsPlugin;
/// # use quasar_runtime::prelude::*;
/// # use quasar_systems::scenes::{LoadingState, SceneAppExt, Scenes, ScenesPlugin};
/// #[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// enum Screen { Menu, Loading, Playing }
///
/// fn play(mut scenes: ResMut<Scenes>, mut screen: ResMut<NextState<Screen>>) {
///     scenes.open("level-1");
///     screen.set(Screen::Loading);
/// }
///
/// let mut app = App::new();
/// app.add_plugins((ComponentsPlugin, ScenesPlugin::new("scenes")))
///     .init_state(Screen::Menu)
///     .add_state_scene(Screen::Menu, "menu")
///     .add_state_scene(Screen::Loading, "loading")
///     .add_plugins(LoadingState::new(Screen::Loading, Screen::Playing, Screen::Menu));
/// ```
#[derive(Clone, Debug)]
pub struct LoadingState<S: States> {
    during: S,
    then: S,
    otherwise: S,
    least: Duration,
}

impl<S: States> LoadingState<S> {
    /// From `during` to `then`, or to `otherwise` when a scene could not be
    /// loaded or a game not be joined.
    pub fn new(during: S, then: S, otherwise: S) -> Self {
        Self {
            during,
            then,
            otherwise,
            least: Duration::ZERO,
        }
    }

    /// Stays for at least that long, so that a loading screen doesn't
    /// flash by. Only in real time.
    pub fn at_least(mut self, time: Duration) -> Self {
        self.least = time;
        self
    }
}

impl<S: States> Plugin for LoadingState<S> {
    fn build(&self, app: &mut App) {
        let of = self.clone();
        let go = move |scenes: Res<Scenes>,
                       now: Option<Res<State<S>>>,
                       next: Option<ResMut<NextState<S>>>,
                       live: (Option<Res<WindowState>>, Option<Res<TimeSource>>),
                       #[cfg(feature = "saves")] saves: Option<Res<crate::saves::Saves>>,
                       #[cfg(feature = "multiplayer")] others: Option<
            Res<crate::multiplayer::Multiplayer>,
        >,
                       #[cfg(feature = "multiplayer")] mut joins: Local<bool>,
                       mut since: Local<Option<Instant>>| {
            let (Some(now), Some(mut next)) = (now, next) else {
                return;
            };
            if *now.get() != of.during {
                *since = None;
                #[cfg(feature = "multiplayer")]
                {
                    *joins = false;
                }
                return;
            }
            let since = *since.get_or_insert_with(Instant::now);
            #[cfg(feature = "saves")]
            if saves.is_some_and(|s| s.is_loading()) {
                return;
            }
            #[cfg(feature = "multiplayer")]
            if let Some(others) = others {
                if others.is_joining() {
                    *joins = true;
                    return;
                }
                // It ended before it began, perhaps before we even looked.
                let nothing = !scenes.is_loading() && scenes.names().next().is_none();
                if others.problem().is_some() && (*joins || nothing) {
                    *joins = false;
                    next.set(of.otherwise.clone());
                    return;
                }
            }
            let live = live.0.is_some() && matches!(live.1.as_deref(), Some(TimeSource::Real));
            if scenes.has_failed() && !scenes.is_loading() {
                next.set(of.otherwise.clone());
            } else if !scenes.is_loading() && (!live || since.elapsed() >= of.least) {
                next.set(of.then.clone());
            }
        };
        app.add_systems(InputSchedule, go.clone())
            .add_systems(TickEnd, go.clone())
            .add_systems(FrozenTick, go);
    }

    fn name(&self) -> &str {
        std::any::type_name::<Self>()
    }
}

#[cfg(feature = "scene-tools")]
mod tools {
    use super::*;
    use quasar_tools::{ConsoleExt, RemoteExt};
    use serde_json::json;

    /// The console command `scene` and the remote query `scenes`.
    pub fn add(app: &mut App) {
        let help =
            "scene [open <name> | add <name> | close <name>]: show or change the open scenes";
        app.add_console_command("scene", help, move |world, args| {
            let mut scenes = world.resource_mut::<Scenes>();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let known = |scenes: &Scenes, name: &str| {
                let all = scenes.all();
                let name = name.strip_suffix(ENDING).unwrap_or(name);
                if all.iter().any(|n| n == name) {
                    return Ok(());
                }
                let all = all.join(", ");
                Err(format!("there is no scene \"{name}\"; there is {all}"))
            };
            match args[..] {
                [] => {
                    let open: Vec<&str> = scenes.names().collect();
                    return Ok(open.join(", "));
                }
                ["open", name] => {
                    known(&scenes, name)?;
                    scenes.open(name);
                }
                ["add", name] => {
                    known(&scenes, name)?;
                    scenes.add(name);
                }
                ["close", name] if scenes.is_open(name) => scenes.close(name),
                ["close", name] => return Err(format!("no scene \"{name}\" is open")),
                _ => return Err(format!("usage: {help}")),
            }
            Ok(String::new())
        })
        .add_remote_query("scenes", |world, _| {
            let scenes = world.resource::<Scenes>();
            Ok(json!({
                "open": scenes.names().collect::<Vec<_>>(),
                "all": scenes.all(),
                "loading": scenes.next(),
                "progress": scenes.progress(),
            }))
        });
    }
}
