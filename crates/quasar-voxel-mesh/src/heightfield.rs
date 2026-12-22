//! Coarse heightfield meshes for far terrain.
//!
//! [`HeightfieldMesher`] turns column samples (surface height and materials)
//! into blocky terrain: a top face per coarse cell, merged along rows, and
//! side faces where a neighbour is lower. Cells are `step` blocks wide
//! (`2^level`), heights are rounded to whole cells, and side faces on the
//! tile's border reach `skirt` cells further down so tiles of different
//! levels meet without cracks. Output is chunk-local axis quads in cell
//! units that pack as [`crate::PackedQuad`]s; place them with a scale of
//! `step` at [`HeightTile::origin`].
use crate::format::{canonical_corners, packed_uv};
use crate::quad::{MeshBuffers, MeshSink, Quad};
use quasar_math::{IVec3, Vec3};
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

/// A meshed tile.
#[derive(Clone, Debug, Default)]
pub struct HeightTile {
    pub mesh: MeshBuffers,
    /// Block coordinate of local `(0, 0, 0)`.
    pub origin: IVec3,
    /// Blocks per local unit.
    pub step: i32,
    pub quads: usize,
}

/// Tallest packed quad side and highest packed coordinate.
const MAX_SPAN: i32 = 32;
const MAX_LOCAL: i32 = 63;

impl HeightfieldMesher {
    /// Meshes the tile whose minimum corner is block `(x0, z0)`, with cells
    /// `step` blocks wide.
    pub fn mesh(
        &self,
        x0: i32,
        z0: i32,
        step: i32,
        sampler: &(impl ColumnSampler + ?Sized),
    ) -> HeightTile {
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
                    (c.height + 1).div_euclid(step)
                        + i32::from((c.height + 1).rem_euclid(step) * 2 >= step)
                };
                cols.push((top, c));
            }
        }
        let at = |cx: i32, cz: i32| cols[((cz + 1) as usize) * edge + (cx + 1) as usize];
        let present = cols.iter().filter(|c| c.0 != i32::MIN);
        let (lo, hi) = present.fold((i32::MAX, i32::MIN), |(lo, hi), c| {
            (lo.min(c.0), hi.max(c.0))
        });
        let mut tile = HeightTile {
            step,
            ..HeightTile::default()
        };
        if lo > hi {
            tile.origin = IVec3::new(x0, 0, z0);
            return tile;
        }
        // Local y 0 sits `skirt` cells below the lowest surface; surfaces
        // above the packable range are clamped.
        let base = (lo - self.skirt).max(hi - MAX_LOCAL);
        tile.origin = IVec3::new(x0, base * step, z0);
        let local = |top: i32| (top - base).clamp(0, MAX_LOCAL);
        let mut sink = Collect(&mut tile.mesh, self.layer, 0);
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
                while cx + w < n && w < MAX_SPAN {
                    let (t2, c2) = at(cx + w, cz);
                    if t2 != top || c2.top != c.top {
                        break;
                    }
                    w += 1;
                }
                let y = local(top);
                sink.quad(self.face(
                    Face::PosY,
                    Vec3::new(cx as f32, y as f32, cz as f32),
                    w,
                    1,
                    c.top,
                ));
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
                let y_top = local(top);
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
                        0
                    } else {
                        local(neighbour)
                    };
                    if border {
                        floor = (floor.min(y_top) - self.skirt).max(0);
                    }
                    let mut y = floor;
                    while y < y_top {
                        let h = (y_top - y).min(MAX_SPAN);
                        // The plane sits on the cell's own boundary.
                        let px = if face == Face::PosX { cx + 1 } else { cx };
                        let pz = if face == Face::PosZ { cz + 1 } else { cz };
                        let min = Vec3::new(px as f32, y as f32, pz as f32);
                        let (w, hh) = if face.axis() == 0 { (h, 1) } else { (1, h) };
                        sink.quad(self.face(face, min, w, hh, c.side));
                        y += h;
                    }
                }
            }
        }
        tile.quads = sink.2;
        tile
    }

    /// An axis quad with its minimum corner at `min`, `w × h` cells along
    /// the face's tangent axes.
    fn face(&self, face: Face, min: Vec3, w: i32, h: i32, material: u32) -> Quad {
        let (ua, va) = match face.axis() {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        };
        let positions = canonical_corners(face, min, w as f32, h as f32);
        let uv = positions
            .map(|p| packed_uv(face, p[ua] - min[ua], p[va] - min[va], w as f32, h as f32));
        Quad {
            positions,
            normal: face.normal().as_vec3(),
            face: Some(face),
            uv,
            material,
            ao: [3; 4],
            light: [self.light; 4],
            tint: u32::MAX,
            colors: None,
            user: 0,
            flipped: false,
            size: [w as u8, h as u8],
            fine: None,
        }
    }
}

struct Collect<'a>(&'a mut MeshBuffers, Layer, usize);

impl Collect<'_> {
    fn quad(&mut self, quad: Quad) {
        self.0.quad(self.1, &quad);
        self.2 += 1;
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
            let quads = &tile.mesh.layers[0].1.quads;
            assert_eq!(quads.len(), tile.quads);
            let mut area = 0;
            for q in quads {
                PackedQuad::encode(q).expect("far quads pack");
                if q.face == Some(Face::PosY) {
                    area += i32::from(q.size[0]) * i32::from(q.size[1]);
                }
            }
            assert_eq!(area, 16 * 16, "step {step}");
            assert_eq!(tile.origin.x, -64);
            assert_eq!(tile.origin.y % step, 0);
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
        let quads = &tile.mesh.layers[0].1.quads;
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
        assert_eq!(tile.origin.y, 8 * 4);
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
}
