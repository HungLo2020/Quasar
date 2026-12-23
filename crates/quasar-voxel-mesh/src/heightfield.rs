//! Coarse heightfield meshes for far terrain.
//!
//! [`HeightfieldMesher`] turns column samples (surface height and materials)
//! into blocky terrain: a top face per coarse cell, merged along rows, and
//! side faces where a neighbour is lower. Cells are `step` blocks wide
//! (`2^level`), heights are rounded to whole cells, and side faces on the
//! tile's border reach `skirt` cells further down so tiles of different
//! levels meet without cracks. Output is chunk-local axis quads in cell
//! units that pack as [`crate::PackedQuad`]s; place each slice of the
//! [`LayeredTile`] with a scale of `step` at its origin. A tile is one slice
//! unless its ground is more than 64 cells from lowest to highest.
use crate::layered::{LAYER_SLICE, LayeredTile, Pending, Slicer, round_cells};
use quasar_math::IVec3;
use quasar_voxel::{Face, Layer};

/// One sampled column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    /// Y of the highest solid block (`i32::MIN` for none).
    pub height: i32,
    /// Material of the top face.
    pub top: u32,
    /// Material of the side faces.
    pub side: u32,
}

/// Supplies far-terrain columns. `sample(x, z, step)` describes the
/// `step × step` block cell starting at block `(x, z)`.
pub trait ColumnSampler {
    fn sample(&self, x: i32, z: i32, step: i32) -> Column;
}

impl<F: Fn(i32, i32, i32) -> Column> ColumnSampler for F {
    fn sample(&self, x: i32, z: i32, step: i32) -> Column {
        self(x, z, step)
    }
}

/// Mesher settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeightfieldMesher {
    /// Cells per tile side.
    pub cells: u32,
    /// Cells border side faces extend below the lower neighbour.
    pub skirt: i32,
    /// Light on every vertex (sky light in the high nibble).
    pub light: u8,
    /// Layer the faces go to.
    pub layer: Layer,
}

impl Default for HeightfieldMesher {
    fn default() -> Self {
        Self {
            cells: 16,
            skirt: 2,
            light: 0xf0,
            layer: Layer::Opaque,
        }
    }
}

/// Cells per slice: as many as packed quads can start at.
const SLICE: i32 = 64;

impl HeightfieldMesher {
    /// Meshes the tile whose minimum corner is block `(x0, z0)`, with cells
    /// `step` blocks wide.
    pub fn mesh(
        &self,
        x0: i32,
        z0: i32,
        step: i32,
        sampler: &(impl ColumnSampler + ?Sized),
    ) -> LayeredTile {
        let n = self.cells as i32;
        let edge = (n + 2) as usize;
        // Samples with a one-cell border; heights in cells (column occupies
        // cells `..top`).
        let mut cols = Vec::with_capacity(edge * edge);
        for cz in -1..=n {
            for cx in -1..=n {
                let c = sampler.sample(x0 + cx * step, z0 + cz * step, step);
                let top = if c.height == i32::MIN {
                    i32::MIN
                } else {
                    round_cells(c.height + 1, step)
                };
                cols.push((top, c));
            }
        }
        let at = |cx: i32, cz: i32| cols[((cz + 1) as usize) * edge + (cx + 1) as usize];
        let present = cols.iter().filter(|c| c.0 != i32::MIN);
        let lowest = present.map(|c| c.0).min().unwrap_or(0);
        // The first slice starts `skirt` cells below the lowest surface.
        let base = lowest - self.skirt;
        let mut faces = Vec::new();
        // Top faces, merged along x while height and material match.
        for cz in 0..n {
            let mut cx = 0;
            while cx < n {
                let (top, c) = at(cx, cz);
                if top == i32::MIN {
                    cx += 1;
                    continue;
                }
                let mut w = 1;
                while cx + w < n && w < LAYER_SLICE {
                    let (t2, c2) = at(cx + w, cz);
                    if t2 != top || c2.top != c.top {
                        break;
                    }
                    w += 1;
                }
                faces.push(Pending {
                    face: Face::PosY,
                    min: IVec3::new(cx, top, cz),
                    w,
                    h: 1,
                    material: c.top,
                });
                cx += w;
            }
        }
        // Side faces toward lower neighbours.
        for cz in 0..n {
            for cx in 0..n {
                let (top, c) = at(cx, cz);
                if top == i32::MIN {
                    continue;
                }
                for (face, dx, dz) in [
                    (Face::NegX, -1, 0),
                    (Face::PosX, 1, 0),
                    (Face::NegZ, 0, -1),
                    (Face::PosZ, 0, 1),
                ] {
                    let (nx, nz) = (cx + dx, cz + dz);
                    let neighbour = at(nx, nz).0;
                    let border = nx < 0 || nz < 0 || nx >= n || nz >= n;
                    let mut floor = if neighbour == i32::MIN {
                        base
                    } else {
                        neighbour
                    };
                    if border {
                        floor = (floor.min(top) - self.skirt).max(base);
                    }
                    if floor < top {
                        // The plane sits on the cell's own boundary.
                        let px = if face == Face::PosX { cx + 1 } else { cx };
                        let pz = if face == Face::PosZ { cz + 1 } else { cz };
                        faces.push(Pending {
                            face,
                            min: IVec3::new(px, floor, pz),
                            w: 1,
                            h: top - floor,
                            material: c.side,
                        });
                    }
                }
            }
        }
        Slicer {
            origin: IVec3::new(x0, base, z0),
            height: SLICE,
            light: self.light,
            layer: self.layer,
        }
        .slice(step, faces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PackedQuad;

    fn hills(x: i32, z: i32, step: i32) -> Column {
        let (cx, cz) = (x + step / 2, z + step / 2);
        Column {
            height: 20 + ((cx as f32 * 0.07).sin() * 8.0 + (cz as f32 * 0.05).cos() * 6.0) as i32,
            top: 2,
            side: 3,
        }
    }

    #[test]
    fn tiles_pack_and_cover_every_cell_with_a_top_face() {
        let mesher = HeightfieldMesher::default();
        for step in [1, 2, 4, 16] {
            let tile = mesher.mesh(-64, 32, step, &hills);
            let quads = &tile.slices[0].mesh.layers[0].1.quads;
            assert_eq!(quads.len(), tile.quads);
            let mut area = 0;
            for q in quads {
                PackedQuad::encode(q).expect("far quads pack");
                if q.face == Some(Face::PosY) {
                    area += i32::from(q.size[0]) * i32::from(q.size[1]);
                }
            }
            assert_eq!(area, 16 * 16, "step {step}");
            assert_eq!(tile.slices[0].origin.x, -64);
            assert_eq!(tile.slices[0].origin.y % step, 0);
        }
    }

    #[test]
    fn border_skirts_reach_below_the_lower_side_and_flat_ground_has_only_skirts() {
        let flat = |_x: i32, _z: i32, _s: i32| Column {
            height: 40,
            top: 1,
            side: 1,
        };
        let tile = HeightfieldMesher::default().mesh(0, 0, 4, &flat);
        let quads = &tile.slices[0].mesh.layers[0].1.quads;
        let sides: Vec<_> = quads
            .iter()
            .filter(|q| q.face != Some(Face::PosY))
            .collect();
        // One skirt face per border cell edge.
        assert_eq!(sides.len(), 4 * 16);
        for q in sides {
            let ys: Vec<f32> = q.positions.iter().map(|p| p.y).collect();
            let lo = ys.iter().copied().fold(f32::MAX, f32::min);
            let hi = ys.iter().copied().fold(f32::MIN, f32::max);
            assert_eq!(hi - lo, 2.0);
        }
        // 41 blocks tall at step 4 rounds to 10 cells; local 0 is 2 below.
        assert_eq!(tile.slices[0].origin.y, 8 * 4);
    }

    #[test]
    fn empty_columns_emit_nothing() {
        let none = |_x: i32, _z: i32, _s: i32| Column {
            height: i32::MIN,
            top: 0,
            side: 0,
        };
        let tile = HeightfieldMesher::default().mesh(0, 0, 1, &none);
        assert_eq!(tile.quads, 0);
    }

    #[test]
    fn a_tower_far_above_low_ground_leaves_the_ground_where_it_is() {
        let tower = |x: i32, z: i32, _s: i32| Column {
            height: if (x, z) == (5, 5) { 200 } else { 0 },
            top: 1,
            side: 1,
        };
        let tile = HeightfieldMesher::default().mesh(0, 0, 1, &tower);
        assert!(tile.slices.len() > 1);
        let mut tops = std::collections::BTreeMap::new();
        for slice in &tile.slices {
            for q in &slice.mesh.layers[0].1.quads {
                PackedQuad::encode(q).expect("far quads pack");
                if q.face == Some(Face::PosY) {
                    let y = slice.origin.y + q.positions[0].y as i32;
                    *tops.entry(y).or_insert(0) += i32::from(q.size[0]);
                }
            }
        }
        assert_eq!(tops.into_iter().collect::<Vec<_>>(), [(1, 255), (201, 1)]);
    }
}
