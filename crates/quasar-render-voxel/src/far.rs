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
    ColumnSampler, HeightfieldMesher, LayerSampler, LayeredMesher, LayeredTile,
};
use quasar_voxel_view::{FarChanges, FarConfig, FarSelector, FarTile};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// Counts from one [`FarTerrain::update`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FarStats {
    pub uploaded: usize,
    pub removed: usize,
    /// Tiles selected but not meshed yet (over the budget).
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
    /// Most tiles meshed per update (nearest first).
    pub budget: usize,
    transform: GridTransform,
    /// Tiles with geometry that wait for the others they are shown with.
    meshed: BTreeMap<FarTile, LayeredTile>,
    /// Slice indices uploaded per tile (`chunk.y` of their keys).
    slices: BTreeMap<FarTile, Vec<i32>>,
}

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
            meshed: BTreeMap::new(),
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

    /// Selects tiles for a camera at block `(x, z)` and meshes up to `budget`
    /// new ones, nearest first. A tile stays until all that replace it have
    /// their geometry, so nothing flashes while tiles split and merge.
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
            mesher.mesh(x, z, step, sampler)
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
            mesher.mesh(x, z, step, sampler)
        })
    }

    fn update_with(
        &mut self,
        gpu: &Gpu,
        renderer: &mut VoxelRenderer,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        mesh: impl Fn(i32, i32, i32) -> LayeredTile,
    ) -> GraphicsResult<FarStats> {
        let mut stats = FarStats::default();
        let cells = self.selector.config.tile_cells;
        // The selector asks about every tile it wants and doesn't show.
        let wanted = RefCell::new(BTreeSet::new());
        let ready = |meshed: &BTreeMap<FarTile, LayeredTile>, tile| {
            wanted.borrow_mut().insert(tile);
            meshed.contains_key(&tile)
        };
        let meshed = &self.meshed;
        let first = (self.selector).update_ready(camera, &loaded, |tile| ready(meshed, tile));
        let batch = first.fetch.len().min(self.budget);
        stats.pending = first.fetch.len() - batch;
        self.swap(gpu, renderer, first.changes, &mut stats)?;
        if batch > 0 {
            for &tile in &first.fetch[..batch] {
                let [x, z] = tile.origin(cells);
                let made = mesh(x as i32, z as i32, 1 << tile.level);
                stats.quads += made.quads;
                self.meshed.insert(tile, made);
            }
            let meshed = &self.meshed;
            let second = (self.selector).update_ready(camera, &loaded, |tile| ready(meshed, tile));
            self.swap(gpu, renderer, second.changes, &mut stats)?;
        }
        self.meshed.retain(|tile, _| wanted.borrow().contains(tile));
        stats.tiles = self.tiles().len();
        Ok(stats)
    }

    /// Puts the selector's changes on the renderer. After an error nothing is
    /// left there, and the next update starts over.
    fn swap(
        &mut self,
        gpu: &Gpu,
        renderer: &mut VoxelRenderer,
        changes: FarChanges,
        stats: &mut FarStats,
    ) -> GraphicsResult<()> {
        stats.removed += changes.removed.len();
        stats.uploaded += changes.added.len();
        for tile in changes.removed {
            self.remove_tile(renderer, tile);
        }
        for tile in changes.added {
            let Some(made) = self.meshed.remove(&tile) else {
                continue;
            };
            for slice in made.slices {
                let place = ChunkPlacement {
                    origin: slice.origin,
                    scale: made.step as f32,
                };
                self.slices.entry(tile).or_default().push(slice.index);
                let sent = renderer.upload(gpu, self.key(tile, slice.index), place, &slice.mesh);
                if let Err(e) = sent {
                    self.clear(renderer);
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// Tiles currently on the renderer.
    pub fn tiles(&self) -> &BTreeSet<FarTile> {
        self.selector.shown()
    }

    /// Removes every far tile from the renderer.
    pub fn clear(&mut self, renderer: &mut VoxelRenderer) {
        while let Some((&tile, _)) = self.slices.first_key_value() {
            self.remove_tile(renderer, tile);
        }
        self.meshed.clear();
        self.selector.clear();
    }
}
