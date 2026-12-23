//! A block world that runs: [`Voxels`], and what is where in it.
mod between;
mod config;
mod edit;
mod load;
mod mesh;
mod tops;
mod world_light;

pub use config::{
    CellLight, ChunkState, FarGround, VoxelChannels, VoxelSetup, VoxelStats, VoxelTimings,
    VoxelsConfig,
};

use super::light::LightTable;
use super::mesh::{MeshFeed, VoxelMesher};
use super::versions::Versions;
use super::{BlockSet, VoxelLight};
use crate::grid_light::NearLight;
use crate::light::LightKind;
use load::Loading;
use quasar_jobs::{JobPool, JobPoolConfig};
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{
    AIR, CellHit, Change, ChannelId, ChunkLayout, Cube16, FxHasher, GenerationQueue, LightBrick,
    Orientation, Propagator, QueueDiscipline, RayHit, Schema, TieBreak, Volume, traverse,
};
use quasar_voxel_mesh::{MeshBuffers, RemeshQueue};
use quasar_voxel_view::{StreamBudget, StreamingPlanner, Viewer};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::BuildHasherDefault;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

/// Cells along each side of a chunk.
pub const EDGE: i32 = 16;

pub(super) type Key = (i32, i32, i32);
type Column = (i32, i32);
type Columns = HashSet<Column, BuildHasherDefault<FxHasher>>;

fn key(c: IVec3) -> Key {
    (c.x, c.y, c.z)
}

struct Light {
    channel: ChannelId<u8>,
    rules: LightTable,
    sky: bool,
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
    ///
    /// [`GridLight`]: crate::grid_light::GridLight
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
    tops: tops::Tops,
}

#[derive(Clone)]
struct Parts {
    light: Arc<dyn VoxelLight>,
    schema: Schema,
}

/// How high and low a whole grid may reach, in chunks.
const WHOLE: Range<i32> = -(1 << 24)..1 << 24;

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
            Arc::new(JobPool::new(config.name("voxels")).expect("threads"))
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
            tops: tops::Tops::default(),
        }
    }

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
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}
