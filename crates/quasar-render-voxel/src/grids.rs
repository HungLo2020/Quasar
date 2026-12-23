//! Placed grids: where they are, how they look and which of their chunks are drawn.
use crate::{ChunkKey, GridLook, VoxelRenderer};
use quasar_math::{DVec3, IVec3, Mat4};
use quasar_voxel::{GridId, GridTransform};

/// Voxels along a region's edge. Geometry is stored in numbers counted from
/// its region's middle, so that `f32` stays exact any distance from a grid's
/// first voxel. A power of two, so that repeating textures go on across the
/// border, and so large that most worlds have one region.
const REGION: i32 = 1 << 14;

/// The region a voxel is in.
pub(crate) fn region_of(voxel: IVec3) -> IVec3 {
    let index = |v: i32| (i64::from(v) + i64::from(REGION / 2)).div_euclid(i64::from(REGION));
    IVec3::from_array(voxel.to_array().map(|v| index(v) as i32))
}

/// The voxel a region's numbers count from.
pub(crate) fn region_base(region: IVec3) -> DVec3 {
    region.as_dvec3() * f64::from(REGION)
}

/// One region of a placed grid.
#[derive(Clone, Copy)]
pub(crate) struct GridSlot {
    pub(crate) grid: GridId,
    pub(crate) region: IVec3,
    pub(crate) transform: GridTransform,
    pub(crate) cell: f64,
    pub(crate) look: Option<GridLook>,
    pub(crate) chunks: u32,
}

impl GridSlot {
    /// From the region's numbers to the world, relative to `camera`.
    pub(crate) fn camera_relative(&self, camera: DVec3) -> Mat4 {
        let GridTransform { position, rotation } = self.transform;
        let base = rotation * (region_base(self.region) * self.cell);
        GridTransform::new(position + base, rotation).camera_relative(self.cell, camera)
    }
}

impl VoxelRenderer {
    /// Places (or moves) a grid. This costs the same however many there are.
    pub fn set_grid(&mut self, grid: GridId, transform: GridTransform, cell_size: f64) {
        if !self.grid_regions.contains_key(&grid) {
            self.add_slot(GridSlot {
                grid,
                region: IVec3::ZERO,
                transform,
                cell: cell_size,
                look: None,
                chunks: 0,
            });
            return;
        }
        self.each_region(grid, |slot| {
            (slot.transform, slot.cell) = (transform, cell_size);
        });
    }

    /// Gives a placed grid its own look, or that of the pass again with
    /// `None`. So grids that look different still share a renderer.
    pub fn set_grid_look(&mut self, grid: GridId, look: Option<GridLook>) {
        self.each_region(grid, |slot| slot.look = look);
    }

    fn each_region(&mut self, grid: GridId, mut change: impl FnMut(&mut GridSlot)) {
        for &at in self.grid_regions.get(&grid).into_iter().flatten() {
            if let Some(slot) = &mut self.grid_slots[at as usize] {
                change(slot);
            }
        }
    }

    fn add_slot(&mut self, slot: GridSlot) -> u32 {
        let name = (slot.grid, slot.region.to_array());
        let at = self.free_grid_slots.pop().unwrap_or_else(|| {
            self.grid_slots.push(None);
            (self.grid_slots.len() - 1) as u32
        });
        self.grid_slots[at as usize] = Some(slot);
        self.grid_index.insert(name, at);
        self.grid_regions.entry(slot.grid).or_default().push(at);
        at
    }

    /// The slot for geometry of `grid` in `region`, if the grid is placed.
    pub(crate) fn slot_for(&mut self, grid: GridId, region: IVec3) -> Option<u32> {
        if let Some(&slot) = self.grid_index.get(&(grid, region.to_array())) {
            return Some(slot);
        }
        let first = *self.grid_index.get(&(grid, [0; 3]))?;
        let first = self.grid_slots[first as usize]?;
        Some(self.add_slot(GridSlot {
            region,
            chunks: 0,
            ..first
        }))
    }

    /// Removes a grid and all its geometry.
    pub fn remove_grid(&mut self, grid: GridId) {
        let mut keys: Vec<ChunkKey> = self
            .chunks
            .keys()
            .filter(|k| k.grid == grid)
            .copied()
            .collect();
        // The order decides which instance slots are reused first.
        keys.sort_unstable();
        for key in keys {
            self.remove(key);
        }
        self.clear_grid_light(grid);
        for at in self.grid_regions.remove(&grid).into_iter().flatten() {
            if let Some(slot) = self.grid_slots[at as usize].take() {
                self.grid_index.remove(&(grid, slot.region.to_array()));
                self.free_grid_slots.push(at);
            }
        }
        self.visible_filters.remove(&grid);
    }

    /// Restricts colour passes for `grid` to `chunks` (for example the
    /// result of a `quasar_voxel_view::VisibilityGraph` traversal), or draws
    /// every chunk again with `None`. Only [`prepare`](Self::prepare) looks at
    /// it: shadow passes, the game's own [`prepare_pass`](Self::prepare_pass)
    /// and chunks listed in [`VoxelPassOptions::translucent_order`] are drawn
    /// without the filter.
    ///
    /// [`VoxelPassOptions::translucent_order`]: crate::VoxelPassOptions::translucent_order
    pub fn set_visible_chunks(&mut self, grid: GridId, chunks: Option<&[IVec3]>) {
        match chunks {
            Some(chunks) => {
                let set = self.visible_filters.entry(grid).or_default();
                if set.len() == chunks.len() && chunks.iter().all(|c| set.contains(c)) {
                    return;
                }
                set.clear();
                set.extend(chunks.iter().copied());
            }
            None => {
                if self.visible_filters.remove(&grid).is_none() {
                    return;
                }
            }
        }
        self.draw_version += 1;
    }

    /// Where each grid slot is relative to a camera at `origin`.
    pub(crate) fn grid_matrices(&self, origin: DVec3) -> Vec<Mat4> {
        let matrix = |slot: &Option<GridSlot>| {
            slot.map_or(Mat4::IDENTITY, |slot| slot.camera_relative(origin))
        };
        self.grid_slots.iter().map(matrix).collect()
    }

    pub(crate) fn instance_grid(&self, instance: u32) -> u32 {
        self.instances[instance as usize][4]
    }
}
