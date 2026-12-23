//! What a world is made with, and what it tells about itself.
use crate::live::mesh::VoxelMesher;
use crate::live::{BlockMesher, BlockSet, VoxelLight};
use quasar_jobs::JobPool;
use quasar_voxel::{AIR, BlockChannels, ChannelId, Cube16, Schema, StorageKind, VoxelSource};
use quasar_voxel_mesh::{ColumnSampler, LayerSampler};
use std::sync::Arc;
use std::time::Duration;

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
    ///
    /// [`Voxels::insert_column`]: super::Voxels::insert_column
    /// [`Voxels::remove_column`]: super::Voxels::remove_column
    pub by_hand: bool,
    /// The game works out the light itself, if it wants any, and writes it
    /// to the light [channels](VoxelChannels): in the chunks it puts in,
    /// with [`Voxels::edit`] or [`Voxels::write_light`].
    ///
    /// [`Voxels::edit`]: super::Voxels::edit
    /// [`Voxels::write_light`]: super::Voxels::write_light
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
