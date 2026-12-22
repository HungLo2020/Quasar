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
//! # app.insert_resource(quasar_components::AssetRoot(dir.clone()));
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

mod aboard;
mod grids;

#[cfg(feature = "saves")]
pub(crate) use aboard::cells;
#[cfg(feature = "multiplayer")]
pub(crate) use aboard::distance_to;
#[cfg(any(feature = "saves", feature = "multiplayer"))]
pub(crate) use aboard::grids_in;
pub use aboard::{aboard, carry_to_level};
pub use grids::{VoxelGrids, VoxelHit, VoxelSplit, split_off};
pub use quasar_components::voxel::*;
pub use quasar_voxel_world::live::{
    BlockSet, CellLight, ChunkState, FarGround, MeshFeed, VoxelChanges, VoxelSetup, Voxels,
    VoxelsConfig,
};

use quasar_components::render::{Camera, PreviewEye};
use quasar_components::{
    AssetRoot, ComponentsPlugin, Elsewhere, GlobalTransform, InLevel, Sections, Transform,
    ViewedLevel,
};
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, DMat3, DVec3, IVec3, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{
    App, Clock, EngineJobs, Extract, Plugin, TickDeadline, TickEnd, TimeSource, WindowState,
};
use quasar_voxel::{ChannelId, Chunk, ChunkLayout, Cube16, Face, Schema, VoxelSource};
use quasar_voxel_mesh::{Column, ColumnSampler};
use quasar_voxel_world::live::{EDGE, Viewer};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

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
}

impl Plugin for VoxelPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<Sections>() {
            app.add_plugins(ComponentsPlugin::default());
        }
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
            .add("flat", |_, setup| ground(setup, None))
            .add("hills", |world, setup| ground(setup, Some(world.seed)));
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
    /// [light rules](VoxelSetup::with_light), a [`VoxelSource`] or a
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
struct BlockFiles(Mutex<HashMap<PathBuf, (SystemTime, Weak<BlockSet>)>>);

impl BlockFiles {
    fn read(files: Option<&Self>, path: &Path) -> Result<Arc<BlockSet>, String> {
        let time = modified(path);
        let mut known = files.map(|f| f.0.lock().unwrap_or_else(PoisonError::into_inner));
        if let (Some(known), Some(time)) = (&known, time)
            && let Some((of, set)) = known.get(path)
            && *of == time
            && let Some(set) = set.upgrade()
        {
            return Ok(set);
        }
        let text = std::fs::read_to_string(path);
        let text = text.map_err(|e| format!("{}: {e}", path.display()))?;
        let set = Arc::new(BlockSet::from_toml(&text)?);
        if let (Some(known), Some(time)) = (&mut known, time) {
            known.insert(path.to_owned(), (time, Arc::downgrade(&set)));
        }
        Ok(set)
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
    let file = world.get_resource::<AssetRoot>();
    let file = file
        .filter(|_| !of.blocks.is_empty())
        .map(|r| r.0.join(&of.blocks));
    let started = Started {
        blocks: file.as_deref().and_then(modified),
        listed: listed_in(world).cloned(),
        looked: Instant::now(),
        from: of,
    };
    let mut entity = world.entity_mut(entity);
    entity.remove::<(RestoredBlocks, VoxelProblem)>();
    entity.insert((started, voxels));
    Ok(())
}

/// What a [`Voxels`] was started from.
#[derive(Component)]
struct Started {
    from: VoxelWorld,
    /// The block file as it was.
    blocks: Option<SystemTime>,
    /// The blocks of the game's content as they were.
    listed: Option<Arc<BlockSet>>,
    looked: Instant,
}

impl Started {
    /// Whether `now` asks for another world, and not just another look.
    fn is_other(&self, now: &VoxelWorld) -> bool {
        !has_same_blocks(&self.from, now) || self.from.changes != now.changes
    }
}

/// Whether two [`VoxelWorld`]s have the same ground made of the same
/// blocks. What was built in them and how they look may differ.
pub fn has_same_blocks(a: &VoxelWorld, b: &VoxelWorld) -> bool {
    let made_of = |w: &VoxelWorld| {
        let VoxelWorld {
            blocks,
            terrain,
            seed,
            bottom,
            height,
            sky,
            whole,
            ..
        } = w.clone();
        (blocks, terrain, seed, bottom, height, sky, whole)
    };
    made_of(a) == made_of(b)
}

/// Makes the blocks of a [`VoxelWorld`] without an entity for them, for
/// tools: with the terrains and the asset folder that `world` has.
pub fn create(world: &World, of: &VoxelWorld) -> Result<Voxels, String> {
    let (Some(root), Some(terrains)) = (
        world.get_resource::<AssetRoot>(),
        world.get_resource::<VoxelTerrains>(),
    ) else {
        return Err("the game has no VoxelPlugin".into());
    };
    let parts = Parts {
        root: &root.0,
        terrains,
        pool: world.get_resource(),
        listed: listed_in(world),
        files: world.get_resource(),
    };
    start(of, &parts, false)
}

/// Gives an entity with a [`VoxelWorld`] blocks that were made elsewhere
/// (or why there are none), instead of its own. They take part in the next
/// `Extract` as if [`VoxelPlugin`] had started them.
/// [`take_back`] returns them.
pub fn lend(world: &mut World, entity: Entity, voxels: Result<Voxels, String>) {
    let Some(from) = world.get::<VoxelWorld>(entity).cloned() else {
        return;
    };
    let listed = listed_in(world).cloned();
    let mut entity = world.entity_mut(entity);
    entity.insert(Started {
        from,
        blocks: None,
        listed,
        looked: Instant::now(),
    });
    match voxels {
        Ok(voxels) => entity.insert(voxels).remove::<VoxelProblem>(),
        Err(e) => entity.insert(VoxelProblem(e)).remove::<Voxels>(),
    };
}

/// Takes the blocks that [`lend`] gave away.
pub fn take_back(world: &mut World, entity: Entity) -> Option<Voxels> {
    let mut entity = world.get_entity_mut(entity).ok()?;
    entity.remove::<Started>();
    entity.take::<Voxels>()
}

/// What a tool wants to know about one cell of a block world, as JSON. As
/// the remote query `voxel.inspect` (feature `voxel-tools`) it works in any
/// running game.
///
/// `args` has a `cell`, or a ray from `origin` along `direction` for the
/// block it hits; and the `node` of the world when there are several.
#[cfg(feature = "voxel-tools")]
pub fn inspect(world: &mut World, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let node = args.get("node").and_then(serde_json::Value::as_str);
    let mut found = world.query::<(
        Entity,
        &Voxels,
        &GlobalTransform,
        Option<&quasar_scene::ecs::SceneId>,
    )>();
    let mut worlds = found
        .iter(world)
        .filter(|(.., id)| node.is_none_or(|n| id.is_some_and(|i| i.0 == n)));
    let (_, voxels, at, _) = worlds
        .next()
        .ok_or("there is no such block world running")?;
    if worlds.next().is_some() {
        return Err("there are several block worlds: name the 'node' of one".into());
    }
    inspect_in(voxels, &at.0, args)
}

/// [`inspect`] for one block world that is at `at`.
#[cfg(feature = "voxel-tools")]
pub fn inspect_in(
    voxels: &Voxels,
    at: &Affine3A,
    args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let cell = match args.get("cell") {
        Some(cell) => {
            let cell = serde_json::from_value::<[i32; 3]>(cell.clone());
            IVec3::from(cell.map_err(|_| "'cell' must be [x, y, z] integers")?)
        }
        None => {
            let mut ray = [Vec3::ZERO; 2];
            for (value, key) in ray.iter_mut().zip(["origin", "direction"]) {
                let numbers = args.get(key).cloned().unwrap_or_default();
                let numbers = serde_json::from_value::<[f32; 3]>(numbers)
                    .ok()
                    .ok_or("give a 'cell', or 'origin' and 'direction' [x, y, z]")?;
                *value = numbers.into();
            }
            let space = CellSpace::of(&GlobalTransform(*at));
            match space.raycast(voxels, ray[0], ray[1], 4096.0, |_| true) {
                Some(hit) => hit.voxel,
                None => return Ok(serde_json::Value::Null),
            }
        }
    };
    let chunk = cell.div_euclid(IVec3::splat(EDGE));
    let light = voxels.light(cell);
    let def = voxels.blocks().catalog.get(voxels.block(cell));
    let anchor =
        voxels
            .blocks()
            .catalog
            .anchor_of(voxels.volume(), voxels.channels().blocks(), cell);
    let stats = voxels.stats();
    let data = voxels.volume().chunk(chunk);
    Ok(json!({
        "cell": cell.to_array(),
        "block": voxels.name(cell),
        "turn": voxels.orientation(cell).0,
        "anchor": anchor.map(|a| a.to_array()),
        "solid": def.is_some_and(|d| d.collision),
        "light": {"block": light.block, "color": light.color, "sky": light.sky},
        "chunk": {
            "at": chunk.to_array(),
            "state": match voxels.chunk_state(chunk) {
                ChunkState::NotLoaded => "not loaded",
                ChunkState::Loading => "loading",
                ChunkState::Loaded => "loaded",
            },
            "edited": data.is_some_and(Chunk::is_edited),
        },
        "world": {"columns": stats.columns, "chunks": stats.chunks, "waiting": stats.pending_meshes},
    }))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// What worlds are started with.
struct Parts<'a> {
    root: &'a Path,
    terrains: &'a VoxelTerrains,
    pool: Option<&'a EngineJobs>,
    listed: Option<&'a Arc<BlockSet>>,
    files: Option<&'a BlockFiles>,
}

/// Starts a world.
fn start(world: &VoxelWorld, parts: &Parts, wait: bool) -> Result<Voxels, String> {
    let Parts {
        root,
        terrains,
        pool,
        listed,
        files,
    } = *parts;
    let read = |file: &str| {
        let path = root.join(file);
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let of = |file: &str, e: String| format!("{file}: {e}");
    let blocks = match (world.blocks.is_empty(), listed) {
        (true, Some(listed)) => listed.clone(),
        (true, None) => Arc::new(BlockSet::new()),
        _ => {
            let blocks = BlockFiles::read(files, &root.join(&world.blocks));
            blocks.map_err(|e| of(&world.blocks, e))?
        }
    };
    let build = terrains.kinds.get(&world.terrain).ok_or_else(|| {
        let known: Vec<_> = terrains.names().filter(|n| !n.is_empty()).collect();
        format!(
            "there is no terrain called \"{}\"; there is {}",
            world.terrain,
            known.join(", ")
        )
    })?;
    let mut setup = build(world, VoxelSetup::new(blocks))?;
    for change in &terrains.always {
        setup = change(world, setup)?;
    }
    if setup.blocks.is_empty() {
        return Err("the voxel world has no block file, or no blocks in it".into());
    }
    if setup.pool.is_none() {
        setup.pool = pool.map(|p| p.0.clone());
    }
    let mut voxels = Voxels::new(
        setup,
        VoxelsConfig {
            bottom: world.bottom,
            // No more than can be loaded on any machine.
            height: world.height.clamp(1, 4096),
            sky: world.sky,
            whole: world.whole,
            wait,
            ..VoxelsConfig::default()
        },
    );
    if !world.changes.is_empty() {
        let text = match read(&world.changes) {
            Ok(text) => text,
            // Nothing was built yet.
            Err(_) if !root.join(&world.changes).exists() => return Ok(voxels),
            Err(e) => return Err(e),
        };
        VoxelChanges::from_json(&text)
            .and_then(|changes| voxels.apply_changes(&changes))
            .map_err(|e| of(&world.changes, e))?;
        // It stays as it was made.
        voxels.keep_together();
    }
    Ok(voxels)
}

/// Whether no ticks go by: a tool shows the scene, or the game is paused.
fn is_still(clock: Res<Clock>, eye: Option<Res<PreviewEye>>) -> bool {
    eye.is_some() || clock.tick() == 0 || clock.is_frozen()
}

/// Everyone the blocks load around, in one level: their place, where they
/// look and how far they see (0 for as far as the world says).
type Viewers = Vec<(Vec3, Option<Vec3>, u32)>;

type Watchers<'w, 's> = (
    Option<Res<'w, PreviewEye>>,
    Query<
        'w,
        's,
        (
            &'static VoxelViewer,
            &'static GlobalTransform,
            &'static InLevel,
        ),
    >,
    Query<
        'w,
        's,
        (
            &'static Camera,
            &'static GlobalTransform,
            &'static InLevel,
            Has<Elsewhere>,
        ),
    >,
    Option<Res<'w, ViewedLevel>>,
);

fn watching((eye, viewers, cameras, viewed): &Watchers, level: InLevel) -> Viewers {
    let place = |at: &GlobalTransform| Vec3::from(at.0.translation);
    let mut list: Viewers = viewers
        .iter()
        .filter(|(_, _, l)| **l == level)
        .map(|(v, at, _)| (place(at), None, v.distance))
        .collect();
    let viewed = viewed.as_deref().map_or(InLevel::MAIN, ViewedLevel::level);
    if let Some(eye) = eye.as_deref().filter(|_| viewed == level) {
        list.push((Vec3::from_array(eye.position), None, 0));
    }
    if list.is_empty() {
        let active = cameras
            .iter()
            .filter(|(c, _, l, _)| c.active && **l == level);
        // Through one of them we look, and through the rest other players.
        let (others, ours): (Vec<_>, Vec<_>) = active.partition(|(.., elsewhere)| *elsewhere);
        let first = ours.into_iter().min_by_key(|(c, ..)| c.order);
        let ahead = |at: &GlobalTransform| at.0.transform_vector3(Vec3::NEG_Z);
        let all = first.into_iter().chain(others);
        list.extend(all.map(|(_, at, ..)| (place(at), Some(ahead(at)), 0)));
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

#[cfg_attr(not(feature = "content"), expect(unused_variables))]
fn listed_in(world: &World) -> Option<&Arc<BlockSet>> {
    #[cfg(feature = "content")]
    return world.get_resource::<crate::content::Content>()?.blocks();
    #[cfg(not(feature = "content"))]
    None
}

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
    let wait = match (&watchers.0, *loading) {
        (Some(eye), _) => eye.wait,
        (_, VoxelLoading::Automatic) => !(real && (window.is_some() || server.is_some())),
        (_, loading) => loading == VoxelLoading::Wait,
    };
    let mut seen: BTreeMap<InLevel, Viewers> = BTreeMap::new();
    for (entity, world, at, level, voxels, started, problem, restored) in &mut worlds {
        let viewers = &*seen
            .entry(*level)
            .or_insert_with(|| watching(&watchers, *level));
        let file = (!world.blocks.is_empty()).then(|| root.0.join(&world.blocks));
        let modified = || file.as_deref().and_then(modified);
        let mut old = None;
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
                fresh = voxels.is_some() && modified() == started.blocks;
            }
            if fresh {
                if let Some(mut voxels) = voxels {
                    step(&mut voxels, world, at, viewers, wait);
                }
                continue;
            }
            old = voxels.map(|v| (v.changes(), started.from.changes == world.changes));
        }
        let blocks = modified();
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
            files: Some(&files),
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
        entity.insert(Started {
            from: world.clone(),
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

/// From the world to a voxel world's cells. All zeros for one that is
/// squashed flat.
fn inverse(at: &GlobalTransform) -> Affine3A {
    let inverse = at.0.inverse();
    if inverse.is_finite() {
        inverse
    } else {
        Affine3A::ZERO
    }
}

fn mesh(mut worlds: Query<(&mut Voxels, &GlobalTransform, &InLevel)>, watchers: Watchers) {
    if worlds.is_empty() {
        return;
    }
    let preview = watchers.0.as_deref();
    let viewed = watchers.3.as_deref().copied().unwrap_or_default();
    let eye = match preview {
        Some(eye) => Vec3::from_array(eye.position),
        None => {
            let all = watching(&watchers, viewed.level());
            all.first().map_or(Vec3::ZERO, |v| v.0)
        }
    };
    for (mut voxels, at, level) in &mut worlds {
        // Nobody sees the others.
        if !viewed.shows(Some(level)) {
            continue;
        }
        let eye = CellSpace::of(at).exact(eye);
        if preview.is_some_and(|p| p.wait) {
            voxels.mesh_all(eye);
        } else {
            voxels.mesh(eye);
        }
    }
}

/// The ground of the terrains `flat` and `hills`: the first block of the
/// file on top, the second below it.
struct Ground {
    block: ChannelId<u16>,
    top: u16,
    below: u16,
    /// The tiles on top of the first block and at its sides.
    tiles: [u32; 2],
    /// `None` is flat.
    seed: Option<u64>,
}

fn ground(setup: VoxelSetup, seed: Option<u64>) -> Result<VoxelSetup, String> {
    let blocks = setup.blocks.len() as u16;
    let top = 1.min(blocks - 1);
    let tiles = setup.blocks.catalog.get(top).map(|b| b.materials);
    let tiles = tiles.unwrap_or_default();
    let source = Arc::new(Ground {
        block: setup.channels.block,
        top,
        below: 2.min(blocks - 1),
        tiles: [Face::PosY, Face::PosX].map(|f| tiles[f as usize]),
        seed,
    });
    Ok(VoxelSetup {
        source: Some(source.clone()),
        far: Some(FarGround::Heights(source)),
        ..setup
    })
}

impl ColumnSampler for Ground {
    fn sample(&self, x: i32, z: i32, step: i32) -> Column {
        Column {
            height: self.height(x + step / 2, z + step / 2) - 1,
            top: self.tiles[0],
            side: self.tiles[1],
        }
    }
}

/// How thick the layer of the first block is.
const TOPSOIL: i32 = 3;

impl Ground {
    /// The first cell above the ground.
    fn height(&self, x: i32, z: i32) -> i32 {
        let Some(seed) = self.seed else { return 0 };
        let mut height = 0.0;
        for (i, (size, rise)) in [(128, 26.0), (48, 10.0), (14, 2.5)].into_iter().enumerate() {
            let corner = |x: i32, z: i32| {
                let mut h = seed ^ (i as u64) << 60;
                for v in [x, z] {
                    h = (h ^ v as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                    h ^= h >> 29;
                }
                (h >> 40) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
            };
            let (cx, cz) = (x.div_euclid(size), z.div_euclid(size));
            let smooth = |v: i32| {
                let t = (v.rem_euclid(size) as f32 + 0.5) / size as f32;
                t * t * (3.0 - 2.0 * t)
            };
            let (tx, tz) = (smooth(x), smooth(z));
            let near = corner(cx, cz) * (1.0 - tx) + corner(cx + 1, cz) * tx;
            let far = corner(cx, cz + 1) * (1.0 - tx) + corner(cx + 1, cz + 1) * tx;
            height += (near * (1.0 - tz) + far * tz) * rise;
        }
        height.round() as i32
    }
}

impl VoxelSource<Cube16> for Ground {
    fn generate(&self, schema: &Schema, at: IVec3, _: u32, chunk: &mut Chunk<Cube16>) {
        let corner = at * EDGE;
        let heights: Vec<i32> = (0..EDGE * EDGE)
            .map(|i| self.height(corner.x + i % EDGE, corner.z + i / EDGE) - corner.y)
            .collect();
        if heights.iter().all(|h| *h <= 0) {
            return;
        }
        if heights.iter().all(|h| *h - TOPSOIL >= EDGE) {
            chunk.fill(self.block, self.below);
            return;
        }
        let cells: Vec<u16> = (0..Cube16::VOLUME)
            .map(|i| {
                let cell = Cube16::local(i).as_ivec3();
                match heights[(cell.x + cell.z * EDGE) as usize] - cell.y {
                    ..=0 => quasar_voxel::AIR,
                    1..=TOPSOIL => self.top,
                    _ => self.below,
                }
            })
            .collect();
        chunk.write_all(schema, self.block, &cells);
    }
}

/// The cell of a voxel world that a point in the game's world is in.
pub fn cell_at(at: &GlobalTransform, point: Vec3) -> IVec3 {
    CellSpace::of(at).cell_at(point)
}

/// How a voxel world's cells and the numbers of the game's world belong
/// together. Billions of cells from the first one, 32-bit numbers no longer
/// tell one cell from the next; this counts from a [`base`](Self::base) near
/// the game's own zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellSpace {
    /// The cell that others are counted from: a chunk's corner. It is
    /// (0, 0, 0) unless that is far away.
    pub base: IVec3,
    /// From cells, counted from the base, to the game's world.
    pub place: Affine3A,
    /// From the game's world to cells counted from the base. All zeros for a
    /// world that is squashed flat.
    pub inside: Affine3A,
}

impl CellSpace {
    /// For the voxel world at `at`.
    pub fn of(at: &GlobalTransform) -> Self {
        /// Closer than this, nothing is lost by counting from the first.
        const NEAR: f64 = 4096.0;
        let own = Self {
            base: IVec3::ZERO,
            place: at.0,
            inside: inverse(at),
        };
        let turn = DMat3::from_cols(
            at.0.matrix3.x_axis.as_dvec3(),
            at.0.matrix3.y_axis.as_dvec3(),
            at.0.matrix3.z_axis.as_dvec3(),
        );
        let from = at.translation().as_dvec3();
        let middle = turn.inverse() * -from;
        if !middle.is_finite() || middle.abs().max_element() < NEAR {
            return own;
        }
        let edge = f64::from(EDGE);
        let base = (middle / edge).round() * edge;
        let corner = from + turn * base;
        let place = Affine3A {
            translation: corner.as_vec3a(),
            ..at.0
        };
        Self {
            base: base.as_ivec3(),
            place,
            inside: inverse(&GlobalTransform(place)),
        }
    }

    /// The cell that a point in the game's world is in.
    pub fn cell_at(&self, point: Vec3) -> IVec3 {
        self.base + self.inside.transform_point3(point).floor().as_ivec3()
    }

    /// Where a point in the game's world is among the cells, exactly.
    pub fn exact(&self, point: Vec3) -> DVec3 {
        self.base.as_dvec3() + self.inside.transform_point3(point).as_dvec3()
    }

    /// Where the corner of a cell is in the game's world.
    pub fn corner_of(&self, cell: IVec3) -> Vec3 {
        self.place.transform_point3((cell - self.base).as_vec3())
    }

    /// The first cell along a ray in the game's world whose block `wanted`
    /// says yes to. `reach` and the hit's distance are in cells.
    pub fn raycast(
        &self,
        voxels: &Voxels,
        from: Vec3,
        direction: Vec3,
        reach: f32,
        wanted: impl Fn(u16) -> bool,
    ) -> Option<quasar_voxel::RayHit> {
        let from = self.inside.transform_point3(from);
        let along = self.inside.transform_vector3(direction);
        voxels.raycast_from(self.base, from, along, reach, wanted)
    }
}

/// A [`Transform`] that puts a voxel world's cell (0, 0, 0) at `corner`,
/// with blocks of `size`.
pub fn placed(corner: Vec3, size: f32) -> Transform {
    Transform {
        translation: corner,
        scale: Vec3::splat(size),
        ..Transform::default()
    }
}
