//! Far terrain on a [`VoxelRenderer`]: heightfield tiles beyond the loaded
//! area, chosen by [`quasar_voxel_view::FarSelector`] and meshed by
//! [`quasar_voxel_mesh::HeightfieldMesher`], uploaded on their own grid as
//! LOD geometry (`ChunkKey::level`, placement scale `2^level`).
use crate::{ChunkKey, ChunkPlacement, VoxelRenderer};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::IVec3;
use quasar_voxel::{GridId, GridTransform};
use quasar_voxel_mesh::{ColumnSampler, HeightfieldMesher};
use quasar_voxel_view::{FarConfig, FarSelector, FarTile};
use std::collections::BTreeSet;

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
    /// Most tiles meshed and uploaded per update (nearest first).
    pub budget: usize,
    uploaded: BTreeSet<FarTile>,
}

impl FarTerrain {
    /// Registers `grid` (block-sized cells, identity transform) on the
    /// renderer.
    pub fn new(renderer: &mut VoxelRenderer, grid: GridId, config: FarConfig) -> Self {
        renderer.set_grid(grid, GridTransform::default(), 1.0);
        Self {
            grid,
            selector: FarSelector::new(config),
            mesher: HeightfieldMesher {
                cells: config.tile_cells,
                ..HeightfieldMesher::default()
            },
            budget: 64,
            uploaded: BTreeSet::new(),
        }
    }

    fn key(&self, tile: FarTile) -> ChunkKey {
        ChunkKey {
            grid: self.grid,
            chunk: IVec3::new(tile.x, 0, tile.z),
            level: tile.level,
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
        sampler: &impl ColumnSampler,
    ) -> GraphicsResult<FarStats> {
        let wanted = self.selector.select(camera, loaded);
        let mut stats = FarStats::default();
        let stale: Vec<FarTile> = self.uploaded.difference(&wanted).copied().collect();
        for tile in stale {
            renderer.remove(self.key(tile));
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
            let meshed = self.mesher.mesh(ox as i32, oz as i32, step, sampler);
            if meshed.quads > 0 {
                renderer.upload(
                    gpu,
                    self.key(*tile),
                    ChunkPlacement {
                        origin: meshed.origin,
                        scale: step as f32,
                    },
                    &meshed.mesh,
                )?;
            }
            stats.quads += meshed.quads;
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
            renderer.remove(self.key(tile));
        }
    }
}
