//! Block worlds for games on Quasar's runtime: [`VoxelPlugin`] runs the
//! entities that have a [`VoxelWorld`].
//!
//! It gives each of them a [`Voxels`] component: the blocks themselves,
//! loaded and lit around the camera or the [`VoxelViewer`]s. Game systems
//! read and change blocks through it.
//!
//! ```
//! use quasar_systems::voxel::{VoxelPlugin, VoxelViewer, VoxelWorld, Voxels};
//! use quasar_math::IVec3;
//! use quasar_runtime::prelude::*;
//!
//! # let dir = std::env::temp_dir().join(format!("quasar-voxel-doc-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir).unwrap();
//! # std::fs::write(dir.join("blocks.toml"), r##"
//! # [[block]]
//! # name = "grass"
//! # color = "#50a040"
//! # [[block]]
//! # name = "lamp"
//! # color = "#ffe0a0"
//! # light = 14
//! # "##).unwrap();
//! fn build(mut worlds: Query<&mut Voxels>) {
//!     for mut world in &mut worlds {
//!         world.set(IVec3::new(0, 3, 0), "lamp").unwrap();
//!     }
//! }
//!
//! let mut app = App::new();
//! # app.insert_resource(quasar_components::AssetRoot::folder(dir.clone()));
//! app.add_plugins(VoxelPlugin).add_systems(FixedTick, build);
//! let world = app.world_mut().spawn(VoxelWorld::new("blocks.toml")).id();
//! app.world_mut().spawn(VoxelViewer::default());
//! app.startup();
//! app.run_ticks(2);
//! let voxels = app.world().get::<Voxels>(world).unwrap();
//! assert_eq!(voxels.name(IVec3::new(5, -1, 5)), "grass");
//! assert_eq!(voxels.light(IVec3::new(0, 1, 0)).block, 12);
//! # std::fs::remove_dir_all(dir).unwrap();
//! ```
//!
//! # Things made of blocks
//!
//! A [`VoxelWorld::grid`] is a ship, a vehicle or a falling wall: all of it
//! is always there, and with a [`Body`](quasar_components::physics::Body) it
//! moves by physics. [`Voxels`] works the same on it. When it is cut in two,
//! the smaller part becomes an entity of its own ([`VoxelSplit`]).
//! [`VoxelGrids::pick`] finds the block under a ray among the world and all
//! of these.
//!
//! Each of their blocks has light, from the world around and from lamps, and
//! they light and shade the world in turn: [`VoxelLight`].
//!
//! # A game's own terrain
//!
//! [`VoxelTerrains`] holds what [`VoxelWorld::terrain`] can name. One gets
//! the world's [`VoxelSetup`] and may change any part of it: where the
//! blocks come from, how light spreads, how blocks become geometry and what
//! else each cell holds.
//!
//! ```
//! use quasar_systems::voxel::{VoxelPlugin, VoxelTerrains};
//! # use quasar_runtime::prelude::*;
//! # use quasar_voxel::{Chunk, ChannelId, Cube16, Schema, VoxelSource};
//! # use quasar_math::IVec3;
//! struct Layers { block: ChannelId<u16>, stone: u16 }
//! impl VoxelSource<Cube16> for Layers {
//!     fn generate(&self, _: &Schema, at: IVec3, _lod: u32, chunk: &mut Chunk<Cube16>) {
//!         if at.y % 3 == 0 {
//!             chunk.fill(self.block, self.stone);
//!         }
//!     }
//! }
//! # let mut app = App::new();
//! app.add_plugins(VoxelPlugin);
//! app.world_mut().resource_mut::<VoxelTerrains>().add("layers", |_world, setup| {
//!     let stone = setup.blocks.find("stone").ok_or("the layers need a stone block")?;
//!     let block = setup.channels.block;
//!     Ok(setup.with_source(Layers { block, stone }))
//! });
//! ```

mod grids;
#[cfg(feature = "voxel-tools")]
mod inspect;
mod lighting;
mod space;
mod start;

pub use grids::{VoxelGrids, VoxelHit, VoxelSplit, split_off};
#[cfg(feature = "voxel-tools")]
pub use inspect::{inspect, inspect_in};
pub use lighting::{VoxelLight, VoxelLighting, light_at};
pub use quasar_components::voxel::*;
pub use quasar_voxel_world::live::{
    BlockSet, CellLight, ChunkState, FarGround, MeshFeed, VoxelChanges, VoxelSetup, Voxels,
    VoxelsConfig,
};
pub use space::{CellSpace, cell_at, placed};
pub use start::{create, has_same_blocks, lend, take_back};

use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::render::{Camera, PreviewEye};
use quasar_components::{
    AssetRoot, ComponentsPlugin, Elsewhere, GlobalTransform, InLevel, Viewpoint,
};
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_reflect::TypeRegistry;
use quasar_runtime::{
    App, Clock, EngineJobs, Extract, Plugin, TickDeadline, TickEnd, TimeSource, WindowState,
};
use quasar_voxel_world::live::Viewer;
use start::{Parts, Started, start};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a file that is missing or has a mistake in it is left alone,
/// and how often block files are looked at for changes.
const RETRY: Duration = Duration::from_secs(1);

/// Runs the game's [`VoxelWorld`]s and registers the components for scenes
/// and the editor.
pub struct VoxelPlugin;

/// The systems that run block worlds: loading in `TickEnd`, geometry in
/// `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoxelSystems {
    /// Starts worlds, and loads and lights the blocks around the viewers.
    Load,
    /// Makes the geometry of what changed, if something draws it.
    Mesh,
    /// Works out the light between grids, after `Load`.
    Light,
}

impl Plugin for VoxelPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin);
        app.init_resource::<TypeRegistry>()
            .init_resource::<AssetRoot>()
            .init_resource::<VoxelTerrains>()
            .init_resource::<VoxelLoading>()
            .init_resource::<BlockFiles>()
            .add_systems(TickEnd, load.in_set(VoxelSystems::Load))
            .add_systems(LoadNow, load.in_set(VoxelSystems::Load))
            .add_systems(
                Extract,
                (
                    load.run_if(is_still).in_set(VoxelSystems::Load),
                    mesh.in_set(VoxelSystems::Mesh),
                )
                    .chain(),
            );
        grids::add(app);
        lighting::add(app);
        #[cfg(feature = "scenes")]
        app.add_systems(quasar_runtime::PostTick, hold_scene)
            .add_systems(TickEnd, hold_scene.after(VoxelSystems::Load))
            .add_systems(quasar_runtime::FrozenTick, hold_scene)
            .add_systems(Extract, hold_scene.after(VoxelSystems::Load));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<VoxelWorld>()
            .with_default::<VoxelWorld>()
            .register_component::<VoxelViewer>()
            .with_default::<VoxelViewer>()
            .register_component::<VoxelOutline>()
            .with_default::<VoxelOutline>();
        #[cfg(feature = "voxel-tools")]
        quasar_tools::RemoteExt::add_remote_query(app, "voxel.inspect", inspect);
    }
}

/// Loads everything around the viewers, for [`load_now`].
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LoadNow;

/// Starts the block worlds in `world` and loads everything around the
/// viewers, waiting for it: behind a loading screen, or before the first
/// tick of a server or a test.
pub fn load_now(world: &mut World) {
    #[cfg(feature = "content")]
    crate::content::ready(world);
    // Not what nobody is near.
    quasar_components::level::rest_now(world);
    quasar_components::propagate_transforms(world);
    let mut loading = world.resource_mut::<VoxelLoading>();
    let before = std::mem::replace(&mut *loading, VoxelLoading::Wait);
    world.run_schedule(LoadNow);
    world.insert_resource(before);
}

/// Whether a tick waits for terrain (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoxelLoading {
    /// In a window or a server loop, terrain loads in the background. A
    /// game that is stepped (tests, replays, `--ticks`) waits for it, so
    /// that every run is the same.
    #[default]
    Automatic,
    Background,
    Wait,
}

type Build = Arc<dyn Fn(&VoxelWorld, VoxelSetup) -> Result<VoxelSetup, String> + Send + Sync>;

/// The kinds of ground by the name [`VoxelWorld::terrain`] has for them (a
/// resource).
#[derive(Resource, Clone)]
pub struct VoxelTerrains {
    kinds: BTreeMap<String, Build>,
    always: Vec<Build>,
}

impl Default for VoxelTerrains {
    fn default() -> Self {
        let mut terrains = Self {
            kinds: BTreeMap::new(),
            always: Vec::new(),
        };
        terrains
            .add("", |_, setup| Ok(setup))
            .add("flat", |_, setup| Ok(setup.with_flat_ground()))
            .add("hills", |world, setup| Ok(setup.with_hills(world.seed)));
        terrains
    }
}

impl VoxelTerrains {
    /// Adds a kind, or replaces it. `build` gets a setup with the world's
    /// blocks and nothing in it. For a [`VoxelWorld`] without a block file
    /// it has only air: `build` then brings the blocks, with a
    /// [`VoxelSetup::new`] of its own.
    pub fn add(
        &mut self,
        name: impl Into<String>,
        build: impl Fn(&VoxelWorld, VoxelSetup) -> Result<VoxelSetup, String> + Send + Sync + 'static,
    ) -> &mut Self {
        self.kinds.insert(name.into(), Arc::new(build));
        self
    }

    /// Changes the setup of every world, whatever its terrain, after what
    /// [`add`](Self::add) got has made it: for a game with
    /// [light rules](VoxelSetup::with_light), a [`VoxelSource`](quasar_voxel::VoxelSource) or a
    /// [mesher](VoxelSetup::with_mesher) of its own. The other parts stay
    /// Quasar's.
    pub fn always(
        &mut self,
        change: impl Fn(&VoxelWorld, VoxelSetup) -> Result<VoxelSetup, String> + Send + Sync + 'static,
    ) -> &mut Self {
        self.always.push(Arc::new(change));
        self
    }

    /// The names, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.kinds.keys().map(String::as_str)
    }
}

/// Block files that were read, so that all grids made of the same blocks
/// share them, and with them their pictures on the GPU (a resource).
#[derive(Resource, Default)]
struct BlockFiles(Mutex<AssetCache<Arc<BlockSet>>>);

impl BlockFiles {
    /// The blocks in a file, and which reading of it they are.
    fn read(&self, files: &AssetFiles, path: &str) -> (Result<Arc<BlockSet>, String>, u64) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = known.get(files, path, |files, path| {
            let text = files.read_text(path).map_err(|e| e.to_string())?;
            BlockSet::from_toml(&text).map(Arc::new)
        });
        (found.content.clone(), found.revision)
    }

    /// Which reading of its block file a world would get, if it names one.
    fn revision(&self, files: &AssetFiles, world: &VoxelWorld) -> Option<u64> {
        (!world.blocks.is_empty()).then(|| self.read(files, &world.blocks).1)
    }
}

/// Why a [`VoxelWorld`] does not run as it should: a missing file, a
/// mistake in one. Its entity has this for as long as that is so.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct VoxelProblem(pub String);

/// What was built in a [`VoxelWorld`] when the game was saved. The world starts with it, instead of with the changes
/// it was designed with.
#[cfg_attr(not(feature = "saves"), allow(dead_code))]
#[derive(Component)]
pub(crate) struct RestoredBlocks(pub Vec<VoxelChanges>);

/// Starts a [`whole`](VoxelWorld::whole) one at once with what was saved of
/// it, so that its body never is without its blocks. On a mistake nothing
/// happens to the entity.
#[cfg(feature = "saves")]
pub(crate) fn begin_with(
    world: &mut World,
    entity: Entity,
    saved: &[VoxelChanges],
) -> Result<(), String> {
    let of = world.get::<VoxelWorld>(entity).cloned();
    let of = of.ok_or("it has no VoxelWorld")?;
    let designed = VoxelWorld {
        changes: String::new(),
        ..of.clone()
    };
    let mut voxels = create(world, &designed)?;
    for changes in saved {
        voxels.apply_changes(changes)?;
    }
    // All that is in the save, or was noted before.
    voxels.take_edited();
    voxels.keep_together();
    let files = world.get_resource::<BlockFiles>();
    let blocks = files.zip(world.get_resource::<AssetRoot>());
    let started = Started {
        blocks: blocks.and_then(|(files, root)| files.revision(root, &of)),
        listed: start::listed_in(world).cloned(),
        looked: Instant::now(),
        from: of,
        failed: None,
    };
    let mut entity = world.entity_mut(entity);
    entity.remove::<(RestoredBlocks, VoxelProblem)>();
    entity.insert((started, voxels));
    Ok(())
}

/// Whether no ticks go by: a tool shows the scene, or the game is paused.
fn is_still(clock: Res<Clock>, eye: Option<Res<PreviewEye>>) -> bool {
    eye.is_some() || clock.tick() == 0 || clock.is_frozen()
}

/// Everyone the blocks load around, in one level: their place, where they
/// look and how far they see (0 for as far as the world says).
type Viewers = Vec<(Vec3, Option<Vec3>, u32)>;

type Watchers<'w, 's> = (
    Viewpoint<'w, 's>,
    Query<
        'w,
        's,
        (
            &'static VoxelViewer,
            &'static GlobalTransform,
            &'static InLevel,
        ),
    >,
    Query<'w, 's, (&'static Camera, &'static GlobalTransform, &'static InLevel), With<Elsewhere>>,
    Option<Res<'w, PreviewEye>>,
);

fn watching((view, viewers, others, eye): &Watchers, level: InLevel) -> Viewers {
    let place = |at: &GlobalTransform| Vec3::from(at.0.translation);
    let mut list: Viewers = viewers
        .iter()
        .filter(|(_, _, l)| **l == level)
        .map(|(v, at, _)| (place(at), None, v.distance))
        .collect();
    if let Some(eye) = eye.as_deref().filter(|_| view.level() == level) {
        list.push((Vec3::from_array(eye.position), None, 0));
    }
    if list.is_empty() {
        // Through one of ours we look, and other players through theirs.
        let ours = view.camera_in(level).map(|c| c.place);
        let others = others.iter().filter(|(c, _, l)| c.active && **l == level);
        let ahead = |at: &GlobalTransform| at.0.transform_vector3(Vec3::NEG_Z);
        let all = ours.into_iter().chain(others.map(|(_, at, _)| *at));
        list.extend(all.map(|at| (place(&at), Some(ahead(&at)), 0)));
    }
    list.retain(|v| v.0.is_finite());
    // The same whatever order the entities are stored in.
    list.sort_by(|a, b| {
        let order = a.0.to_array().partial_cmp(&b.0.to_array());
        order.expect("finite").then(a.2.cmp(&b.2))
    });
    list
}

type Found<'a> = (
    Entity,
    &'a VoxelWorld,
    &'a GlobalTransform,
    &'a InLevel,
    Option<&'a mut Voxels>,
    Option<&'a mut Started>,
    Option<&'a VoxelProblem>,
    Option<&'a RestoredBlocks>,
);

/// The blocks of the game's content, for worlds that name no file.
#[derive(quasar_ecs::system::SystemParam)]
struct ListedBlocks<'w> {
    #[cfg(feature = "content")]
    content: Option<Res<'w, crate::content::Content>>,
    #[cfg(not(feature = "content"))]
    _none: std::marker::PhantomData<&'w ()>,
}

impl ListedBlocks<'_> {
    fn get(&self) -> Option<&Arc<BlockSet>> {
        #[cfg(feature = "content")]
        return self.content.as_ref()?.blocks();
        #[cfg(not(feature = "content"))]
        None
    }
}

/// What tells a game in real time from one that is stepped.
type Pace<'w> = (
    Option<Res<'w, TimeSource>>,
    Option<Res<'w, WindowState>>,
    Option<Res<'w, TickDeadline>>,
);

#[allow(clippy::too_many_arguments)]
fn load(
    mut commands: Commands,
    mut worlds: Query<Found>,
    gone: Query<Entity, (With<Started>, Without<VoxelWorld>)>,
    watchers: Watchers,
    root: Res<AssetRoot>,
    terrains: Res<VoxelTerrains>,
    pool: Option<Res<EngineJobs>>,
    loading: Res<VoxelLoading>,
    (time, window, server): Pace,
    listed: ListedBlocks,
    files: Res<BlockFiles>,
) {
    let listed = listed.get();
    for entity in &gone {
        commands
            .entity(entity)
            .remove::<(Voxels, Started, VoxelProblem)>();
    }
    if worlds.is_empty() {
        return;
    }
    let real = matches!(time.as_deref(), Some(TimeSource::Real));
    let wait = match (&watchers.3, *loading) {
        (Some(eye), _) => eye.wait,
        (_, VoxelLoading::Automatic) => !(real && (window.is_some() || server.is_some())),
        (_, loading) => loading == VoxelLoading::Wait,
    };
    let mut seen: BTreeMap<InLevel, Viewers> = BTreeMap::new();
    for (entity, world, at, level, voxels, started, problem, restored) in &mut worlds {
        let viewers = &*seen
            .entry(*level)
            .or_insert_with(|| watching(&watchers, *level));
        let (mut old, mut from) = (None, world.clone());
        // What was saved waits until the mistake is gone.
        if restored.is_some()
            && let Some(started) = &started
            && problem.is_some()
            && !started.is_other(world)
            && started.looked.elapsed() < RETRY
        {
            continue;
        }
        if let Some(mut started) = started.filter(|_| restored.is_none()) {
            let mut fresh = !started.is_other(world);
            if world.blocks.is_empty() {
                fresh &= match (&started.listed, listed) {
                    (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                    (old, new) => old.is_none() == new.is_none(),
                };
            }
            if fresh && !wait && started.looked.elapsed() > RETRY {
                started.looked = Instant::now();
                // It has a mistake in it, or was edited.
                fresh = problem.is_none() && files.revision(&root, world) == started.blocks;
            }
            if fresh {
                if let Some(mut voxels) = voxels {
                    step(&mut voxels, world, at, viewers, wait);
                }
                continue;
            }
            if let Some(voxels) = voxels {
                old = Some((voxels.changes(), started.from.changes == world.changes));
                from = started.from.clone();
            }
        }
        let blocks = files.revision(&root, world);
        let designed = match restored {
            None => world.clone(),
            Some(_) => VoxelWorld {
                changes: String::new(),
                ..world.clone()
            },
        };
        let parts = Parts {
            root: &root.0,
            terrains: &terrains,
            pool: pool.as_deref(),
            listed,
            files: &files,
        };
        let made = start(&designed, &parts, wait);
        let made = made.and_then(|mut new| {
            // What was built stays when the blocks or the ground change.
            if let Some((changes, true)) = old {
                new.apply_changes(&changes)?;
            }
            if let Some(restored) = restored {
                for changes in &restored.0 {
                    if let Err(e) = new.apply_changes(changes) {
                        let e = format!("what was saved: {e}");
                        // A ship with a hole in it is worse than none.
                        if world.whole {
                            return Err(e);
                        }
                        eprintln!("voxel world: {e}");
                    }
                }
                // All that is in the save.
                new.take_edited();
                new.keep_together();
            }
            Ok(new)
        });
        let mut entity = commands.entity(entity);
        // What runs stays until the mistake is gone.
        let (from, failed) = match &made {
            Ok(_) => (world.clone(), None),
            Err(_) => (from, Some(world.clone())),
        };
        entity.insert(Started {
            from,
            failed,
            blocks,
            listed: listed.cloned(),
            looked: Instant::now(),
        });
        match made {
            Ok(mut new) => {
                entity.remove::<RestoredBlocks>();
                step(&mut new, world, at, viewers, wait);
                // Taken away first, so that it counts as `Added`: what a game
                // knows about it is about another world now.
                entity.remove::<(Voxels, VoxelProblem)>().insert(new);
            }
            Err(e) => {
                if problem.is_none_or(|p| p.0 != e) {
                    eprintln!("voxel world: {e}");
                    entity.insert(VoxelProblem(e));
                }
            }
        }
    }
}

/// A new scene is ready when there is ground around the player.
#[cfg(feature = "scenes")]
#[allow(clippy::type_complexity)]
fn hold_scene(
    scenes: Option<ResMut<crate::scenes::Scenes>>,
    worlds: Query<(
        &VoxelWorld,
        &GlobalTransform,
        &InLevel,
        Option<&Voxels>,
        Has<VoxelProblem>,
    )>,
    watchers: Watchers,
) {
    /// This many chunks around.
    const NEAR: u32 = 2;
    let Some(mut scenes) = scenes.filter(|s| s.is_settling()) else {
        return;
    };
    let (mut done, mut of) = (0, 0);
    for (world, at, level, voxels, problem) in &worlds {
        match voxels {
            None if problem => {}
            None => of += 1,
            Some(voxels) => {
                for (eye, _, distance) in watching(&watchers, *level) {
                    let sees = if distance == 0 {
                        world.distance
                    } else {
                        distance
                    };
                    let cell = cell_at(at, eye);
                    let (loaded, all) = voxels.loaded_around(cell, NEAR.min(sees));
                    done += loaded;
                    of += all;
                }
            }
        }
    }
    scenes.wait_for("blocks", done, of);
}

fn step(
    voxels: &mut Voxels,
    world: &VoxelWorld,
    at: &GlobalTransform,
    viewers: &Viewers,
    wait: bool,
) {
    voxels.set_wait(wait);
    if world.whole {
        return;
    }
    let space = CellSpace::of(at);
    let viewers: Vec<Viewer> = viewers
        .iter()
        .map(|(eye, forward, distance)| {
            let distance = if *distance == 0 {
                world.distance
            } else {
                *distance
            };
            // One more than is seen: a chunk is drawn when those next to it
            // are there.
            let radius = distance.clamp(1, 256) as i32 + 1;
            Viewer {
                forward: forward.map(|f| space.inside.transform_vector3(f).normalize_or_zero()),
                ..Viewer::new(space.exact(*eye), radius)
            }
        })
        .collect();
    voxels.set_viewers(&viewers);
    if wait {
        voxels.load_all();
    } else {
        voxels.load();
    }
}

fn mesh(mut worlds: Query<(&mut Voxels, &GlobalTransform, &InLevel)>, watchers: Watchers) {
    if worlds.is_empty() {
        return;
    }
    let (view, wait) = (&watchers.0, watchers.0.waits());
    let eye = view.eye().filter(|e| e.is_finite());
    let eye = eye.unwrap_or_else(|| {
        let all = watching(&watchers, view.level());
        all.first().map_or(Vec3::ZERO, |v| v.0)
    });
    for (mut voxels, at, level) in &mut worlds {
        // Nobody sees the others.
        if *level != view.level() {
            continue;
        }
        let eye = CellSpace::of(at).exact(eye);
        if wait {
            voxels.mesh_all(eye);
        } else {
            voxels.mesh(eye);
        }
    }
}
