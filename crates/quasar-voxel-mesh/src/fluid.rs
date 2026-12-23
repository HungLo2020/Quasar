//! Fluid surfaces: water, lava, slime, any liquid stored as a kind and a
//! level per cell.
//!
//! [`FluidExtractor`] reads two padded snapshots, the fluid kind (0 for
//! none) and its level (1 to [`FluidOptions::max_level`]), and emits:
//!
//! * a **top surface** whose four corners take their height from the cells
//!   around them, so a pool is flat, a spreading flow slopes down towards
//!   its thin edge, and a cell under the same fluid joins it at full height;
//! * **sides** and a **bottom** wherever the neighbour is neither the same
//!   fluid nor an opaque block.
//!
//! Sloped tops use the kind's flowing material with texture coordinates
//! turned to run downhill; flat tops use the still material. Light comes
//! from optional block and sky light snapshots (the cell itself for the top,
//! the neighbour for the other faces). Output order is deterministic.
use crate::ExtractStats;
use crate::culled::cube_face;
use crate::quad::{MeshSink, Quad};
use quasar_math::{IVec3, Vec2, Vec3};
use quasar_voxel::{Face, Layer, Snapshot};

/// How one fluid kind looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluidStyle {
    /// Material of a flat top.
    pub still: u32,
    /// Material of a sloped top (texture runs downhill).
    pub flowing: u32,
    /// Material of sides and the bottom.
    pub side: u32,
    /// Render layer (usually translucent).
    pub layer: Layer,
}

impl FluidStyle {
    pub const fn new(material: u32, layer: Layer) -> Self {
        Self {
            still: material,
            flowing: material,
            side: material,
            layer,
        }
    }
}

/// Fluid meshing settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidOptions {
    /// Level of a full cell.
    pub max_level: u8,
    /// Surface height of a full cell with no fluid above it (just below
    /// the cell top, so a pool's surface sits under the bank).
    pub surface: f32,
}

impl Default for FluidOptions {
    fn default() -> Self {
        Self {
            max_level: 8,
            surface: 0.875,
        }
    }
}

/// Snapshots read by [`FluidExtractor`] (all with the same padding, ≥ 1).
#[derive(Clone, Copy)]
pub struct FluidInput<'a> {
    /// Fluid kind per cell, 0 for none.
    pub kind: &'a Snapshot<u8>,
    /// Fluid level per cell.
    pub level: &'a Snapshot<u8>,
    /// Block ids, for culling against opaque blocks.
    pub blocks: &'a Snapshot<u16>,
    /// Per block id: an opaque block hides fluid faces against it.
    pub opaque: &'a [bool],
    pub block_light: Option<&'a Snapshot<u8>>,
    pub sky_light: Option<&'a Snapshot<u8>>,
}

impl FluidInput<'_> {
    fn kind(&self, p: IVec3) -> u8 {
        self.kind.at(p.x, p.y, p.z)
    }
    fn opaque(&self, p: IVec3) -> bool {
        let b = self.blocks.at(p.x, p.y, p.z) as usize;
        self.opaque.get(b).copied().unwrap_or(false)
    }
    fn light(&self, p: IVec3) -> u8 {
        let b = self.block_light.map_or(0, |s| s.at(p.x, p.y, p.z));
        let s = self.sky_light.map_or(0, |s| s.at(p.x, p.y, p.z));
        (b & 15) | ((s & 15) << 4)
    }
}

/// Fluid surface extractor. Stateless; reusable.
#[derive(Clone, Copy, Debug, Default)]
pub struct FluidExtractor {
    pub options: FluidOptions,
}

impl FluidExtractor {
    pub fn new(options: FluidOptions) -> Self {
        Self { options }
    }

    /// Surface height of a cell of `kind` at `p` (0 when it holds none).
    fn height(&self, input: &FluidInput<'_>, p: IVec3) -> f32 {
        let level = input.level.at(p.x, p.y, p.z).min(self.options.max_level);
        f32::from(level) / f32::from(self.options.max_level.max(1)) * self.options.surface
    }

    /// Height of the top corner at lattice point (`x`, `z`) of the row of
    /// cells at `y`, for fluid `kind`: the average over the four cells
    /// around it (empty cells count as 0, opaque ones are skipped), or full
    /// when any of them has the same fluid above.
    fn corner(&self, input: &FluidInput<'_>, kind: u8, x: i32, y: i32, z: i32) -> f32 {
        let mut sum = 0.0;
        let mut n = 0u32;
        for (dx, dz) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
            let c = IVec3::new(x + dx, y, z + dz);
            if input.kind(c) == kind {
                if input.kind(c + IVec3::Y) == kind {
                    return 1.0;
                }
                sum += self.height(input, c);
                n += 1;
            } else if !input.opaque(c) {
                n += 1;
            }
        }
        if n == 0 { 0.0 } else { sum / n as f32 }
    }

    /// Meshes every fluid cell of the snapshot's centre chunk. `styles`
    /// is indexed by kind; kinds without a style are skipped.
    pub fn extract(
        &self,
        input: FluidInput<'_>,
        styles: &[Option<FluidStyle>],
        sink: &mut dyn MeshSink,
    ) -> ExtractStats {
        let pad = input.kind.pad() as i32;
        assert!(pad >= 1, "fluid extraction needs a padded snapshot");
        let n = input.kind.edge() as i32 - 2 * pad;
        let mut stats = ExtractStats::default();
        for y in 0..n {
            for z in 0..n {
                for x in 0..n {
                    self.extract_cell(&input, styles, IVec3::new(x, y, z), sink, &mut stats);
                }
            }
        }
        stats
    }

    /// Meshes the fluid of one cell (snapshot-local coordinates, inside
    /// the padding), adding to `stats`. [`extract`](Self::extract) runs it
    /// for every cell in `Y, Z, X` order; [`FluidCells`] runs it inside a
    /// [`CulledModelExtractor`](crate::CulledModelExtractor) walk.
    pub fn extract_cell(
        &self,
        input: &FluidInput<'_>,
        styles: &[Option<FluidStyle>],
        cell: IVec3,
        sink: &mut dyn MeshSink,
        stats: &mut ExtractStats,
    ) {
        let input = *input;
        let (x, y, z) = (cell.x, cell.y, cell.z);
        let kind = input.kind(cell);
        let Some(style) = styles.get(usize::from(kind)).copied().flatten() else {
            return;
        };
        if kind == 0 {
            return;
        }
        stats.cells += 1;
        let covered = input.kind(cell + IVec3::Y) == kind;
        // Corner heights at (x, z), (x+1, z), (x, z+1), (x+1, z+1).
        let h = if covered {
            [1.0; 4]
        } else {
            [
                self.corner(&input, kind, x, y, z),
                self.corner(&input, kind, x + 1, y, z),
                self.corner(&input, kind, x, y, z + 1),
                self.corner(&input, kind, x + 1, y, z + 1),
            ]
        };
        let height_at = |p: Vec3| -> f32 {
            let i = usize::from(p.x > 0.5) + 2 * usize::from(p.z > 0.5);
            h[i]
        };
        for face in [
            Face::PosY,
            Face::NegY,
            Face::NegX,
            Face::PosX,
            Face::NegZ,
            Face::PosZ,
        ] {
            let next = cell + face.normal();
            if input.kind(next) == kind || input.opaque(next) && face != Face::PosY {
                stats.culled += 1;
                continue;
            }
            let mut positions = cube_face(face);
            if face != Face::NegY {
                for p in &mut positions {
                    if p.y > 0.5 {
                        p.y = height_at(*p);
                    }
                }
            }
            // Sides squeezed to nothing (a dry edge) are skipped.
            if face.axis() != 1 && positions.iter().all(|p| p.y <= 1e-4) {
                stats.culled += 1;
                continue;
            }
            let (material, uv) = if face == Face::PosY {
                self.top_uv(h, &style)
            } else {
                let uv = positions.map(|p| match face.axis() {
                    0 => Vec2::new(p.z, 1.0 - p.y),
                    1 => Vec2::new(p.x, p.z),
                    _ => Vec2::new(p.x, 1.0 - p.y),
                });
                (style.side, uv)
            };
            let flat = face != Face::PosY || h.iter().all(|v| (v - h[0]).abs() < 1e-4);
            let origin = cell.as_vec3();
            let world = positions.map(|p| origin + p);
            let normal = (world[1] - world[0])
                .cross(world[3] - world[0])
                .normalize_or_zero();
            let light_from = if face == Face::PosY && !covered {
                cell
            } else {
                next
            };
            let quad = Quad {
                positions: world,
                normal,
                // Only flat, whole-cell faces are axis quads.
                face: (flat && face.axis() == 1).then_some(face),
                uv,
                material,
                ao: [3; 4],
                light: [input.light(light_from); 4],
                tint: u32::MAX,
                colors: None,
                user: 0,
                flipped: false,
                size: [1, 1],
                fine: None,
            };
            sink.quad(style.layer, &quad);
            stats.quads += 1;
        }
    }

    /// Material and texture coordinates of a top with corner heights `h`:
    /// still when flat, otherwise flowing with the texture turned downhill.
    fn top_uv(&self, h: [f32; 4], style: &FluidStyle) -> (u32, [Vec2; 4]) {
        let corners = cube_face(Face::PosY);
        let base = corners.map(|p| Vec2::new(p.x, p.z));
        // Downhill direction in x/z.
        let dx = (h[1] + h[3]) - (h[0] + h[2]);
        let dz = (h[2] + h[3]) - (h[0] + h[1]);
        let flow = Vec2::new(-dx, -dz);
        if flow.length_squared() < 1e-6 {
            return (style.still, base);
        }
        // Rotate so the texture's +v axis points downhill, one tile further
        // on: vertex formats hold no negative coordinates.
        let dir = flow.normalize();
        let (s, c) = (dir.x, dir.y);
        let uv = base.map(|p| {
            let q = p - Vec2::splat(0.5);
            Vec2::new(q.x * c - q.y * s, q.x * s + q.y * c) + Vec2::splat(1.5)
        });
        (style.flowing, uv)
    }
}

/// Fluid faces emitted per cell inside a
/// [`CulledModelExtractor::extract_with`](crate::CulledModelExtractor::extract_with)
/// walk, right after each cell's block model, so models and liquids
/// interleave in the layer buffers the way a mesher that does both per
/// cell orders them. The fluid snapshots must cover the same chunk with
/// the same padding as the block snapshot.
pub struct FluidCells<'a> {
    pub extractor: FluidExtractor,
    pub input: FluidInput<'a>,
    pub styles: &'a [Option<FluidStyle>],
    /// Fluid cells and culled faces so far (quads are counted by the
    /// extractor).
    pub stats: ExtractStats,
}

impl<'a> FluidCells<'a> {
    pub fn new(
        extractor: FluidExtractor,
        input: FluidInput<'a>,
        styles: &'a [Option<FluidStyle>],
    ) -> Self {
        Self {
            extractor,
            input,
            styles,
            stats: ExtractStats::default(),
        }
    }
}

impl crate::culled::CellEmitter for FluidCells<'_> {
    fn after(&mut self, cell: &crate::culled::CellContext<'_>, sink: &mut dyn MeshSink) -> usize {
        let before = self.stats.quads;
        self.extractor
            .extract_cell(&self.input, self.styles, cell.local, sink, &mut self.stats);
        self.stats.quads - before
    }
}
