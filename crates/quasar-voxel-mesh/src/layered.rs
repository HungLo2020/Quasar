//! Layered far terrain: columns with several solid spans.
//!
//! [`HeightfieldMesher`](crate::HeightfieldMesher) keeps one surface per
//! column, which loses overhangs, floating islands, cave ceilings and
//! bridges. [`LayeredMesher`] meshes columns made of stacked
//! [`Segment`]s instead: every span gets its top and bottom faces and the
//! parts of its sides that the neighbouring column does not cover. Cells are
//! `step` blocks wide; span ends are rounded to whole cells. A span
//! thinner than a cell keeps one, unless the span below already fills it. On the tile border, side openings
//! reach `skirt` cells further down (below the lowest span too) and a band
//! of `skirt` cells under each top is always drawn, so tiles of different
//! levels meet without cracks.
//!
//! Output is split into vertical slices of [`LAYER_SLICE`] cells so any
//! world height packs as [`crate::PackedQuad`]s: each [`LayeredSlice`] is
//! placed with a scale of `step` at its own origin.
use crate::culled::tangents;
use crate::format::{canonical_corners, packed_uv};
use crate::quad::{MeshBuffers, MeshSink, Quad};
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{Face, Layer};

/// One solid span of a column, in blocks (`bottom..=top`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub bottom: i32,
    pub top: i32,
    /// Material of the top face.
    pub top_material: u32,
    /// Material of the side faces.
    pub side_material: u32,
    /// Material of the bottom face (cave ceilings, overhangs).
    pub bottom_material: u32,
}

impl Segment {
    /// A span with one material on every face.
    pub fn solid(bottom: i32, top: i32, material: u32) -> Self {
        Self {
            bottom,
            top,
            top_material: material,
            side_material: material,
            bottom_material: material,
        }
    }
}

/// Supplies layered columns. `sample(x, z, step, out)` appends the spans of
/// the `step × step` block cell starting at block `(x, z)`, bottom to top.
/// A game can fill this from its own generator, a saved far-terrain store or
/// loaded chunks; nothing here assumes how the spans were made.
pub trait LayerSampler {
    fn sample(&self, x: i32, z: i32, step: i32, out: &mut Vec<Segment>);
}

impl<F: Fn(i32, i32, i32, &mut Vec<Segment>)> LayerSampler for F {
    fn sample(&self, x: i32, z: i32, step: i32, out: &mut Vec<Segment>) {
        self(x, z, step, out)
    }
}

/// Cells per vertical slice of a [`LayeredTile`] (the tallest packed quad).
pub const LAYER_SLICE: i32 = 32;

/// Mesher settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayeredMesher {
    /// Cells per tile side.
    pub cells: u32,
    /// Cells the lowest span's border sides extend downwards.
    pub skirt: i32,
    /// Light on every vertex (sky light in the high nibble).
    pub light: u8,
    /// Layer the faces go to.
    pub layer: Layer,
    /// Emit the bottom face of each column's lowest span (off: the world's
    /// floor is never seen).
    pub lowest_bottoms: bool,
}

impl Default for LayeredMesher {
    fn default() -> Self {
        Self {
            cells: 16,
            skirt: 2,
            light: 0xf0,
            layer: Layer::Opaque,
            lowest_bottoms: false,
        }
    }
}

/// One vertical slice of a meshed tile. Its place is a scale of `step` at
/// `origin`.
#[derive(Clone, Debug, Default)]
pub struct LayeredSlice {
    /// Which slice of the tile this is, from the bottom ([`LayeredMesher`]
    /// counts from height 0, so slices below it are negative).
    pub index: i32,
    /// Block coordinate of local `(0, 0, 0)`.
    pub origin: IVec3,
    pub mesh: MeshBuffers,
}

/// A meshed tile of far terrain.
#[derive(Clone, Debug, Default)]
pub struct LayeredTile {
    /// Non-empty slices, bottom to top.
    pub slices: Vec<LayeredSlice>,
    /// Blocks per local unit.
    pub step: i32,
    pub quads: usize,
}

/// A span in cells, `[bottom, top)`.
#[derive(Clone, Copy, Debug)]
struct Span {
    bottom: i32,
    top: i32,
    seg: Segment,
}

/// The cell boundary nearest to a block boundary.
pub(crate) fn round_cells(block: i32, step: i32) -> i32 {
    block.div_euclid(step) + i32::from(block.rem_euclid(step) * 2 >= step)
}

/// A face before slicing: plane position and span along y in cells.
pub(crate) struct Pending {
    pub face: Face,
    /// Minimum corner in tile cells (y in absolute cells).
    pub min: IVec3,
    /// Cells along x (tops and bottoms; 1 on sides).
    pub w: i32,
    /// Cells along y (sides; 1 on tops and bottoms).
    pub h: i32,
    pub material: u32,
}

impl LayeredMesher {
    /// Meshes the tile whose minimum corner is block `(x0, z0)`, with cells
    /// `step` blocks wide.
    pub fn mesh(
        &self,
        x0: i32,
        z0: i32,
        step: i32,
        sampler: &(impl LayerSampler + ?Sized),
    ) -> LayeredTile {
        let n = self.cells as i32;
        let edge = (n + 2) as usize;
        let mut segments = Vec::new();
        let mut columns: Vec<Vec<Span>> = Vec::with_capacity(edge * edge);
        for cz in -1..=n {
            for cx in -1..=n {
                segments.clear();
                sampler.sample(x0 + cx * step, z0 + cz * step, step, &mut segments);
                segments.sort_by_key(|s| s.bottom);
                let mut spans: Vec<Span> = Vec::with_capacity(segments.len());
                for seg in &segments {
                    if seg.top < seg.bottom {
                        continue;
                    }
                    let mut bottom = round_cells(seg.bottom, step);
                    let top = round_cells(seg.top + 1, step).max(bottom + 1);
                    if let Some(last) = spans.last() {
                        bottom = bottom.max(last.top);
                    }
                    if top > bottom {
                        spans.push(Span {
                            bottom,
                            top,
                            seg: *seg,
                        });
                    }
                }
                columns.push(spans);
            }
        }
        let at = |cx: i32, cz: i32| &columns[((cz + 1) as usize) * edge + (cx + 1) as usize];
        let mut faces = Vec::new();
        // Tops and bottoms, merged along x while level, material and
        // exposure match.
        for cz in 0..n {
            // Open runs: (y, material, face, start cx, width).
            let mut open: Vec<(i32, u32, Face, i32, i32)> = Vec::new();
            for cx in 0..=n {
                let mut here: Vec<(i32, u32, Face)> = Vec::new();
                if cx < n {
                    let spans = at(cx, cz);
                    for (i, s) in spans.iter().enumerate() {
                        let covered_above = spans.get(i + 1).is_some_and(|a| a.bottom == s.top);
                        if !covered_above {
                            here.push((s.top, s.seg.top_material, Face::PosY));
                        }
                        let covered_below = i > 0 && spans[i - 1].top == s.bottom;
                        if !covered_below && (i > 0 || self.lowest_bottoms) {
                            here.push((s.bottom, s.seg.bottom_material, Face::NegY));
                        }
                    }
                }
                let mut next = Vec::new();
                for run in open.drain(..) {
                    let pos = here
                        .iter()
                        .position(|h| (h.0, h.1, h.2) == (run.0, run.1, run.2));
                    match pos {
                        Some(p) if run.4 < LAYER_SLICE => {
                            here.swap_remove(p);
                            next.push((run.0, run.1, run.2, run.3, run.4 + 1));
                        }
                        _ => faces.push(Pending {
                            face: run.2,
                            min: IVec3::new(run.3, run.0, cz),
                            w: run.4,
                            h: 1,
                            material: run.1,
                        }),
                    }
                }
                for h in here {
                    next.push((h.0, h.1, h.2, cx, 1));
                }
                open = next;
            }
        }
        // Sides: the parts of each span the neighbour does not cover.
        let mut gaps = Vec::new();
        for cz in 0..n {
            for cx in 0..n {
                let spans = at(cx, cz);
                for (face, dx, dz) in [
                    (Face::NegX, -1, 0),
                    (Face::PosX, 1, 0),
                    (Face::NegZ, 0, -1),
                    (Face::PosZ, 0, 1),
                ] {
                    let (nx, nz) = (cx + dx, cz + dz);
                    let border = nx < 0 || nz < 0 || nx >= n || nz >= n;
                    let neighbour = at(nx, nz);
                    let px = if face == Face::PosX { cx + 1 } else { cx };
                    let pz = if face == Face::PosZ { cz + 1 } else { cz };
                    for (i, s) in spans.iter().enumerate() {
                        gaps.clear();
                        uncovered(s.bottom, s.top, neighbour, &mut gaps);
                        if border && self.skirt > 0 {
                            // Skirts: each opening reaches `skirt` cells
                            // further down (the lowest span below its own
                            // bottom), and a band below the top is always
                            // drawn, so a neighbour tile of another level
                            // never shows a crack.
                            let floor = if i == 0 {
                                s.bottom - self.skirt
                            } else {
                                s.bottom
                            };
                            for g in gaps.iter_mut() {
                                g.0 = (g.0 - self.skirt).max(floor);
                            }
                            gaps.push(((s.top - self.skirt).max(floor), s.top));
                            merge(&mut gaps);
                        }
                        for &(lo, hi) in &gaps {
                            faces.push(Pending {
                                face,
                                min: IVec3::new(px, lo, pz),
                                w: 1,
                                h: hi - lo,
                                material: s.seg.side_material,
                            });
                        }
                    }
                }
            }
        }
        Slicer {
            origin: IVec3::new(x0, 0, z0),
            height: LAYER_SLICE,
            light: self.light,
            layer: self.layer,
        }
        .slice(step, faces)
    }
}

/// Cuts a tile's faces into slices that pack.
pub(crate) struct Slicer {
    /// Minimum corner: blocks in x and z, cells in y.
    pub origin: IVec3,
    /// Cells per slice, at most the 64 that packed quads can start at.
    pub height: i32,
    pub light: u8,
    pub layer: Layer,
}

impl Slicer {
    pub fn slice(&self, step: i32, faces: Vec<Pending>) -> LayeredTile {
        let mut slices: std::collections::BTreeMap<i32, MeshBuffers> = Default::default();
        let mut quads = 0;
        for f in faces {
            let mut y = f.min.y - self.origin.y;
            let end = y + f.h;
            loop {
                let index = y.div_euclid(self.height);
                let local = y - index * self.height;
                let h = if f.face.axis() == 1 {
                    1
                } else {
                    (end - y).min(self.height - local).min(LAYER_SLICE)
                };
                let min = Vec3::new(f.min.x as f32, local as f32, f.min.z as f32);
                let quad = if f.face.axis() == 1 {
                    self.face(f.face, min, f.w, 1, f.material)
                } else if f.face.axis() == 0 {
                    self.face(f.face, min, h, 1, f.material)
                } else {
                    self.face(f.face, min, 1, h, f.material)
                };
                slices.entry(index).or_default().quad(self.layer, &quad);
                quads += 1;
                y += h;
                if f.face.axis() == 1 || y >= end {
                    break;
                }
            }
        }
        LayeredTile {
            slices: slices
                .into_iter()
                .map(|(index, mesh)| LayeredSlice {
                    index,
                    origin: IVec3::new(
                        self.origin.x,
                        (self.origin.y + index * self.height) * step,
                        self.origin.z,
                    ),
                    mesh,
                })
                .collect(),
            step,
            quads,
        }
    }

    /// An axis quad with its minimum corner at `min`, `w × h` cells along
    /// the face's tangent axes.
    fn face(&self, face: Face, min: Vec3, w: i32, h: i32, material: u32) -> Quad {
        let (ua, va) = tangents(face.axis());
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

/// Sorts intervals and joins overlapping or touching ones.
fn merge(gaps: &mut Vec<(i32, i32)>) {
    gaps.sort_unstable();
    let mut out: Vec<(i32, i32)> = Vec::with_capacity(gaps.len());
    for &(lo, hi) in gaps.iter() {
        match out.last_mut() {
            Some(last) if lo <= last.1 => last.1 = last.1.max(hi),
            _ => out.push((lo, hi)),
        }
    }
    *gaps = out;
}

/// Appends the parts of `[lo, hi)` not covered by `spans` (sorted).
fn uncovered(lo: i32, hi: i32, spans: &[Span], out: &mut Vec<(i32, i32)>) {
    let mut y = lo;
    for s in spans {
        if s.top <= y {
            continue;
        }
        if s.bottom >= hi {
            break;
        }
        if s.bottom > y {
            out.push((y, s.bottom.min(hi)));
        }
        y = y.max(s.top);
        if y >= hi {
            return;
        }
    }
    if y < hi {
        out.push((y, hi));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PackedQuad;

    #[test]
    fn uncovered_parts_of_a_span() {
        let span = |bottom, top| Span {
            bottom,
            top,
            seg: Segment::solid(0, 0, 0),
        };
        let mut out = Vec::new();
        uncovered(0, 10, &[span(2, 4), span(6, 12)], &mut out);
        assert_eq!(out, vec![(0, 2), (4, 6)]);
        out.clear();
        uncovered(0, 10, &[], &mut out);
        assert_eq!(out, vec![(0, 10)]);
        out.clear();
        uncovered(3, 5, &[span(0, 8)], &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn a_thin_span_on_another_joins_it() {
        let two = |_: i32, _: i32, _: i32, out: &mut Vec<Segment>| {
            out.extend([Segment::solid(0, 0, 1), Segment::solid(1, 1, 2)]);
        };
        let tile = LayeredMesher::default().mesh(0, 0, 4, &two);
        let quads = &tile.slices.last().unwrap().mesh.layers[0].1.quads;
        let mut tops = quads.iter().filter(|q| q.face == Some(Face::PosY));
        assert!(tops.all(|q| q.material == 1 && q.positions[0].y == 1.0));
    }

    #[test]
    fn tall_columns_split_into_packable_slices() {
        // A lone 384-block pillar: its sides run the whole height.
        let tall = |x: i32, z: i32, _s: i32, out: &mut Vec<Segment>| {
            if (x, z) == (4, 4) {
                out.push(Segment::solid(-64, 319, 1));
            }
        };
        let tile = LayeredMesher::default().mesh(0, 0, 1, &tall);
        assert!(tile.slices.len() >= 12, "384 blocks span 12+ slices");
        for slice in &tile.slices {
            assert_eq!(slice.origin.y, slice.index * LAYER_SLICE);
            for q in &slice.mesh.layers[0].1.quads {
                PackedQuad::encode(q).expect("layered quads pack");
            }
        }
    }
}
