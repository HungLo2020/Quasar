use super::light::{FULL, LightTable};
use super::mesh::{MeshFeed, MeshInput, MeshUpdate, VoxelMesher};
use super::versions::Versions;
use super::{BlockMesher, BlockSet, VoxelChanges, VoxelLight};
use crate::grid_light::{GridLight, NearLight};
use crate::light::{LightConfig, LightKind, LightProperties, brick_of};
use crate::sculpt::{Brush, Mode};
use crate::structure::{MAX_FILL, Structure, cells_in};
use quasar_jobs::{JobErrorKind, JobPool, JobPoolConfig};
use quasar_math::{DVec3, IVec3, Vec3};
use quasar_voxel::{
    AIR, BlockChannels, CellHit, Change, ChannelId, Chunk, ChunkLayout, Cube16, Cursor, EditBatch,
    EditOp, EditOptions, EditResult, Face, FxHashMap, FxHasher, GenerationQueue, LightBrick,
    Orientation, PlaceError, PropagationRules, Propagator, QueueDiscipline, RayHit, Schema,
    Snapshot, Storage, StorageKind, TieBreak, Volume, VoxelSource, loose_pieces, traverse,
};
use quasar_voxel_mesh::{ColumnSampler, LayerSampler, MeshBuffers, RemeshQueue, Remeshed};
use quasar_voxel_view::{StreamBudget, StreamPlan, StreamingPlanner, Viewer, chunk_connectivity};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::BuildHasherDefault;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Cells along each side of a chunk.
pub const EDGE: i32 = 16;

/// Most chunks sent off to be meshed at once.
const MESH_BATCH: usize = 96;
/// Most chunks being meshed. Each has a copy of its cells, so more of them
/// than the threads keep up with only take memory.
const MESH_PENDING: usize = 2 * MESH_BATCH;
/// Finished geometry nobody took yet, in chunks, before meshing pauses.
const MESH_BACKLOG: usize = 512;

pub(super) type Key = (i32, i32, i32);
type Column = (i32, i32);
type Columns = HashSet<Column, BuildHasherDefault<FxHasher>>;

fn key(c: IVec3) -> Key {
    (c.x, c.y, c.z)
}

/// The size of a world and how it loads.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelsConfig {
    /// The lowest cells. Rounded down to a whole chunk.
    pub bottom: i32,
    /// Cells from bottom to top. Rounded up to whole chunks.
    pub height: u32,
    /// Whether light comes from the sky.
    pub sky: bool,
    /// All of it is always there, whoever looks, and it may reach any
    /// height: a ship, a vehicle, a piece that broke off. `bottom`, `height`
    /// and what is about loading mean nothing then, and neither does a
    /// terrain source.
    pub whole: bool,
    /// The game itself puts in what is loaded and takes it out again:
    /// [`Voxels::insert_column`] and [`Voxels::remove_column`]. Viewers load
    /// nothing, there is no terrain source, and what is not loaded can't be
    /// changed. Means nothing for a `whole` grid.
    pub by_hand: bool,
    /// The game works out the light itself, if it wants any, and writes it
    /// to the light [channels](VoxelChannels): in the chunks it puts in,
    /// with [`Voxels::edit`] or [`Voxels::write_light`].
    pub own_light: bool,
    /// Columns of chunks to start loading in one step.
    pub loads_per_step: usize,
    /// Time one step may spend on lighting columns that finished loading
    /// (at least one always gets through).
    pub load_budget: Duration,
    /// Finish in each step what it starts, however long that takes, so that
    /// every run is the same: tests, recordings, tools.
    pub wait: bool,
    /// Threads for terrain and geometry; 0 picks by the machine.
    pub workers: usize,
}

impl Default for VoxelsConfig {
    fn default() -> Self {
        Self {
            bottom: 0,
            height: 128,
            sky: true,
            whole: false,
            by_hand: false,
            own_light: false,
            loads_per_step: 4,
            load_budget: Duration::from_millis(3),
            wait: false,
            workers: 0,
        }
    }
}

/// Where a world keeps what is in its cells. The names are those of the
/// [`Schema`] channels.
#[derive(Clone, Debug)]
pub struct VoxelChannels {
    /// `block`: the block's number in the [`BlockSet`].
    pub block: ChannelId<u16>,
    /// `orientation`: how it is turned.
    pub orientation: ChannelId<u8>,
    /// `part`: which cell of a block larger than one cell.
    pub part: ChannelId<u32>,
    /// `block_light`, or `red_light`, `green_light` and `blue_light` with
    /// [colored light](BlockSet::has_colored_light).
    pub block_light: Vec<ChannelId<u8>>,
    /// `sky_light`.
    pub sky_light: ChannelId<u8>,
}

impl VoxelChannels {
    /// The channels a [`BlockCatalog`](quasar_voxel::BlockCatalog) uses.
    pub fn blocks(&self) -> BlockChannels {
        BlockChannels {
            block: self.block,
            orientation: self.orientation,
            part: self.part,
        }
    }
}

/// What a world is made of, before it starts: its blocks and the parts that
/// do its work.
pub struct VoxelSetup {
    pub blocks: Arc<BlockSet>,
    /// What each cell holds. Add channels for more, such as a fluid level.
    pub schema: Schema,
    pub channels: VoxelChannels,
    /// Fills in chunks as they load.
    pub source: Option<Arc<dyn VoxelSource<Cube16>>>,
    pub light: Arc<dyn VoxelLight>,
    pub mesher: Arc<dyn VoxelMesher>,
    /// What the ground looks like beyond what is loaded.
    pub far: Option<FarGround>,
    /// Threads to share with others.
    pub pool: Option<Arc<JobPool>>,
}

/// The ground as seen from far away, where no blocks are loaded. It gives
/// tiles for the faces, as [`BlockDef::materials`](quasar_voxel::BlockDef)
/// does.
#[derive(Clone)]
pub enum FarGround {
    /// The height of each column.
    Heights(Arc<dyn ColumnSampler + Send + Sync>),
    /// Several layers in a column, for overhangs and floating islands.
    Layers(Arc<dyn LayerSampler + Send + Sync>),
}

impl FarGround {
    /// Whether both are the same one.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Heights(a), Self::Heights(b)) => Arc::ptr_eq(a, b),
            (Self::Layers(a), Self::Layers(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl VoxelSetup {
    /// An empty world of `blocks` with the usual light and geometry.
    pub fn new(blocks: impl Into<Arc<BlockSet>>) -> Self {
        let blocks = blocks.into();
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, AIR);
        let orientation = schema.channel("orientation", StorageKind::Paletted, 0u8);
        let part = schema.channel("part", StorageKind::Sparse, 0u32);
        let lights: &[&str] = if blocks.has_colored_light() {
            &["red_light", "green_light", "blue_light"]
        } else {
            &["block_light"]
        };
        let mut light = |name: &str| schema.derived_channel(name, StorageKind::Nibble, 0u8);
        let block_light = lights.iter().map(|l| light(l)).collect();
        let sky_light = light("sky_light");
        Self {
            light: blocks.clone(),
            blocks,
            channels: VoxelChannels {
                block,
                orientation,
                part,
                block_light,
                sky_light,
            },
            schema,
            source: None,
            mesher: Arc::new(BlockMesher),
            far: None,
            pool: None,
        }
    }

    pub fn with_source(mut self, source: impl VoxelSource<Cube16> + 'static) -> Self {
        self.source = Some(Arc::new(source));
        self
    }

    pub fn with_light(mut self, light: impl VoxelLight + 'static) -> Self {
        self.light = Arc::new(light);
        self
    }

    pub fn with_far(mut self, far: FarGround) -> Self {
        self.far = Some(far);
        self
    }

    pub fn with_mesher(mut self, mesher: impl VoxelMesher + 'static) -> Self {
        self.mesher = Arc::new(mesher);
        self
    }
}

/// Counts for tools and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoxelStats {
    /// Loaded columns of chunks.
    pub columns: usize,
    pub chunks: usize,
    /// Chunks with geometry, and quads in them.
    pub meshed: usize,
    pub quads: usize,
    pub pending_meshes: usize,
    /// Meshes made since the start.
    pub meshes_built: u64,
    /// Cells whose light changed since the start.
    pub light_changes: u64,
}

/// Time the calling thread spent on each kind of work since the start, in
/// milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoxelTimings {
    pub generate_ms: f64,
    pub light_ms: f64,
    pub mesh_prepare_ms: f64,
    pub mesh_wait_ms: f64,
    pub unload_ms: f64,
}

/// The light in a cell, 0 to 15.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellLight {
    /// From blocks: the brightest color.
    pub block: u8,
    /// Red, green and blue; all the same in a world with white light.
    pub color: [u8; 3],
    pub sky: u8,
}

/// How far along a chunk is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkState {
    /// Nobody is near, or it is outside the world.
    NotLoaded,
    /// Its terrain is being made.
    Loading,
    /// It has blocks and light.
    Loaded,
}

struct Light {
    channel: ChannelId<u8>,
    rules: LightTable,
    sky: bool,
}

struct Loading {
    column: Column,
    /// Chunks asked for (kept ones from an earlier visit are not).
    needed: usize,
    chunks: Vec<(IVec3, Chunk<Cube16>)>,
}

/// A block world, or a grid of blocks that moves: see [the module](super).
///
/// Call [`set_viewers`](Self::set_viewers) and [`load`](Self::load) in each
/// tick, and [`mesh`](Self::mesh) in each frame if anyone draws it.
#[derive(quasar_ecs::prelude::Component)]
pub struct Voxels {
    volume: Volume<Cube16>,
    channels: VoxelChannels,
    blocks: Arc<BlockSet>,
    config: VoxelsConfig,
    /// The world's chunk layers.
    layers: Range<i32>,
    far: Option<FarGround>,
    mesher: Arc<dyn VoxelMesher>,
    mesher_channels: Vec<ChannelId<u8>>,
    /// The kinds of light, that from the sky first.
    lights: Vec<Light>,
    propagator: Propagator,
    viewers: Vec<Viewer>,
    planner: StreamingPlanner,
    /// The viewers' cells when there was nothing left to load.
    settled: Option<Vec<(IVec3, i32)>>,
    columns: Columns,
    /// Taken out by hand, but their light is still in a column next to them.
    left: Columns,
    /// In the order asked for.
    loading: Vec<Loading>,
    /// What the blocks of a [whole](VoxelsConfig::whole) grid do to sky
    /// light, for a [`GridLight`].
    whole_sky: Option<LightTable>,
    /// Light that readers have apart from the geometry.
    apart: BTreeMap<Key, Arc<LightBrick>>,
    /// That of a world, for ships in these boxes of chunks, and whether it
    /// is all there.
    near: NearLight,
    near_boxes: Vec<(IVec3, IVec3)>,
    near_done: bool,
    generation: GenerationQueue<Cube16>,
    pool: Arc<JobPool>,
    /// Whether anyone reads `feed`.
    drawn: bool,
    dirty: BTreeSet<Key>,
    remesh: RemeshQueue<Key, MeshBuffers>,
    revision: u64,
    /// Quads of each chunk with geometry.
    meshed: BTreeMap<Key, usize>,
    feed: MeshFeed,
    scratch: Vec<u32>,
    built: u64,
    light_changes: u64,
    timings: VoxelTimings,
    versions: Versions,
    /// What [`record`](Self::record) saw change.
    record: Option<Vec<Change>>,
    /// Chunks changed since [`take_edited`](Self::take_edited).
    edited: BTreeSet<Key>,
    /// The parts it was made with, for the pieces that break off.
    parts: Parts,
    /// In a [whole](VoxelsConfig::whole) grid, where blocks were taken out or
    /// changed since [`split`](Self::split).
    cut: Vec<IVec3>,
}

#[derive(Clone)]
struct Parts {
    light: Arc<dyn VoxelLight>,
    schema: Schema,
}

/// How high and low a whole grid may reach, in chunks.
const WHOLE: Range<i32> = -(1 << 24)..1 << 24;

/// Whether any cell may hold a block `wanted` says yes to.
fn may_hold(blocks: &Storage<u16>, wanted: impl Fn(u16) -> bool) -> bool {
    if let Some(block) = blocks.uniform() {
        return wanted(block);
    }
    match blocks {
        Storage::Paletted(p) if !p.is_direct() => p.palette().iter().any(|b| wanted(*b)),
        _ => true,
    }
}

/// The cells of a box, layer by layer.
fn box_cells(min: IVec3, max: IVec3) -> impl Iterator<Item = IVec3> {
    (min.y..=max.y).flat_map(move |y| {
        (min.z..=max.z).flat_map(move |z| (min.x..=max.x).map(move |x| IVec3::new(x, y, z)))
    })
}

impl Voxels {
    pub fn new(setup: VoxelSetup, config: VoxelsConfig) -> Self {
        let lowest = config.bottom.div_euclid(EDGE);
        let top = config.bottom.saturating_add_unsigned(config.height.max(1));
        let highest = (top - 1).div_euclid(EDGE) + 1;
        let layers = if config.whole { WHOLE } else { lowest..highest };
        let cells = (layers.start * EDGE, layers.end * EDGE);
        let channels = setup.channels;
        let table = |kind| {
            LightTable::new(
                &*setup.light,
                setup.blocks.len(),
                kind,
                channels.block,
                cells,
            )
        };
        let pool = setup.pool.unwrap_or_else(|| {
            let config = match config.workers {
                0 => JobPoolConfig::default(),
                n => JobPoolConfig::new(n, 4096),
            };
            Arc::new(JobPool::new(config).expect("threads"))
        });
        let mut lights = Vec::new();
        let whole_sky = (config.sky && config.whole).then(|| table(LightKind::Sky));
        // There is no top that light could come in at.
        if config.sky && !config.whole {
            lights.push(Light {
                channel: channels.sky_light,
                rules: table(LightKind::Sky),
                sky: true,
            });
        }
        for (i, channel) in channels.block_light.iter().enumerate() {
            lights.push(Light {
                channel: *channel,
                rules: table(LightKind::Block(i)),
                sky: false,
            });
        }
        let parts = Parts {
            light: setup.light,
            schema: setup.schema.clone(),
        };
        let mut volume = Volume::new(setup.schema);
        volume.set_source(setup.source.filter(|_| !config.whole && !config.by_hand));
        Self {
            volume,
            lights,
            whole_sky,
            apart: BTreeMap::new(),
            near: NearLight::default(),
            near_boxes: Vec::new(),
            near_done: false,
            channels,
            blocks: setup.blocks,
            layers,
            far: setup.far.filter(|_| !config.whole),
            mesher_channels: setup.mesher.extra_channels(),
            mesher: setup.mesher,
            propagator: Propagator::new(QueueDiscipline::BucketFifo),
            viewers: Vec::new(),
            planner: StreamingPlanner::new(StreamBudget {
                max_loads: config.loads_per_step.max(1),
                max_unloads: 32,
            }),
            config,
            settled: None,
            columns: Columns::default(),
            left: Columns::default(),
            loading: Vec::new(),
            generation: GenerationQueue::new(),
            pool,
            drawn: false,
            dirty: BTreeSet::new(),
            remesh: RemeshQueue::new(),
            revision: 0,
            meshed: BTreeMap::new(),
            feed: MeshFeed::default(),
            scratch: Vec::new(),
            built: 0,
            light_changes: 0,
            timings: VoxelTimings::default(),
            versions: Versions::default(),
            record: None,
            edited: BTreeSet::new(),
            parts,
            cut: Vec::new(),
        }
    }

    // ── What is where ──────────────────────────────────────────────────

    pub fn blocks(&self) -> &Arc<BlockSet> {
        &self.blocks
    }

    pub fn channels(&self) -> &VoxelChannels {
        &self.channels
    }

    /// The cells themselves, for what the other methods don't cover.
    pub fn volume(&self) -> &Volume<Cube16> {
        &self.volume
    }

    pub fn config(&self) -> &VoxelsConfig {
        &self.config
    }

    /// Changes [`VoxelsConfig::wait`].
    pub fn set_wait(&mut self, wait: bool) {
        self.config.wait = wait;
    }

    /// The world's lowest cell and the first above its top.
    pub fn height(&self) -> Range<i32> {
        self.layers.start * EDGE..self.layers.end * EDGE
    }

    /// The world's chunk layers, from the lowest up.
    pub fn layers(&self) -> Range<i32> {
        self.layers.clone()
    }

    /// The block at `cell`; air where nothing is loaded.
    pub fn block(&self, cell: IVec3) -> u16 {
        self.volume.get(self.channels.block, cell)
    }

    /// The name of the block at `cell`.
    pub fn name(&self, cell: IVec3) -> &str {
        self.blocks.name(self.block(cell))
    }

    /// How the block at `cell` is turned.
    pub fn orientation(&self, cell: IVec3) -> Orientation {
        Orientation(self.volume.get(self.channels.orientation, cell))
    }

    /// The light in `cell`.
    pub fn light(&self, cell: IVec3) -> CellLight {
        let level = |c: &ChannelId<u8>| self.volume.get(*c, cell);
        let color = match &self.channels.block_light[..] {
            [r, g, b] => [level(r), level(g), level(b)],
            [white, ..] => [level(white); 3],
            [] => [0; 3],
        };
        CellLight {
            block: color.into_iter().max().unwrap_or(0),
            color,
            sky: level(&self.channels.sky_light),
        }
    }

    /// Whether all of it is always there: see [`VoxelsConfig::whole`].
    pub fn is_whole(&self) -> bool {
        self.config.whole
    }

    /// The first and last cell of the box of chunks that have blocks. `None`
    /// for one without any. It takes a look at every chunk.
    pub fn bounds(&self) -> Option<(IVec3, IVec3)> {
        let filled = |c: &IVec3| {
            let chunk = self.volume.chunk(*c);
            chunk.is_some_and(|c| {
                let blocks = c.storage(self.channels.block);
                let some = |i| blocks.get(i) != AIR;
                match blocks.uniform() {
                    Some(block) => block != AIR,
                    None => (0..Cube16::VOLUME).any(some),
                }
            })
        };
        let coords = self.volume.chunk_coords();
        let each = coords.into_iter().filter(filled).map(|c| (c, c));
        let (lo, hi) = each.reduce(|(lo, hi), (c, _)| (lo.min(c), hi.max(c)))?;
        Some((lo * EDGE, hi * EDGE + (EDGE - 1)))
    }

    /// Whether the column of chunks `(x, z)` is loaded.
    pub fn has_column(&self, x: i32, z: i32) -> bool {
        self.config.whole || self.columns.contains(&(x, z))
    }

    /// The loaded columns of chunks, in order. A [whole](VoxelsConfig::whole)
    /// grid has none.
    pub fn columns(&self) -> Vec<(i32, i32)> {
        let mut columns: Vec<_> = self.columns.iter().copied().collect();
        columns.sort_unstable();
        columns
    }

    /// Whether `cell` is loaded, or above or below the world.
    pub fn is_loaded(&self, cell: IVec3) -> bool {
        !self.height().contains(&cell.y)
            || self.has_column(cell.x.div_euclid(EDGE), cell.z.div_euclid(EDGE))
    }

    /// Whether there may be blocks in a column of chunks that are not known
    /// yet, because its terrain is not loaded. A world without a terrain
    /// source knows everything there is, unless it is loaded
    /// [by hand](VoxelsConfig::by_hand).
    pub fn is_missing(&self, x: i32, z: i32) -> bool {
        (self.volume.source().is_some() || self.config.by_hand) && !self.has_column(x, z)
    }

    /// A number that grows when blocks change, load or unload. See
    /// [`changed_since`](Self::changed_since).
    pub fn version(&self) -> u64 {
        self.versions.now()
    }

    /// The chunks whose blocks changed, loaded or unloaded after the world
    /// had this [`version`](Self::version), for anything that keeps
    /// something made from them (a map, paths). Changed light does not
    /// count. `None` if that is too long ago to tell: then look at all.
    pub fn changed_since(&self, version: u64) -> Option<impl Iterator<Item = IVec3> + '_> {
        self.versions.since(version)
    }

    /// How far along `chunk` is.
    pub fn chunk_state(&self, chunk: IVec3) -> ChunkState {
        let column = (chunk.x, chunk.z);
        if !self.layers.contains(&chunk.y) {
            ChunkState::NotLoaded
        } else if self.has_column(chunk.x, chunk.z) {
            ChunkState::Loaded
        } else if self.loading.iter().any(|l| l.column == column) {
            ChunkState::Loading
        } else {
            ChunkState::NotLoaded
        }
    }

    /// How many of the columns of chunks around `cell`, up to `radius`
    /// chunks away, are loaded, and how many there are: for a loading
    /// screen.
    pub fn loaded_around(&self, cell: IVec3, radius: u32) -> (u32, u32) {
        let at = cell.div_euclid(IVec3::splat(EDGE));
        let r = radius.min(256) as i32;
        let columns =
            (at.x - r..=at.x + r).flat_map(|x| (at.z - r..=at.z + r).map(move |z| (x, z)));
        let loaded = columns.filter(|c| self.has_column(c.0, c.1)).count();
        (loaded as u32, ((2 * r + 1) * (2 * r + 1)) as u32)
    }

    /// The boxes things bump into in `cell`, from 0 to 1 within the cell. A
    /// block that is [solid higher than its cell](quasar_voxel::BlockDef::with_solid_boxes)
    /// reaches up to 2.
    pub fn solid_boxes(&self, cell: IVec3) -> impl Iterator<Item = [Vec3; 2]> + '_ {
        let def = self.blocks.catalog.get(self.block(cell));
        let def = def.filter(|def| def.collision);
        let turn = match def {
            Some(def) if !def.is_solid_cube() => self.orientation(cell),
            _ => Orientation::IDENTITY,
        };
        def.into_iter().flat_map(move |def| def.solid_boxes(turn))
    }

    /// Whether a box in the world touches something solid. What is not
    /// loaded counts as solid, so nothing falls out of the world.
    pub fn is_blocked(&self, min: Vec3, max: Vec3) -> bool {
        let (lo, hi) = (min.floor().as_ivec3(), max.floor().as_ivec3());
        // One lower as well: a fence reaches up into the cell above.
        for y in lo.y - 1..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let cell = IVec3::new(x, y, z);
                    let at = cell.as_vec3();
                    let touches =
                        |[a, b]: [Vec3; 2]| (at + a).cmplt(max).all() && (at + b).cmpgt(min).all();
                    let hit = match self.is_loaded(cell) {
                        true => self.solid_boxes(cell).any(touches),
                        false => touches([Vec3::ZERO, Vec3::ONE]),
                    };
                    if hit {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The first cell along a ray whose block `wanted` says yes to.
    pub fn raycast(
        &self,
        from: Vec3,
        direction: Vec3,
        reach: f32,
        wanted: impl Fn(u16) -> bool,
    ) -> Option<RayHit> {
        let block = self.channels.block;
        let order = TieBreak::default();
        self.volume
            .raycast(block, from, direction, reach, order, |_, b| {
                b != AIR && wanted(b)
            })
    }

    /// Like [`raycast`](Self::raycast), with `from` counted from the cell
    /// `base`: for places so far from the first cell that 32-bit numbers are
    /// too coarse there. The point of the hit is counted from there too.
    pub fn raycast_from(
        &self,
        base: IVec3,
        from: Vec3,
        direction: Vec3,
        reach: f32,
        wanted: impl Fn(u16) -> bool,
    ) -> Option<RayHit> {
        if base == IVec3::ZERO {
            return self.raycast(from, direction, reach, wanted);
        }
        let order = TieBreak::default();
        let hit = traverse(from, direction, reach, order, |visit| {
            let block = self.block(base + visit.voxel);
            if block == AIR || !wanted(block) {
                return CellHit::Miss;
            }
            CellHit::Hit {
                t: visit.t_enter,
                face: visit.entry_face,
            }
        })?;
        Some(RayHit {
            voxel: base + hit.voxel,
            ..hit
        })
    }

    pub fn stats(&self) -> VoxelStats {
        VoxelStats {
            columns: self.columns.len(),
            chunks: self.volume.chunk_count(),
            meshed: self.meshed.len(),
            quads: self.meshed.values().sum(),
            pending_meshes: self.remesh.pending(),
            meshes_built: self.built,
            light_changes: self.light_changes,
        }
    }

    pub fn timings(&self) -> VoxelTimings {
        self.timings
    }

    // ── Changing blocks ────────────────────────────────────────────────

    /// The number of the block called `name`.
    fn number(&self, name: &str) -> Result<u16, String> {
        let known = self.blocks.find(name);
        known.ok_or_else(|| format!("there is no block called \"{name}\""))
    }

    /// Replaces what is in `cell`, all of it if it is part of a larger
    /// block. `"air"` clears it. Returns whether anything changed.
    pub fn set(&mut self, cell: IVec3, name: &str) -> Result<bool, String> {
        Ok(self.replace(cell, self.number(name)?)?.1)
    }

    /// [`set`](Self::set) with the block's number. Returns the number of the
    /// block that was there, or `None` in a chunk that is not loaded in a
    /// world loaded [by hand](VoxelsConfig::by_hand): nothing happens there.
    pub fn set_block(&mut self, cell: IVec3, block: u16) -> Result<Option<u16>, String> {
        let old = self.replace(cell, block)?.0;
        let known = !self.config.by_hand || self.config.whole || self.is_loaded(cell);
        Ok(known.then_some(old))
    }

    /// What was in a cell, and whether it is another block now.
    fn replace(&mut self, cell: IVec3, block: u16) -> Result<(u16, bool), String> {
        if usize::from(block) >= self.blocks.len() {
            return Err(format!("there is no block number {block}"));
        }
        self.load_box(cell, cell);
        if !self.height().contains(&cell.y) {
            return Err(format!("{cell} is outside the world"));
        }
        self.load_block(cell);
        let channels = self.channels.blocks();
        let old = self.block(cell);
        if old == block
            && self.volume.get(channels.orientation, cell) == 0
            && self.volume.get(channels.part, cell) == 0
        {
            return Ok((old, false));
        }
        let mut batch = EditBatch::new();
        self.clear_into(&mut batch, cell);
        if block != AIR {
            batch.set(self.channels.block, cell, block);
        }
        Ok((old, self.edit(&batch).changed > 0))
    }

    fn clear_into(&self, batch: &mut EditBatch, cell: IVec3) {
        let channels = self.channels.blocks();
        let known = self
            .blocks
            .catalog
            .remove(batch, &self.volume, channels, cell);
        if known.is_none() {
            batch.set(channels.orientation, cell, 0);
            batch.set(channels.part, cell, 0);
        }
    }

    /// Puts a block into empty cells, turned by `orientation`.
    pub fn place(
        &mut self,
        cell: IVec3,
        block: u16,
        orientation: Orientation,
    ) -> Result<(), PlaceError> {
        let channels = self.channels.blocks();
        let blocks = self.blocks.clone();
        let catalog = &blocks.catalog;
        if orientation.is_valid() {
            for cell in catalog.footprint(block, orientation, cell) {
                self.load_box(cell, cell);
            }
        }
        let cells = catalog.check_place(&self.volume, channels, block, orientation, cell)?;
        let height = self.height();
        let is_out =
            |c: &IVec3| !height.contains(&c.y) || self.config.by_hand && !self.is_loaded(*c);
        if let Some(out) = cells.into_iter().find(is_out) {
            return Err(PlaceError::Occupied(out));
        }
        let mut batch = EditBatch::new();
        catalog.place(&mut batch, &self.volume, channels, block, orientation, cell)?;
        self.edit(&batch);
        Ok(())
    }

    /// Takes out the whole block at `cell` and returns its number.
    pub fn remove(&mut self, cell: IVec3) -> Option<u16> {
        self.load_block(cell);
        let channels = self.channels.blocks();
        let mut batch = EditBatch::new();
        let catalog = &self.blocks.catalog;
        let anchor = catalog.remove(&mut batch, &self.volume, channels, cell)?;
        let block = self.block(anchor);
        self.edit(&batch);
        Some(block)
    }

    /// Fills the box from `a` to `b`, both included, with one block.
    /// Returns how many cells changed.
    pub fn fill(&mut self, a: IVec3, b: IVec3, name: &str) -> Result<usize, String> {
        let block = self.number(name)?;
        let (min, max) = (a.min(b), a.max(b));
        self.load_box(min, max);
        let mut batch = EditBatch::new();
        self.clear_larger(&mut batch, box_cells(min, max));
        batch.fill(self.channels.block, min, max, block);
        batch.fill(self.channels.orientation, min, max, 0u8);
        batch.fill(self.channels.part, min, max, 0u32);
        let result = self.edit(&batch);
        Ok(self.changed_blocks(&result))
    }

    /// How many cells got another block.
    fn changed_blocks(&self, result: &EditResult) -> usize {
        let block = self.channels.block.index();
        let of_block = result
            .changes
            .iter()
            .filter(|c| usize::from(c.channel) == block);
        if !self.has_larger() {
            return of_block.count();
        }
        // Part of a larger block goes first and is then replaced.
        let mut cells: Vec<Key> = of_block.map(|c| key(c.voxel)).collect();
        cells.sort_unstable();
        cells.dedup();
        cells.len()
    }

    /// Whether any block takes up more than one cell.
    fn has_larger(&self) -> bool {
        let defs = self.blocks.catalog.defs();
        defs.iter().any(|d| d.footprint.len() > 1)
    }

    /// Makes the terrain at a cell known, with the anchor of a larger block
    /// that reaches into it from another chunk.
    fn load_block(&mut self, cell: IVec3) {
        self.load_box(cell, cell);
        let channels = self.channels.blocks();
        let anchor = self.blocks.catalog.anchor_of(&self.volume, channels, cell);
        if let Some(anchor) = anchor {
            self.load_box(anchor, anchor);
        }
    }

    /// Puts a structure into the world with its origin at `origin`, over
    /// what is there. Returns how many cells it has.
    pub fn stamp(&mut self, structure: &Structure, origin: IVec3) -> Result<usize, String> {
        let mut blocks = Vec::with_capacity(structure.len());
        let mut cells = Vec::with_capacity(structure.len());
        for (cell, name) in structure.cells() {
            let block = self
                .number(name)
                .map_err(|e| format!("structure \"{}\": {e}", structure.name))?;
            let (at, turn) = (origin + IVec3::from(cell), structure.orientation(cell));
            cells.extend(self.blocks.catalog.footprint(block, turn, at));
            blocks.push((at, block, turn));
        }
        if let Some((min, max)) = structure.bounds() {
            self.load_box(origin + IVec3::from(min), origin + IVec3::from(max));
        }
        let mut batch = EditBatch::new();
        self.clear_larger(&mut batch, cells);
        let channels = self.channels.blocks();
        for (at, block, turn) in blocks {
            self.blocks
                .catalog
                .put(&mut batch, channels, block, turn, at);
        }
        self.edit(&batch);
        Ok(structure.len())
    }

    /// The blocks in the box from `a` to `b`, both included, as a structure
    /// with its origin at the lowest corner. See
    /// [`load_box`](Self::load_box) for a box that may not be loaded.
    pub fn copy(&self, name: &str, a: IVec3, b: IVec3) -> Result<Structure, String> {
        let (min, max) = (a.min(b), a.max(b));
        if cells_in(min.to_array(), max.to_array()) > MAX_FILL {
            return Err(format!("{min} to {max} is too large for one structure"));
        }
        let mut structure = Structure::new(name);
        for cell in box_cells(min, max) {
            // A larger block is in it once, at its anchor.
            if self.block(cell) != AIR && self.volume.get(self.channels.part, cell) == 0 {
                let at = (cell - min).to_array();
                structure.set(at, Some(self.name(cell)))?;
                structure.turn(at, self.orientation(cell));
            }
        }
        Ok(structure)
    }

    /// Works on blocks with a brush, once around each of `centers`. `block`
    /// is what it adds or paints with. Returns how many cells changed. The
    /// terrain there is loaded first.
    pub fn sculpt(
        &mut self,
        brush: &Brush,
        centers: &[Vec3],
        block: Option<&str>,
    ) -> Result<usize, String> {
        let block = block.map(|b| self.number(b)).transpose()?;
        if block.is_none() && matches!(brush.mode, Mode::Add | Mode::Paint) {
            return Err("this brush needs a block".into());
        }
        for center in centers {
            let (lo, hi) = brush.reach(*center);
            // Smoothing looks at what is next to them.
            self.load_box(lo - 1, hi + 1);
        }
        let height = self.height();
        let get = |cell| Some(self.block(cell)).filter(|b| *b != AIR);
        let mut cells = crate::sculpt::sculpt(brush, centers, block.filter(|b| *b != AIR), get);
        cells.retain(|c| height.contains(&c.0.y));
        let mut batch = EditBatch::new();
        self.clear_larger(&mut batch, cells.iter().map(|c| c.0));
        for (cell, block) in &cells {
            batch.set(self.channels.block, *cell, block.unwrap_or(AIR));
            batch.set(self.channels.orientation, *cell, 0u8);
            batch.set(self.channels.part, *cell, 0u32);
        }
        let result = self.edit(&batch);
        Ok(self.changed_blocks(&result))
    }

    /// Puts back the terrain in the box from `a` to `b`, both included, as
    /// if nobody had ever built there. A block of more than one cell that
    /// reaches out of the box goes, or comes back, as a whole. Returns how
    /// many cells changed.
    pub fn restore(&mut self, a: IVec3, b: IVec3) -> usize {
        let height = self.height();
        let (mut min, mut max) = (a.min(b), a.max(b));
        min.y = min.y.max(height.start);
        max.y = max.y.min(height.end - 1);
        let mut terrain = Volume::with_schema(self.volume.schema().clone());
        terrain.set_source(self.volume.source().cloned());
        let mut batch = EditBatch::new();
        let mut changed = 0;
        let edge = IVec3::splat(EDGE);
        let larger = self.has_larger();
        // Cells of larger blocks that lie outside the box.
        let mut outside = BTreeSet::new();
        for chunk in box_cells(min.div_euclid(edge), max.div_euclid(edge)) {
            if !self.volume.chunk(chunk).is_some_and(Chunk::is_edited) {
                continue;
            }
            terrain.ensure_chunk(chunk);
            let corner = chunk * EDGE;
            for cell in box_cells(min.max(corner), max.min(corner + EDGE - 1)) {
                changed += usize::from(self.restore_cell(&mut batch, &terrain, cell));
                if larger {
                    outside.extend(self.rest_of(&mut terrain, cell).into_iter().map(key));
                }
            }
        }
        let within = |c: IVec3| c.cmpge(min).all() && c.cmple(max).all();
        let mut done = BTreeSet::new();
        while let Some(at) = outside.pop_first() {
            let cell = IVec3::from(at);
            let chunk = cell.div_euclid(edge);
            if within(cell)
                || !self.volume.chunk(chunk).is_some_and(Chunk::is_edited)
                || !done.insert(at)
            {
                continue;
            }
            terrain.ensure_chunk(chunk);
            changed += usize::from(self.restore_cell(&mut batch, &terrain, cell));
            outside.extend(self.rest_of(&mut terrain, cell).into_iter().map(key));
        }
        self.edit(&batch);
        changed
    }

    /// Adds what makes `cell` as it is in `terrain`. Returns whether it is
    /// different now.
    fn restore_cell(&self, batch: &mut EditBatch, terrain: &Volume<Cube16>, cell: IVec3) -> bool {
        let before = batch.len();
        for (channel, def) in terrain.schema().channels().iter().enumerate() {
            let value = terrain.get_raw(channel, cell);
            if !def.derived && self.volume.get_raw(channel, cell) != value {
                batch.ops.push(EditOp::Set {
                    channel: channel as u16,
                    voxel: cell,
                    value,
                });
            }
        }
        batch.len() > before
    }

    /// The cells of the larger blocks that are in `cell` now and in the
    /// terrain.
    fn rest_of(&self, terrain: &mut Volume<Cube16>, cell: IVec3) -> Vec<IVec3> {
        let channels = self.channels.blocks();
        let catalog = &self.blocks.catalog;
        let is_larger = |v: &Volume<Cube16>| {
            let def = catalog.get(v.get(channels.block, cell));
            def.is_some_and(|d| d.footprint.len() > 1)
        };
        let cells = |v: &Volume<Cube16>, anchor| {
            let turn = Orientation(v.get(channels.orientation, anchor));
            catalog.footprint(v.get(channels.block, anchor), turn, anchor)
        };
        let mut all = Vec::new();
        if is_larger(&self.volume)
            && let Some(anchor) = catalog.anchor_of(&self.volume, channels, cell)
        {
            all.extend(cells(&self.volume, anchor));
        }
        if is_larger(terrain)
            && let Some(anchor) = catalog.anchor_of(terrain, channels, cell)
        {
            terrain.ensure_chunk(anchor.div_euclid(IVec3::splat(EDGE)));
            all.extend(cells(terrain, anchor));
        }
        all
    }

    /// Takes out the blocks of more than one cell that reach into `cells`,
    /// so that no half of one stays behind.
    fn clear_larger(&mut self, batch: &mut EditBatch, cells: impl IntoIterator<Item = IVec3>) {
        if !self.has_larger() {
            return;
        }
        let blocks = self.blocks.clone();
        let catalog = &blocks.catalog;
        let channels = self.channels.blocks();
        let larger = |cell: &IVec3| {
            let def = catalog.get(self.volume.get(channels.block, *cell));
            def.is_some_and(|d| d.footprint.len() > 1)
        };
        let mut anchors: Vec<_> = cells
            .into_iter()
            .filter(larger)
            .filter_map(|c| catalog.anchor_of(&self.volume, channels, c))
            .map(key)
            .collect();
        anchors.sort_unstable();
        anchors.dedup();
        for anchor in anchors {
            // It may be in a chunk that isn't loaded.
            self.load_box(anchor.into(), anchor.into());
            catalog.remove(batch, &self.volume, channels, anchor.into());
        }
    }

    /// Does something to the world and returns how to undo it: what
    /// [`apply_changes`](Self::apply_changes) takes to put everything `work`
    /// changed back.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"stone\"\ncolor = \"#888888\"").unwrap();
    /// # let mut voxels = Voxels::new(VoxelSetup::new(blocks), VoxelsConfig::default());
    /// let (filled, undo) = voxels.record(|v| v.fill(IVec3::ZERO, IVec3::ONE, "stone"));
    /// assert_eq!(filled, Ok(8));
    /// voxels.apply_changes(&undo).unwrap();
    /// assert_eq!(voxels.name(IVec3::ZERO), "air");
    /// ```
    pub fn record<R>(&mut self, work: impl FnOnce(&mut Self) -> R) -> (R, VoxelChanges) {
        let outer = self.record.replace(Vec::new());
        let result = work(self);
        let seen = self.record.take().unwrap_or_default();
        let undo = self.undo_of(&seen);
        self.record = outer.map(|mut outer| {
            outer.extend(seen);
            outer
        });
        (result, undo)
    }

    /// Makes any change to the world's cells in one go, then updates light
    /// and geometry around it. Cells above or below the world are left out,
    /// and those not loaded in a world loaded [by hand](VoxelsConfig::by_hand).
    pub fn edit(&mut self, batch: &EditBatch) -> EditResult {
        let batch = self.within(batch);
        let by_hand = self.config.by_hand && !self.config.whole;
        let brushes_out = !by_hand && self.load_brushes(&batch);
        let options = EditOptions {
            loaded_only: by_hand || brushes_out,
            ..EditOptions::default()
        };
        let result = self.volume.apply(&batch, options);
        // Light that a game writes is no change to the blocks.
        let schema = self.volume.schema().clone();
        let lasts = |c: &&Change| !schema.channels()[usize::from(c.channel)].derived;
        if let Some(record) = &mut self.record {
            record.extend(result.changes.iter().filter(lasts));
        }
        let block = self.channels.block.index();
        let mut cells: Vec<IVec3> = result
            .changes
            .iter()
            .filter(|c| usize::from(c.channel) == block)
            .map(|c| c.voxel)
            // Light elsewhere is worked out when it loads.
            .filter(|c| self.has_column(c.x.div_euclid(EDGE), c.z.div_euclid(EDGE)))
            .collect();
        cells.dedup();
        if self.config.whole {
            // What is put somewhere loosens nothing.
            let taken = |c: &&Change| usize::from(c.channel) == block && c.old != u32::from(AIR);
            let taken = result.changes.iter().filter(taken);
            self.cut.extend(taken.map(|c| c.voxel));
            if !self.config.own_light && self.lights.iter().any(|l| l.rules.has_emission()) {
                self.surround(&cells);
            }
        }
        let mut changed: Vec<Key> = result
            .changes
            .iter()
            .filter(lasts)
            .map(|c| key(c.voxel.div_euclid(IVec3::splat(EDGE))))
            .collect();
        changed.sort_unstable();
        changed.dedup();
        for chunk in changed {
            self.versions.note(chunk, self.volume.chunk_count());
            self.edited.insert(chunk);
        }
        let started = Instant::now();
        let mut dirty = result.dirty.clone();
        let lights = &self.lights[..if self.config.own_light {
            0
        } else {
            self.lights.len()
        }];
        for light in lights {
            let stats =
                self.propagator
                    .update(&mut self.volume, light.channel, &cells, &light.rules);
            self.light_changes += stats.changed as u64;
            dirty.extend(stats.dirty);
        }
        self.timings.light_ms += ms(started);
        for chunk in dirty {
            self.touch(key(chunk));
        }
        result
    }

    /// Makes the chunks around those of `cells`, so that light gets out of
    /// them and back onto the faces at their edges.
    fn surround(&mut self, cells: &[IVec3]) {
        let mut chunks: Vec<IVec3> = Vec::new();
        for cell in cells {
            let chunk = cell.div_euclid(IVec3::splat(EDGE));
            if chunks.last() != Some(&chunk) {
                chunks.push(chunk);
            }
        }
        chunks.sort_unstable_by_key(|c| key(*c));
        chunks.dedup();
        for chunk in chunks {
            for near in box_cells(chunk - 1, chunk + 1) {
                self.volume.ensure_chunk(near);
            }
        }
    }

    /// In a [whole](VoxelsConfig::whole) grid, takes out what no longer
    /// holds on to the rest since the last call, and returns each piece as a
    /// grid of its own, the largest first. The largest part stays here. Cells
    /// keep their coordinates: a piece placed like this grid is where it was.
    ///
    /// Two blocks hold on to each other where both have a
    /// [mount](quasar_voxel::BlockDef::mounts) on the face between them.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"steel\"\ncolor = \"#888888\"").unwrap();
    /// let whole = VoxelsConfig { whole: true, ..VoxelsConfig::default() };
    /// let mut ship = Voxels::new(VoxelSetup::new(blocks), whole);
    /// ship.fill(IVec3::ZERO, IVec3::new(9, 0, 0), "steel").unwrap();
    /// ship.set(IVec3::new(3, 0, 0), "air").unwrap();
    /// let pieces = ship.split();
    /// assert_eq!(pieces.len(), 1);
    /// assert_eq!(pieces[0].name(IVec3::new(2, 0, 0)), "steel");
    /// assert_eq!(ship.name(IVec3::new(2, 0, 0)), "air");
    /// ```
    pub fn split(&mut self) -> Vec<Voxels> {
        let cut = std::mem::take(&mut self.cut);
        if cut.is_empty() {
            return Vec::new();
        }
        let channels = self.channels.blocks();
        let mut cursor = Cursor::default();
        let solid = |v: &Volume<Cube16>, at| v.get_with(&mut cursor, channels.block, at) != AIR;
        let catalog = &self.blocks.catalog;
        let holds = |v: &Volume<Cube16>, at, face| catalog.connected(v, channels, at, face);
        let pieces = loose_pieces(&self.volume, &cut, solid, holds);
        let pieces = pieces.iter().map(|cells| self.split_off(cells)).collect();
        // Each piece holds together, and so does what stays.
        self.cut.clear();
        pieces
    }

    /// Whether blocks were taken out that [`split`](Self::split) did not look
    /// at yet.
    pub fn is_cut(&self) -> bool {
        !self.cut.is_empty()
    }

    /// Forgets what was taken out so far, so that [`split`](Self::split)
    /// leaves what is loose now where it is.
    pub fn keep_together(&mut self) {
        self.cut.clear();
    }

    /// Moves cells, with all they hold, into a [whole](VoxelsConfig::whole)
    /// grid of their own. They keep their coordinates. What holds on to the
    /// rest only through them comes off with the next
    /// [`split`](Self::split).
    pub fn split_off(&mut self, cells: &[IVec3]) -> Voxels {
        let setup = VoxelSetup {
            blocks: self.blocks.clone(),
            schema: self.parts.schema.clone(),
            channels: self.channels.clone(),
            source: None,
            light: self.parts.light.clone(),
            mesher: self.mesher.clone(),
            far: None,
            pool: Some(self.pool.clone()),
        };
        let config = VoxelsConfig {
            whole: true,
            ..self.config.clone()
        };
        let mut piece = Voxels::new(setup, config);
        let schema = self.volume.schema().clone();
        let (mut out, mut put) = (EditBatch::new(), EditBatch::new());
        for (channel, def) in schema.channels().iter().enumerate() {
            // Light is worked out on both sides.
            if def.derived && !self.config.own_light {
                continue;
            }
            let empty = self.volume.default_raw(channel);
            let set = |batch: &mut EditBatch, voxel, value| {
                let channel = channel as u16;
                batch.ops.push(EditOp::Set {
                    channel,
                    voxel,
                    value,
                });
            };
            for cell in cells {
                let value = self.volume.get_raw(channel, *cell);
                if value != empty {
                    set(&mut put, *cell, value);
                    set(&mut out, *cell, empty);
                }
            }
        }
        self.edit(&out);
        piece.edit(&put);
        piece
    }

    /// The chunks that were edited since this was last called, for a save
    /// that only writes what is new.
    pub fn take_edited(&mut self) -> Vec<IVec3> {
        let edited = std::mem::take(&mut self.edited);
        edited.into_iter().map(IVec3::from).collect()
    }

    /// The cells an edit may change.
    fn reach_of(op: &EditOp) -> (IVec3, IVec3) {
        match op {
            EditOp::Set { voxel, .. } => (*voxel, *voxel),
            EditOp::Fill { min, max, .. } => (*min, *max),
            EditOp::Brush(brush) => brush.shape.bounds(2.0),
        }
    }

    /// Whether a brush reaches above or below the world. Then all that
    /// `batch` changes inside the world is loaded, so that the edit can
    /// leave out what isn't.
    fn load_brushes(&mut self, batch: &EditBatch) -> bool {
        let height = self.height();
        let is_out = |op: &EditOp| {
            let (min, max) = Self::reach_of(op);
            matches!(op, EditOp::Brush(_)) && !(height.contains(&min.y) && height.contains(&max.y))
        };
        if !batch.ops.iter().any(is_out) {
            return false;
        }
        for op in &batch.ops {
            let (min, max) = Self::reach_of(op);
            self.load_box(min, max);
        }
        true
    }

    /// `batch` without the cells and boxes above or below the world.
    fn within<'a>(&self, batch: &'a EditBatch) -> std::borrow::Cow<'a, EditBatch> {
        let height = self.height();
        let fits = |op: &EditOp| match op {
            EditOp::Set { voxel, .. } => height.contains(&voxel.y),
            EditOp::Fill { min, max, .. } => height.contains(&min.y) && height.contains(&max.y),
            EditOp::Brush(_) => true,
        };
        if batch.ops.iter().all(fits) {
            return std::borrow::Cow::Borrowed(batch);
        }
        let mut inside = EditBatch::new();
        for op in &batch.ops {
            let mut op = op.clone();
            if let EditOp::Fill { min, max, .. } = &mut op {
                min.y = min.y.max(height.start);
                max.y = max.y.min(height.end - 1);
                if min.y > max.y {
                    continue;
                }
            }
            if fits(&op) {
                inside.ops.push(op);
            }
        }
        std::borrow::Cow::Owned(inside)
    }

    /// Notes that a chunk has to be meshed again.
    fn touch(&mut self, chunk: Key) {
        if self.drawn {
            self.dirty.insert(chunk);
        }
        self.near.forget(chunk.into());
        self.near_done = false;
    }

    // ── Loading ────────────────────────────────────────────────────────

    /// Who the world has to be loaded around. The nearest chunks, and those
    /// ahead of [`Viewer::forward`], load first. Viewers see the whole
    /// height of the world.
    pub fn set_viewers(&mut self, viewers: &[Viewer]) {
        self.viewers.clear();
        self.viewers.extend(viewers.iter().map(|v| Viewer {
            vertical: Some((0, 0)),
            ..*v
        }));
    }

    pub fn viewers(&self) -> &[Viewer] {
        &self.viewers
    }

    /// One step of loading what the viewers need and unloading what nobody
    /// does. Chunks that were changed stay in memory.
    pub fn load(&mut self) {
        self.load_step(self.config.wait);
    }

    /// Whether everything around the viewers is loaded.
    pub fn is_settled(&self) -> bool {
        if self.config.whole || self.config.by_hand {
            return true;
        }
        self.loading.is_empty() && self.settled.as_ref() == Some(&self.viewer_cells())
    }

    /// The viewers' cells and how far they see.
    fn viewer_cells(&self) -> Vec<(IVec3, i32)> {
        let cell = |v: &Viewer| v.position.floor().as_ivec3().with_y(0);
        self.viewers.iter().map(|v| (cell(v), v.radius)).collect()
    }

    fn plan(&mut self) -> StreamPlan {
        let at = self.viewer_cells();
        if self.settled.as_ref() == Some(&at) {
            return StreamPlan::default();
        }
        let loaded: Vec<IVec3> = self
            .columns
            .iter()
            .chain(self.loading.iter().map(|l| &l.column))
            .map(|&(x, z)| IVec3::new(x, 0, z))
            .collect();
        let plan = self.planner.plan(EDGE as usize, &self.viewers, &loaded);
        self.settled = (plan.load.is_empty() && plan.unload.is_empty()).then_some(at);
        plan
    }

    /// [`load`](Self::load) until everything around the viewers is there,
    /// waiting for it.
    pub fn load_all(&mut self) {
        while !self.is_settled() {
            self.load_step(true);
        }
    }

    /// Makes the terrain in a box known, so that it can be read, wherever
    /// the viewers are. Its light and geometry are left for when a viewer
    /// comes near. See [`forget_strays`](Self::forget_strays).
    pub fn load_box(&mut self, a: IVec3, b: IVec3) {
        if self.config.whole || self.config.by_hand {
            return;
        }
        let chunk = IVec3::splat(EDGE);
        let (min, max) = (a.min(b).div_euclid(chunk), a.max(b).div_euclid(chunk));
        let (low, high) = (self.layers.start, self.layers.end - 1);
        let missing: Vec<IVec3> =
            box_cells(min.with_y(min.y.max(low)), max.with_y(max.y.min(high)))
                .filter(|c| !self.volume.contains(*c))
                .collect();
        match &missing[..] {
            [] => {}
            [one] => {
                self.volume.ensure_chunk(*one);
            }
            _ => {
                self.volume
                    .ensure_chunks_parallel(&self.pool, &missing)
                    .expect("chunk generation");
            }
        }
    }

    /// Lets go of what [`load_box`](Self::load_box) loaded far from all
    /// viewers, except for what was changed.
    pub fn forget_strays(&mut self) {
        if self.config.whole || self.config.by_hand {
            return;
        }
        let mut kept = self.columns.clone();
        kept.extend(self.loading.iter().map(|l| l.column));
        self.volume
            .evict_generated(|chunk| kept.contains(&(chunk.x, chunk.z)));
    }

    fn load_step(&mut self, wait: bool) {
        if self.config.whole || self.config.by_hand {
            return;
        }
        if wait && !self.loading.is_empty() {
            self.finish_columns(true);
        }
        let plan = self.plan();
        self.unload(&plan.unload);
        if wait {
            self.load_now(&plan.load);
        } else {
            self.start_loading(&plan.load);
            self.finish_columns(false);
        }
    }

    fn unload(&mut self, columns: &[IVec3]) {
        if columns.is_empty() {
            return;
        }
        let started = Instant::now();
        for column in columns {
            let at = (column.x, column.z);
            if let Some(i) = self.loading.iter().position(|l| l.column == at) {
                self.loading.remove(i);
                for y in self.layers.clone() {
                    self.generation.cancel(IVec3::new(at.0, y, at.1));
                }
                continue;
            }
            self.drop_column(at);
        }
        let layers = self.layers.clone();
        let chunks = columns
            .iter()
            .flat_map(|c| layers.clone().map(move |y| c.with_y(y)));
        self.volume.evict_generated_at(chunks);
        self.timings.unload_ms += ms(started);
    }

    /// Forgets all that was made for a column, but not its chunks.
    fn drop_column(&mut self, at: Column) {
        self.columns.remove(&at);
        self.near_done = false;
        for y in self.layers.clone() {
            let c = (at.0, y, at.1);
            self.versions.note(c, self.volume.chunk_count());
            self.remesh.forget(c);
            self.dirty.remove(&c);
            self.meshed.remove(&c);
            if self.drawn {
                self.feed.send(c, &MeshUpdate::Remove);
            }
            self.apart.remove(&c);
        }
    }

    /// Puts in a column of chunks that the game has, in a world loaded
    /// [by hand](VoxelsConfig::by_hand), in place of the one that may be
    /// there. Each chunk comes with its layer (its height, in chunks). Layers
    /// that are left out are empty.
    ///
    /// Make chunks with [`Chunk::new`] and the schema of the
    /// [`volume`](Self::volume), on any thread, and write them with
    /// [`Chunk::write_all`]. They count as not edited.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel::Chunk;
    /// # use quasar_voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"stone\"\ncolor = \"#888888\"").unwrap();
    /// let by_hand = VoxelsConfig { by_hand: true, ..VoxelsConfig::default() };
    /// let mut world = Voxels::new(VoxelSetup::new(blocks), by_hand);
    /// let schema = world.volume().schema().clone();
    /// let mut chunk = Chunk::new(&schema);
    /// chunk.write_all(&schema, world.channels().block, &[1; 4096]);
    /// world.insert_column(3, -2, [(0, chunk)]).unwrap();
    /// assert_eq!(world.name(IVec3::new(48, 15, -32)), "stone");
    ///
    /// let chunks = world.remove_column(3, -2);
    /// assert!(!world.has_column(3, -2) && !chunks[0].1.is_edited());
    /// ```
    pub fn insert_column(
        &mut self,
        x: i32,
        z: i32,
        chunks: impl IntoIterator<Item = (i32, Chunk<Cube16>)>,
    ) -> Result<(), String> {
        if self.config.whole || !self.config.by_hand {
            return Err("this world isn't loaded by hand".into());
        }
        let chunks: Vec<_> = chunks.into_iter().collect();
        if let Some((y, _)) = chunks.iter().find(|(y, _)| !self.layers.contains(y)) {
            return Err(format!("layer {y} is above or below the world"));
        }
        self.remove_column(x, z);
        let started = Instant::now();
        for (y, mut chunk) in chunks {
            if !self.config.own_light {
                for light in &self.lights {
                    chunk.fill(light.channel, 0);
                }
            }
            chunk.clear_edited();
            self.volume.insert_chunk(IVec3::new(x, y, z), chunk);
        }
        for y in self.layers.clone() {
            self.volume.ensure_chunk(IVec3::new(x, y, z));
        }
        self.add_column(x, z);
        self.timings.light_ms += ms(started);
        Ok(())
    }

    /// Takes out a column of a world loaded [by hand](VoxelsConfig::by_hand)
    /// and returns its chunks, from the lowest up, each with its layer.
    /// [`Chunk::is_edited`] tells which were changed since they were put in.
    /// Empty if there is no such column.
    pub fn remove_column(&mut self, x: i32, z: i32) -> Vec<(i32, Chunk<Cube16>)> {
        if self.config.whole || !self.config.by_hand || !self.columns.contains(&(x, z)) {
            return Vec::new();
        }
        self.drop_column((x, z));
        if !self.config.own_light {
            // Its light stays next to it, until something else is put there.
            if !self.neighbours(x, z).is_empty() {
                self.left.insert((x, z));
            }
            for face in [Face::NegX, Face::PosX, Face::NegZ, Face::PosZ] {
                let next = (x + face.normal().x, z + face.normal().z);
                if self.left.contains(&next) && self.neighbours(next.0, next.1).is_empty() {
                    self.left.remove(&next);
                }
            }
        }
        let layers = self.layers.clone();
        let chunks = layers.filter_map(|y| {
            self.edited.remove(&(x, y, z));
            Some((y, self.volume.remove_chunk(IVec3::new(x, y, z))?))
        });
        chunks.collect()
    }

    fn load_now(&mut self, columns: &[IVec3]) {
        if columns.is_empty() {
            return;
        }
        let started = Instant::now();
        let layers = self.layers.clone();
        let chunks: Vec<IVec3> = columns
            .iter()
            .flat_map(|c| layers.clone().map(move |y| c.with_y(y)))
            .collect();
        self.volume
            .ensure_chunks_parallel(&self.pool, &chunks)
            .expect("chunk generation");
        self.timings.generate_ms += ms(started);
        let started = Instant::now();
        for column in columns {
            self.add_column(column.x, column.z);
        }
        self.timings.light_ms += ms(started);
    }

    fn start_loading(&mut self, columns: &[IVec3]) {
        let started = Instant::now();
        let queued = self.loading.len() as i32;
        for (n, column) in columns.iter().enumerate() {
            // Whatever a full queue has no room for waits for a later step.
            let jobs = self.pool.metrics();
            if jobs.outstanding > 0 && jobs.outstanding + self.layers.len() > jobs.max_outstanding {
                self.settled = None;
                break;
            }
            let (mut needed, mut made, mut is_full) = (0, Vec::new(), false);
            for y in self.layers.clone() {
                let at = column.with_y(y);
                let priority = -(queued + n as i32);
                let asked = self
                    .generation
                    .request(&self.pool, &self.volume, at, priority);
                match asked {
                    Ok(asked) => needed += usize::from(asked),
                    // The threads may be shared with others who are faster.
                    // With nothing else to wait for, it is made right here.
                    Err(e) if e.kind() == JobErrorKind::QueueFull && self.loading.is_empty() => {
                        made.push((at, self.volume.generate(at, 0)));
                        needed += 1;
                    }
                    Err(e) if e.kind() == JobErrorKind::QueueFull => {
                        is_full = true;
                        break;
                    }
                    Err(e) => panic!("chunk generation: {e}"),
                }
            }
            if is_full {
                for y in self.layers.clone() {
                    self.generation.cancel(column.with_y(y));
                }
                self.settled = None;
                break;
            }
            self.loading.push(Loading {
                column: (column.x, column.z),
                needed,
                chunks: made,
            });
        }
        let done = self.generation.poll();
        self.collect(done);
        self.timings.generate_ms += ms(started);
    }

    fn collect(&mut self, done: Vec<(IVec3, Chunk<Cube16>)>) {
        for (c, chunk) in done {
            if let Some(l) = self.loading.iter_mut().find(|l| l.column == (c.x, c.z)) {
                l.chunks.push((c, chunk));
            }
        }
    }

    /// Adds columns whose terrain is ready in the order they were asked
    /// for: all of them to `wait`, else as many as the budget allows.
    fn finish_columns(&mut self, wait: bool) {
        if wait {
            let started = Instant::now();
            let done = self.generation.wait_all().expect("chunk generation");
            self.collect(done);
            self.timings.generate_ms += ms(started);
        }
        let started = Instant::now();
        let mut any = false;
        while let Some(front) = self.loading.first() {
            let late = !wait && started.elapsed() >= self.config.load_budget;
            if front.chunks.len() < front.needed {
                let (x, z) = front.column;
                let running = |y| self.generation.is_pending(IVec3::new(x, y, z));
                assert!(
                    self.layers.clone().any(running),
                    "the terrain source failed in the column of chunks {x}, {z}"
                );
                break;
            }
            if late && any {
                break;
            }
            any = true;
            let ready = self.loading.remove(0);
            for (c, chunk) in ready.chunks {
                // An edit may have made it in the meantime.
                if !self.volume.contains(c) {
                    self.volume.insert_chunk(c, chunk);
                }
            }
            self.add_column(ready.column.0, ready.column.1);
        }
        self.timings.light_ms += ms(started);
    }

    // ── Light ──────────────────────────────────────────────────────────

    /// Lights a column that just got its blocks, and lets light through
    /// between it and its neighbours.
    fn add_column(&mut self, cx: i32, cz: i32) {
        self.columns.insert((cx, cz));
        self.near_done = false;
        for y in self.layers.clone() {
            self.versions.note((cx, y, cz), self.volume.chunk_count());
        }
        if self.config.own_light {
            return self.touch_around(cx, cz);
        }
        let left = self.left.remove(&(cx, cz));
        let mut kept: Option<Range<i32>> = left.then(|| self.layers.clone());
        for y in self.layers.clone() {
            // Kept from an earlier visit: its light may be out of date.
            if let Some(chunk) = self.volume.chunk_mut(IVec3::new(cx, y, cz))
                && chunk.is_edited()
            {
                for light in &self.lights {
                    chunk.fill(light.channel, 0);
                }
                kept = Some(kept.map_or(y, |k| k.start)..y + 1);
            }
        }
        if let Some(kept) = kept {
            self.relight_around(cx, cz, kept);
        }
        // Its own light first, so that of its neighbours is only spread
        // where it still makes a difference.
        let lights = std::mem::take(&mut self.lights);
        for light in &lights {
            let mut seeds = Vec::new();
            if light.sky {
                self.seed_sky(light, cx, cz, &mut seeds);
            } else if light.rules.has_emission() {
                self.seed_blocks(light, cx, cz, &mut seeds);
            }
            self.spread(light, &seeds);
        }
        for light in &lights {
            if !light.sky && !light.rules.has_emission() {
                continue;
            }
            let mut seeds = Vec::new();
            self.seed_neighbours(light, cx, cz, &mut seeds);
            self.spread(light, &seeds);
        }
        self.lights = lights;
        self.touch_around(cx, cz);
    }

    /// Notes that a column and those next to it have to be meshed again.
    fn touch_around(&mut self, cx: i32, cz: i32) {
        for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
            if self.columns.contains(&(cx + dx, cz + dz)) {
                for y in self.layers.clone() {
                    self.touch((cx + dx, y, cz + dz));
                }
            }
        }
    }

    /// Takes away the light that an edited column, not lit yet, had left in
    /// its neighbours when it was unloaded. It may have changed since.
    fn relight_around(&mut self, cx: i32, cz: i32, chunks: Range<i32>) {
        let height = self.height();
        let heights = (chunks.start - 1) * EDGE..(chunks.end + 1) * EDGE;
        let heights = heights.start.max(height.start)..heights.end.min(height.end);
        let mut cells = Vec::new();
        for face in self.neighbours(cx, cz) {
            for y in heights.clone() {
                cells.extend((0..EDGE).map(|i| border(cx, cz, face, y, i) + face.normal()));
            }
        }
        for light in &self.lights {
            let stats =
                self.propagator
                    .update(&mut self.volume, light.channel, &cells, &light.rules);
            self.light_changes += stats.changed as u64;
            if self.drawn {
                self.dirty.extend(stats.dirty.into_iter().map(key));
            }
        }
    }

    fn spread(&mut self, light: &Light, seeds: &[(IVec3, u8)]) {
        if seeds.is_empty() {
            return;
        }
        let stats = self
            .propagator
            .add(&mut self.volume, light.channel, seeds, &light.rules);
        self.light_changes += stats.changed as u64;
        for chunk in stats.dirty {
            self.touch(key(chunk));
        }
    }

    /// Where sky light enters a new column.
    fn seed_sky(&mut self, light: &Light, cx: i32, cz: i32, seeds: &mut Vec<(IVec3, u8)>) {
        // Chunks of nothing at the top are lit all through: filling them
        // is much faster than spreading light cell by cell.
        let mut open = self.layers.end;
        while open > self.layers.start {
            let Some(chunk) = self.volume.chunk_mut(IVec3::new(cx, open - 1, cz)) else {
                break;
            };
            let block = chunk.storage(self.channels.block).uniform();
            if !block.is_some_and(|b| light.rules.is_clear(b)) {
                break;
            }
            chunk.fill(light.channel, FULL);
            open -= 1;
        }
        let corner = IVec3::new(cx, 0, cz) * EDGE;
        let top = self.layers.end * EDGE;
        let layer = |y| (0..EDGE * EDGE).map(move |i| corner + IVec3::new(i % EDGE, y, i / EDGE));
        let mut cursor = Cursor::default();
        if open == self.layers.end {
            for at in layer(top - 1) {
                let level = light.rules.emission(&self.volume, &mut cursor, at);
                if level > 0 {
                    seeds.push((at, level));
                }
            }
            return;
        }
        let bottom = open * EDGE;
        seeds.extend(layer(bottom).map(|at| (at, FULL)));
        // Sideways, most open sky borders open sky that is lit already.
        let mut cursors = [Cursor::default(), Cursor::default()];
        for face in self.neighbours(cx, cz) {
            for y in bottom..top {
                for i in 0..EDGE {
                    let at = border(cx, cz, face, y, i);
                    let to = (at + face.normal(), face);
                    if light
                        .rules
                        .raises(&self.volume, light.channel, &mut cursors, to, FULL)
                    {
                        seeds.push((at, FULL));
                    }
                }
            }
        }
    }

    /// The blocks of a new column that give off light.
    fn seed_blocks(&self, light: &Light, cx: i32, cz: i32, seeds: &mut Vec<(IVec3, u8)>) {
        let block = self.channels.block;
        for y in self.layers.clone() {
            let c = IVec3::new(cx, y, cz);
            let Some(chunk) = self.volume.chunk(c) else {
                continue;
            };
            let blocks = chunk.storage(block);
            if !may_hold(blocks, |b| light.rules.emission_of(b) > 0) {
                continue;
            }
            for i in 0..Cube16::VOLUME {
                let level = light.rules.emission_of(blocks.get(i));
                if level > 0 {
                    seeds.push((c * EDGE + Cube16::local(i).as_ivec3(), level));
                }
            }
        }
    }

    /// The light in the columns next to a new one that shines into it.
    fn seed_neighbours(&self, light: &Light, cx: i32, cz: i32, seeds: &mut Vec<(IVec3, u8)>) {
        let mut cursors = [Cursor::default(), Cursor::default()];
        for face in self.neighbours(cx, cz) {
            for y in self.height() {
                for i in 0..EDGE {
                    let to = border(cx, cz, face, y, i);
                    let from = to + face.normal();
                    let level = self.volume.get_with(&mut cursors[0], light.channel, from);
                    let to = (to, face.opposite());
                    if level > 1
                        && light
                            .rules
                            .raises(&self.volume, light.channel, &mut cursors, to, level)
                    {
                        seeds.push((from, level));
                    }
                }
            }
        }
    }

    /// The loaded columns next to one, and the face towards each.
    fn neighbours(&self, cx: i32, cz: i32) -> Vec<Face> {
        [Face::NegX, Face::PosX, Face::NegZ, Face::PosZ]
            .into_iter()
            .filter(|face| {
                let n = face.normal();
                self.columns.contains(&(cx + n.x, cz + n.z))
            })
            .collect()
    }

    /// Writes the light of a whole chunk at once, 4096 levels from 0 to 15 in
    /// the order of [`Cube16`], where the game has
    /// [its own](VoxelsConfig::own_light). Returns whether the chunk is
    /// loaded; nothing is written if not.
    pub fn write_light(&mut self, chunk: IVec3, channel: ChannelId<u8>, levels: &[u8]) -> bool {
        let is_light = self.volume.schema().channels()[channel.index()].derived;
        assert!(
            self.config.own_light && is_light,
            "only light of the game's own"
        );
        assert_eq!(levels.len(), Cube16::VOLUME, "a level for each cell");
        let schema = self.volume.schema().clone();
        let Some(written) = self.volume.chunk_mut(chunk) else {
            return false;
        };
        written.write_all(&schema, channel, levels);
        for near in box_cells(chunk - 1, chunk + 1) {
            if self.volume.contains(near) {
                self.touch(key(near));
            }
        }
        true
    }

    // ── Geometry ───────────────────────────────────────────────────────

    /// Where the geometry comes out. Without a reader none is made.
    pub fn feed(&self) -> &MeshFeed {
        &self.feed
    }

    /// What the ground looks like beyond what is loaded, if that is known.
    pub fn far(&self) -> Option<&FarGround> {
        self.far.as_ref()
    }

    /// Whether a column of chunks is drawn: the four next to it have to be
    /// loaded, so that its edges are right.
    pub fn draws_column(&self, x: i32, z: i32) -> bool {
        [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
            .iter()
            .all(|(dx, dz)| self.has_column(x + dx, z + dz))
    }

    /// One step of making geometry for what changed, the nearest to `eye`
    /// first. Finished geometry goes to the [`feed`](Self::feed).
    pub fn mesh(&mut self, eye: impl Into<DVec3>) {
        self.mesh_step(eye.into(), self.config.wait, true);
    }

    /// [`mesh`](Self::mesh) until everything loaded has its geometry,
    /// waiting for it, or until there is so much of it that the readers
    /// have to take some first.
    pub fn mesh_all(&mut self, eye: impl Into<DVec3>) {
        let eye = eye.into();
        while self.mesh_step(eye, true, true) > 0 && self.feed.backlog() < MESH_BACKLOG {}
    }

    /// Returns how many chunks are left.
    fn mesh_step(&mut self, eye: DVec3, wait: bool, limit: bool) -> usize {
        let (drawn, fresh) = self.feed.attend();
        if !drawn {
            if self.drawn {
                self.drawn = false;
                self.dirty.clear();
                self.meshed.clear();
                self.remesh = RemeshQueue::new();
            }
            return 0;
        }
        self.drawn = true;
        if fresh {
            for &(x, z) in &self.columns {
                self.dirty.extend(self.layers.clone().map(|y| (x, y, z)));
            }
            if self.config.whole {
                self.dirty
                    .extend(self.volume.chunk_coords().into_iter().map(key));
            }
            for (chunk, light) in &self.apart {
                self.feed.send_light(*chunk, Some(light.clone()));
            }
        }
        let done = self.remesh.poll();
        self.finish_meshes(done);
        let started = Instant::now();
        // Many chunks wait at the edge for a neighbour: look at each column
        // only once.
        let mut drawable: FxHashMap<Column, bool> = FxHashMap::default();
        let mut ready: Vec<(i64, Key)> = self
            .dirty
            .iter()
            .filter(|c| {
                self.layers.contains(&c.1)
                    && *drawable
                        .entry((c.0, c.2))
                        .or_insert_with(|| self.draws_column(c.0, c.2))
            })
            .map(|&c| {
                let middle = (IVec3::from(c).as_dvec3() + 0.5) * f64::from(EDGE);
                ((middle - eye).length_squared() as i64, c)
            })
            .collect();
        let mut left = ready.len();
        if !limit || self.feed.backlog() < MESH_BACKLOG {
            ready.sort_unstable();
            let room = MESH_PENDING.saturating_sub(self.remesh.pending());
            for (distance, c) in ready.into_iter().take(MESH_BATCH.min(room)) {
                if !self.start_mesh(c, -(distance.min(i64::from(i32::MAX)) as i32)) {
                    break;
                }
                left -= 1;
            }
        }
        self.timings.mesh_prepare_ms += ms(started);
        if wait {
            let started = Instant::now();
            let done = self.remesh.wait_all();
            self.timings.mesh_wait_ms += ms(started);
            self.finish_meshes(done);
        }
        let loading = usize::from(!self.viewers.is_empty() && !self.is_settled());
        self.feed
            .set_pending(left + self.remesh.pending() + loading);
        left
    }

    /// Sends a chunk off to be meshed, unless there is no room for it.
    fn start_mesh(&mut self, c: Key, priority: i32) -> bool {
        let chunk = IVec3::from(c);
        let block = self.channels.block;
        let blocks = self.volume.chunk(chunk).map(|data| data.storage(block));
        if blocks.is_none_or(|b| b.uniform() == Some(AIR)) {
            self.dirty.remove(&c);
            self.remesh.forget(c);
            self.meshed.remove(&c);
            self.show(c, None);
            return true;
        }
        let input = self.mesh_input(chunk);
        let (mesher, blocks) = (self.mesher.clone(), self.blocks.clone());
        self.revision += 1;
        let work = move || {
            let mut out = MeshBuffers::default();
            mesher.mesh(&blocks, &input, &mut out);
            out
        };
        let sent = self
            .remesh
            .request(&self.pool, c, self.revision, priority, work);
        if sent.is_ok() {
            self.dirty.remove(&c);
        }
        sent.is_ok()
    }

    /// A copy of a chunk as its mesher sees it.
    pub fn mesh_input(&self, chunk: IVec3) -> MeshInput {
        let copy = |channel: ChannelId<u8>| {
            let mut out = Snapshot::new();
            self.volume.snapshot(channel, chunk, 1, &mut out);
            out
        };
        let mut blocks = Snapshot::new();
        self.volume
            .snapshot(self.channels.block, chunk, 1, &mut blocks);
        let turned = self.volume.neighbourhood(chunk).into_iter().flatten();
        let turned = turned
            .map(|c| c.storage(self.channels.orientation).uniform())
            .any(|u| u != Some(0));
        MeshInput {
            chunk,
            blocks,
            orientation: turned.then(|| copy(self.channels.orientation)),
            block_light: self.channels.block_light.iter().map(|c| copy(*c)).collect(),
            sky_light: self.config.sky.then(|| {
                let mut sky = copy(self.channels.sky_light);
                if self.config.whole {
                    // As bright as outdoors all around.
                    let (edge, pad) = (sky.edge(), sky.pad());
                    sky.fill_with(edge, pad, chunk, vec![FULL; edge * edge * edge]);
                }
                sky
            }),
            extra: self.mesher_channels.iter().map(|c| copy(*c)).collect(),
        }
    }

    fn finish_meshes(&mut self, done: Vec<Remeshed<Key, MeshBuffers>>) {
        for (c, _, mesh) in done {
            // Trying again would fail the same way: the chunk has no geometry
            // until it changes.
            let mesh = mesh.unwrap_or_else(|e| {
                eprintln!("the geometry of chunk {c:?} could not be made: {e}");
                MeshBuffers::default()
            });
            self.built += 1;
            if mesh.is_empty() {
                self.meshed.remove(&c);
                self.show(c, None);
            } else {
                self.meshed.insert(c, mesh.quad_count());
                self.show(c, Some(Arc::new(mesh)));
            }
        }
    }

    fn show(&mut self, c: Key, mesh: Option<Arc<MeshBuffers>>) {
        let opaque = self.blocks.opaque();
        let connectivity = chunk_connectivity(
            &self.volume,
            self.channels.block,
            IVec3::from(c),
            &|b: u16| opaque.get(usize::from(b)).copied().unwrap_or(false),
            &mut self.scratch,
        );
        let empty = mesh.is_none();
        self.feed.send(c, &MeshUpdate::Show { connectivity, mesh });
        // Without geometry, a renderer forgets the light too.
        if empty && let Some(light) = self.apart.get(&c) {
            self.feed.send_light(c, Some(light.clone()));
        }
    }

    /// Waits until everything around the viewers is loaded and lit, and
    /// meshed if there is a reader: before the first picture, in tests.
    pub fn settle(&mut self) {
        self.settle_with(|_| {});
    }

    /// [`settle`](Self::settle), calling `each` after every round, so that
    /// a reader can take the geometry before there is too much of it.
    pub fn settle_with(&mut self, mut each: impl FnMut(&mut Self)) {
        loop {
            let done = self.settle_step();
            each(self);
            if done {
                break;
            }
        }
    }

    /// One round of [`settle`](Self::settle). Returns whether it was the
    /// last one.
    pub fn settle_step(&mut self) -> bool {
        let eye = self.viewers.first().map_or(DVec3::ZERO, |v| v.position);
        self.load_step(true);
        self.mesh_step(eye, true, false) == 0 && self.is_settled()
    }

    /// The light of every loaded column worked out from nothing, to check
    /// that loading and editing led to the same.
    #[doc(hidden)]
    pub fn reference_light(&self) -> Volume<Cube16> {
        let mut volume = self.volume.clone();
        for c in volume.chunk_coords() {
            if let Some(chunk) = volume.chunk_mut(c) {
                for light in &self.lights {
                    chunk.fill(light.channel, 0);
                }
            }
        }
        let mut propagator = Propagator::new(QueueDiscipline::BucketFifo);
        for light in &self.lights {
            let mut seeds = Vec::new();
            let mut cursor = Cursor::default();
            let mut look = |at| {
                let level = light.rules.emission(&volume, &mut cursor, at);
                if level > 0 {
                    seeds.push((at, level));
                }
            };
            if self.config.whole {
                for chunk in volume.chunk_coords() {
                    box_cells(chunk * EDGE, chunk * EDGE + (EDGE - 1)).for_each(&mut look);
                }
            }
            for (cx, cz) in self.columns() {
                for i in 0..EDGE * EDGE {
                    for y in self.height() {
                        look(IVec3::new(cx * EDGE + i % EDGE, y, cz * EDGE + i / EDGE));
                    }
                }
            }
            propagator.add(&mut volume, light.channel, &seeds, &light.rules);
        }
        volume
    }
}

/// The `i`th cell at height `y` along one side of a column.
fn border(cx: i32, cz: i32, face: Face, y: i32, i: i32) -> IVec3 {
    let corner = IVec3::new(cx * EDGE, y, cz * EDGE);
    corner
        + match face {
            Face::NegX => IVec3::new(0, 0, i),
            Face::PosX => IVec3::new(EDGE - 1, 0, i),
            Face::NegZ => IVec3::new(i, 0, 0),
            _ => IVec3::new(i, 0, EDGE - 1),
        }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}

// ── Light between grids ────────────────────────────────────────────────

impl Voxels {
    /// The levels for a [`GridLight`] of a ship or another
    /// [whole](VoxelsConfig::whole) grid.
    pub fn light_config(&self) -> LightConfig {
        let sky = self.config.sky;
        LightConfig {
            max_level: FULL,
            block_channels: self.channels.block_light.len(),
            sky: LightConfig::default().sky.filter(|_| sky),
            ..LightConfig::default()
        }
    }

    /// Lets `light` look at the blocks: [`GridLight::read`]. `up` is where
    /// the sky is, in the grid's own space.
    pub fn read_light(&self, light: &mut GridLight<Cube16>, up: Vec3) -> bool {
        light.read(&self.volume, self.channels.block, self, up)
    }

    /// Gives the readers of the [`feed`](Self::feed) other light for a chunk
    /// than its geometry has, or that again with `None`.
    pub fn show_light(&mut self, chunk: IVec3, light: Option<LightBrick>) {
        let (chunk, light) = (key(chunk), light.map(Arc::new));
        let had = match &light {
            Some(light) => self.apart.insert(chunk, light.clone()),
            None => self.apart.remove(&chunk),
        };
        if light.is_some() || had.is_some() {
            self.feed.send_light(chunk, light);
        }
    }

    /// Lets all chunks have the light of their geometry again.
    pub fn clear_light(&mut self) {
        for (chunk, _) in std::mem::take(&mut self.apart) {
            self.feed.send_light(chunk, None);
        }
    }

    /// Gives the readers of the [`feed`](Self::feed) the light of the chunks
    /// that ships are near: `boxes` have the first chunk and one past the
    /// last around each. At most `most` chunks are made, the nearest first;
    /// call it every tick. Costs nothing while no ship comes near other
    /// chunks and the light stays as it is.
    pub fn show_near_light(&mut self, boxes: &[(IVec3, IVec3)], most: usize) {
        if !self.drawn || self.near_done && self.near_boxes == boxes {
            return;
        }
        self.near_boxes = boxes.to_vec();
        let mut near = std::mem::take(&mut self.near);
        let (new, gone) = near.update(boxes, most, |c| {
            let here = self.layers.contains(&c.y) && self.has_column(c.x, c.z);
            here.then(|| self.volume.chunk(c).map(|c| c.revision()))?
        });
        self.near = near;
        self.near_done = new.len() < most;
        for chunk in gone {
            self.show_light(chunk, None);
        }
        for chunk in new {
            self.show_light(chunk, self.light_brick(chunk));
        }
        self.set_light_pending(!self.near_done);
    }

    /// Tells the readers of the [`feed`](Self::feed) whether there is more
    /// [light](Self::show_light) to come.
    pub fn set_light_pending(&self, pending: bool) {
        self.feed.set_light_pending(pending);
    }

    /// The light in and around a chunk, for a renderer that lights geometry
    /// without making it again (`VoxelRenderer::set_chunk_light`). `None` if
    /// the chunk isn't loaded.
    pub fn light_brick(&self, chunk: IVec3) -> Option<LightBrick> {
        let stops = |b: u32| self.lights.iter().all(|l| l.rules.dims(b as u16).is_none());
        let sky = self.config.sky.then_some(self.channels.sky_light);
        let lights = (&self.channels.block_light[..], sky);
        brick_of(
            &self.volume,
            self.channels.block,
            lights,
            FULL,
            stops,
            chunk,
        )
    }

    /// Whether anyone reads the [`feed`](Self::feed), as of the last step.
    pub fn is_drawn(&self) -> bool {
        self.drawn
    }

    /// Threads for work that takes longer than a tick.
    pub fn jobs(&self) -> &Arc<JobPool> {
        &self.pool
    }

    /// Those of all kinds of light. The shut sides are the same in each.
    fn light_tables(&self) -> impl Iterator<Item = &LightTable> {
        self.lights.iter().map(|l| &l.rules).chain(&self.whole_sky)
    }

    fn light_table(&self, light: LightKind) -> Option<&LightTable> {
        let sky = light == LightKind::Sky;
        let mut lights = self.lights.iter().filter(|l| l.sky == sky);
        match light {
            LightKind::Sky => lights.next().map(|l| &l.rules).or(self.whole_sky.as_ref()),
            LightKind::Block(channel) => lights.nth(channel).map(|l| &l.rules),
        }
    }
}

/// What the blocks do to light.
impl LightProperties for Voxels {
    fn opacity(&self, block: u32, light: LightKind) -> u8 {
        match self.light_table(light).map(|t| t.dims(block as u16)) {
            None => 0,
            Some(None) => u8::MAX,
            // Every step costs 1 anyway.
            Some(Some(1)) => 0,
            Some(Some(cost)) => cost,
        }
    }
    fn emission(&self, block: u32, channel: usize) -> u8 {
        let table = self.light_table(LightKind::Block(channel));
        table.map_or(0, |t| t.emission_of(block as u16))
    }
    fn blocks_face(&self, block: u32, face: Face) -> bool {
        let mut tables = self.light_tables();
        tables.next().is_some_and(|t| t.is_shut(block as u16, face))
    }
    fn has_face_blocking(&self) -> bool {
        self.light_tables().any(LightTable::has_shut_sides)
    }
}
