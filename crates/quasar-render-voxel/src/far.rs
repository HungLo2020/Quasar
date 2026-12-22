//! Far terrain on a [`VoxelRenderer`]: heightfield tiles beyond the loaded
//! area, chosen by [`quasar_voxel_view::FarSelector`] and meshed by
//! [`quasar_voxel_mesh::HeightfieldMesher`], uploaded on their own grid as
//! LOD geometry (`ChunkKey::level`, placement scale `2^level`).
//! [`FarTerrain::update_layered`] meshes columns with several spans
//! (overhangs, caves, floating islands) with
//! [`quasar_voxel_mesh::LayeredMesher`] instead; each vertical slice of a
//! tile is one chunk key (`chunk.y` = slice index).
//!
//! Tiles are laid out on the grid's local XZ plane with columns rising along
//! local +Y. [`FarTerrain::facing`] turns that grid so columns rise along
//! any face, at any origin: one per face of a cube planet, or terrain on a
//! wall. [`FarTerrain::local_camera`] maps a camera into the tile plane.
use crate::{ChunkKey, ChunkPlacement, VoxelRenderer};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{DQuat, DVec3, IVec3};
use quasar_voxel::{Face, GridId, GridTransform};
use quasar_voxel_mesh::{
    ColumnSampler, HeightfieldMesher, LayerSampler, LayeredMesher, MeshBuffers,
};
use quasar_voxel_view::{FarConfig, FarSelector, FarTile};
use std::collections::{BTreeMap, BTreeSet};

/// Counts from one [`FarTerrain::update`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FarStats {
    pub uploaded: usize,
    pub removed: usize,
    /// Tiles selected but not uploaded yet (over the budget).
    pub pending: usize,
    pub tiles: usize,
    /// Quads meshed this update.
    pub quads: usize,
}

/// Far terrain state for one grid.
pub struct FarTerrain {
    pub grid: GridId,
    pub selector: FarSelector,
    pub mesher: HeightfieldMesher,
    /// Mesher for [`update_layered`](Self::update_layered).
    pub layered: LayeredMesher,
    /// Most tiles meshed and uploaded per update (nearest first).
    pub budget: usize,
    transform: GridTransform,
    uploaded: BTreeSet<FarTile>,
    /// Slice indices uploaded per tile (`chunk.y` of their keys).
    slices: BTreeMap<FarTile, Vec<i32>>,
}

/// One meshed piece of a tile: slice index, block origin, mesh.
type Piece = (i32, IVec3, MeshBuffers);

impl FarTerrain {
    /// Registers `grid` (block-sized cells, identity transform) on the
    /// renderer.
    pub fn new(renderer: &mut VoxelRenderer, grid: GridId, config: FarConfig) -> Self {
        Self::with_transform(renderer, grid, config, GridTransform::default())
    }

    /// Far terrain whose columns rise along `up`, with the tile plane
    /// through `origin` (block coordinates). Samplers and `loaded` see tile
    /// coordinates: `(x, z)` across the plane, heights along `up`.
    pub fn facing(
        renderer: &mut VoxelRenderer,
        grid: GridId,
        config: FarConfig,
        up: Face,
        origin: DVec3,
    ) -> Self {
        let rotation = match up {
            Face::PosY => DQuat::IDENTITY,
            // Turn over about X so the tile plane keeps its x axis.
            Face::NegY => DQuat::from_rotation_x(std::f64::consts::PI),
            _ => DQuat::from_rotation_arc(DVec3::Y, up.normal().as_dvec3()),
        };
        let transform = GridTransform {
            position: origin,
            rotation,
        };
        Self::with_transform(renderer, grid, config, transform)
    }

    fn with_transform(
        renderer: &mut VoxelRenderer,
        grid: GridId,
        config: FarConfig,
        transform: GridTransform,
    ) -> Self {
        renderer.set_grid(grid, transform, 1.0);
        Self {
            transform,
            grid,
            selector: FarSelector::new(config),
            mesher: HeightfieldMesher {
                cells: config.tile_cells,
                ..HeightfieldMesher::default()
            },
            layered: LayeredMesher {
                cells: config.tile_cells,
                ..LayeredMesher::default()
            },
            budget: 64,
            uploaded: BTreeSet::new(),
            slices: BTreeMap::new(),
        }
    }

    /// A camera at `world` (block coordinates) in tile coordinates, for
    /// [`update`](Self::update).
    pub fn local_camera(&self, world: DVec3) -> [f64; 2] {
        let local = self.transform.rotation.inverse() * (world - self.transform.position);
        [local.x, local.z]
    }

    fn key(&self, tile: FarTile, slice: i32) -> ChunkKey {
        ChunkKey {
            grid: self.grid,
            chunk: IVec3::new(tile.x, slice, tile.z),
            level: tile.level,
        }
    }

    fn remove_tile(&mut self, renderer: &mut VoxelRenderer, tile: FarTile) {
        for slice in self.slices.remove(&tile).unwrap_or_default() {
            renderer.remove(self.key(tile, slice));
        }
    }

    /// Selects tiles for a camera at block `(x, z)`, removes tiles no longer
    /// wanted and meshes and uploads up to `budget` new ones, nearest first.
    /// `loaded(cx, cz)` says whether a chunk column draws as real chunks.
    pub fn update(
        &mut self,
        gpu: &Gpu,
        renderer: &mut VoxelRenderer,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        sampler: &(impl ColumnSampler + ?Sized),
    ) -> GraphicsResult<FarStats> {
        let mesher = self.mesher;
        self.update_with(gpu, renderer, camera, loaded, |x, z, step| {
            let meshed = mesher.mesh(x, z, step, sampler);
            let pieces = if meshed.quads > 0 {
                vec![(0, meshed.origin, meshed.mesh)]
            } else {
                Vec::new()
            };
            (pieces, meshed.quads)
        })
    }

    /// Like [`update`](Self::update), with layered columns: several solid
    /// spans per column from `sampler`, meshed by [`Self::layered`].
    pub fn update_layered(
        &mut self,
        gpu: &Gpu,
        renderer: &mut VoxelRenderer,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        sampler: &(impl LayerSampler + ?Sized),
    ) -> GraphicsResult<FarStats> {
        let mesher = self.layered;
        self.update_with(gpu, renderer, camera, loaded, |x, z, step| {
            let meshed = mesher.mesh(x, z, step, sampler);
            let pieces = meshed
                .slices
                .into_iter()
                .map(|s| (s.index, s.origin, s.mesh))
                .collect();
            (pieces, meshed.quads)
        })
    }

    fn update_with(
        &mut self,
        gpu: &Gpu,
        renderer: &mut VoxelRenderer,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        mut mesh: impl FnMut(i32, i32, i32) -> (Vec<Piece>, usize),
    ) -> GraphicsResult<FarStats> {
        let wanted = self.selector.select(camera, loaded);
        let mut stats = FarStats::default();
        let stale: Vec<FarTile> = self.uploaded.difference(&wanted).copied().collect();
        for tile in stale {
            self.remove_tile(renderer, tile);
            self.uploaded.remove(&tile);
            stats.removed += 1;
        }
        let cells = self.selector.config.tile_cells;
        let mut missing: Vec<FarTile> = wanted.difference(&self.uploaded).copied().collect();
        let distance = |t: &FarTile| {
            let [ox, oz] = t.origin(cells);
            let half = t.size(cells) as f64 * 0.5;
            let (dx, dz) = (ox as f64 + half - camera[0], oz as f64 + half - camera[1]);
            dx * dx + dz * dz
        };
        missing.sort_by(|a, b| distance(a).total_cmp(&distance(b)).then(a.cmp(b)));
        for tile in missing.iter().take(self.budget) {
            let [ox, oz] = tile.origin(cells);
            let step = 1i32 << tile.level;
            let (pieces, quads) = mesh(ox as i32, oz as i32, step);
            let mut slices = Vec::with_capacity(pieces.len());
            for (slice, origin, mesh) in pieces {
                renderer.upload(
                    gpu,
                    self.key(*tile, slice),
                    ChunkPlacement {
                        origin,
                        scale: step as f32,
                    },
                    &mesh,
                )?;
                slices.push(slice);
            }
            self.slices.insert(*tile, slices);
            stats.quads += quads;
            self.uploaded.insert(*tile);
            stats.uploaded += 1;
        }
        stats.pending = missing.len().saturating_sub(self.budget);
        stats.tiles = self.uploaded.len();
        Ok(stats)
    }

    /// Tiles currently on the renderer.
    pub fn tiles(&self) -> &BTreeSet<FarTile> {
        &self.uploaded
    }

    /// Removes every far tile from the renderer.
    pub fn clear(&mut self, renderer: &mut VoxelRenderer) {
        for tile in std::mem::take(&mut self.uploaded) {
            self.remove_tile(renderer, tile);
        }
    }
}
