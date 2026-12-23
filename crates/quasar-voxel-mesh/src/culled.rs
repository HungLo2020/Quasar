//! Policy-driven per-block model extraction (the parity-capable path).
//!
//! Every output-deciding rule is a trait so a game can reproduce a reference
//! mesher exactly:
//!
//! * [`ModelSource`]: the quads a block emits (in order) for an orientation
//!   and, optionally, its position ([`VariantModels`] picks random variants
//!   and offsets by position).
//! * [`FacePolicy`]: whether a quad with a cull face is hidden by its neighbour.
//! * [`ShadeSource`]: per-vertex ambient occlusion and light.
//! * [`LayerRouter`]: which render layer receives each quad.
//! * [`IterationOrder`]: the cell visit order.
//! * [`CellEmitter`]: extra quads per cell in the same walk (a game's
//!   marker quads, or liquid faces through [`crate::FluidCells`]), written
//!   to the same sink right before or after the cell's model quads.
//!
//! Models may read the cells around them ([`ModelSource::quads_in`] gets a
//! [`CellContext`]), and quads carry per-vertex colour
//! ([`ModelQuad::colors`]) and the game's own payload
//! ([`ModelQuad::user`]) through to the output.
//!
//! Quasar's defaults (driven by a [`BlockCatalog`] and [`ModelLibrary`]) give
//! standard voxel-game results with 4-level AO and smooth light.
use crate::quad::{FineShade, MeshSink, Quad};
use quasar_math::{IVec3, Vec2, Vec3};
use quasar_voxel::{AIR, BlockCatalog, BlockDef, Face, FaceShape, Layer, Orientation, Snapshot};

/// One quad of a block model in block space (`0..1` per axis).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelQuad {
    pub positions: [Vec3; 4],
    pub uv: [Vec2; 4],
    /// Face whose neighbour may hide this quad (`None` = always drawn).
    pub cull: Option<Face>,
    /// Axis face this quad lies on, for AO and compact packing.
    pub face: Option<Face>,
    pub material: u32,
    /// Apply ambient occlusion and smooth light.
    pub shade: bool,
    pub tint: u32,
    /// RGBA8 colour per vertex, copied to [`Quad::colors`].
    pub colors: Option<[u32; 4]>,
    /// The game's own data, copied to [`Quad::user`] unchanged.
    pub user: u64,
}

impl ModelQuad {
    pub fn normal(&self) -> Vec3 {
        let p = &self.positions;
        (p[1] - p[0]).cross(p[3] - p[0]).normalize_or_zero()
    }
    /// The quad rotated about the block centre.
    pub fn rotated(&self, orientation: Orientation) -> Self {
        if orientation == Orientation::IDENTITY {
            return *self;
        }
        let m = orientation.matrix();
        let rotate = |p: Vec3| {
            let c = p - Vec3::splat(0.5);
            Vec3::new(
                m[0][0] as f32 * c.x + m[0][1] as f32 * c.y + m[0][2] as f32 * c.z,
                m[1][0] as f32 * c.x + m[1][1] as f32 * c.y + m[1][2] as f32 * c.z,
                m[2][0] as f32 * c.x + m[2][1] as f32 * c.y + m[2][2] as f32 * c.z,
            ) + Vec3::splat(0.5)
        };
        Self {
            positions: self.positions.map(rotate),
            cull: self.cull.map(|f| orientation.rotate_face(f)),
            face: self.face.map(|f| orientation.rotate_face(f)),
            ..*self
        }
    }
}

/// The four corners of a unit-cube face, counter-clockwise from outside.
pub fn cube_face(face: Face) -> [Vec3; 4] {
    let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
    match face {
        Face::NegX => [v(0., 0., 0.), v(0., 0., 1.), v(0., 1., 1.), v(0., 1., 0.)],
        Face::PosX => [v(1., 0., 1.), v(1., 0., 0.), v(1., 1., 0.), v(1., 1., 1.)],
        Face::NegY => [v(0., 0., 0.), v(1., 0., 0.), v(1., 0., 1.), v(0., 0., 1.)],
        Face::PosY => [v(0., 1., 1.), v(1., 1., 1.), v(1., 1., 0.), v(0., 1., 0.)],
        Face::NegZ => [v(1., 0., 0.), v(0., 0., 0.), v(0., 1., 0.), v(1., 1., 0.)],
        Face::PosZ => [v(0., 0., 1.), v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.)],
    }
}

const FACE_UV: [Vec2; 4] = [
    Vec2::new(0., 1.),
    Vec2::new(1., 1.),
    Vec2::new(1., 0.),
    Vec2::new(0., 0.),
];

/// A unit-cube face as a model quad.
pub fn cube_quad(face: Face, material: u32) -> ModelQuad {
    ModelQuad {
        positions: cube_face(face),
        uv: FACE_UV,
        cull: Some(face),
        face: Some(face),
        material,
        shade: true,
        tint: u32::MAX,
        colors: None,
        user: 0,
    }
}

/// Texture coordinates at `p` (block space) on `face`, as on a whole cube:
/// a smaller face shows the part of the picture that is in front of it.
pub(crate) fn face_uv(face: Face, p: Vec3) -> Vec2 {
    let c = cube_face(face);
    let d = p - c[0];
    Vec2::new(d.dot(c[1] - c[0]), 1.0 - d.dot(c[3] - c[0]))
}

/// A box (`min..max` in block space) as model quads, culled on faces that
/// touch the block boundary. A face shows the part of its picture that a
/// whole cube would show there.
pub fn box_quads(min: Vec3, max: Vec3, materials: [u32; 6]) -> Vec<ModelQuad> {
    Face::ALL
        .into_iter()
        .map(|face| {
            let mut q = cube_quad(face, materials[face.index()]);
            q.positions = q.positions.map(|p| min + p * (max - min));
            // Pictures repeat, so a box that leaves the cell can count from
            // the tile it starts in (vertex formats hold no negative
            // coordinates).
            let uv = q.positions.map(|p| face_uv(face, p));
            let first = uv.iter().fold(uv[0], |a, b| a.min(*b)).floor();
            q.uv = uv.map(|c| c - first);
            let on_boundary = if face.is_positive() {
                max[face.axis()] >= 1.0
            } else {
                min[face.axis()] <= 0.0
            };
            q.cull = on_boundary.then_some(face);
            q
        })
        .collect()
}

/// Custom block models referenced by [`quasar_voxel::BlockDef::model`].
#[derive(Clone, Debug, Default)]
pub struct ModelLibrary {
    models: Vec<Vec<ModelQuad>>,
}

impl ModelLibrary {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add(&mut self, quads: Vec<ModelQuad>) -> u32 {
        self.models.push(quads);
        (self.models.len() - 1) as u32
    }
    pub fn get(&self, model: u32) -> Option<&[ModelQuad]> {
        self.models.get(model as usize).map(Vec::as_slice)
    }
}

/// A cell being meshed, with read access to the padded snapshots around it
/// (connected textures, fences and panes, liquid corners).
#[derive(Clone, Copy)]
pub struct CellContext<'a> {
    pub block: u16,
    pub orientation: Orientation,
    /// World voxel position.
    pub position: IVec3,
    /// Position in the snapshots (chunk-local; neighbours up to the
    /// padding away are readable).
    pub local: IVec3,
    pub input: &'a CulledInput<'a>,
}

impl CellContext<'_> {
    /// Block at `offset` from this cell (within the padding).
    #[inline]
    pub fn block_at(&self, offset: IVec3) -> u16 {
        let p = self.local + offset;
        self.input.blocks.at(p.x, p.y, p.z)
    }
    /// Orientation at `offset` from this cell.
    #[inline]
    pub fn orientation_at(&self, offset: IVec3) -> Orientation {
        let p = self.local + offset;
        Orientation(self.input.orientation.map_or(0, |s| s.at(p.x, p.y, p.z)))
    }
    /// Block and sky light at `offset` from this cell.
    #[inline]
    pub fn light_at(&self, offset: IVec3) -> (u8, u8) {
        let p = self.local + offset;
        (
            self.input.block_light.map_or(0, |s| s.at(p.x, p.y, p.z)),
            self.input.sky_light.map_or(0, |s| s.at(p.x, p.y, p.z)),
        )
    }
    /// The neighbour across `face`.
    #[inline]
    pub fn neighbour(&self, face: Face) -> CellInfo {
        CellInfo {
            block: self.block_at(face.normal()),
            orientation: self.orientation_at(face.normal()),
        }
    }
}

/// Extra quads per cell, emitted in the extractor's walk
/// ([`CulledModelExtractor::extract_with`]). Both hooks run for every
/// cell in visit order, air and excluded blocks included, and write to the
/// extractor's sink, so their quads interleave with the model quads per
/// layer exactly as a mesher that emits everything per cell would.
pub trait CellEmitter {
    /// Before the cell's model quads (marker quads). Returns quads emitted.
    fn before(&mut self, cell: &CellContext<'_>, sink: &mut dyn MeshSink) -> usize {
        let _ = (cell, sink);
        0
    }
    /// After the cell's model quads (liquid faces). Returns quads emitted.
    fn after(&mut self, cell: &CellContext<'_>, sink: &mut dyn MeshSink) -> usize {
        let _ = (cell, sink);
        0
    }
}

/// No extra quads.
impl CellEmitter for () {}

/// Quads emitted by a block.
pub trait ModelSource {
    /// Appends `block`'s quads for `orientation` (already rotated) to `out`.
    fn quads(&self, block: u16, orientation: Orientation, out: &mut Vec<ModelQuad>);
    /// Appends `block`'s quads at world voxel `position`. Override it for
    /// models that depend on position (random variants, offsets, connected
    /// textures); the default ignores the position.
    fn quads_at(
        &self,
        block: u16,
        orientation: Orientation,
        position: IVec3,
        out: &mut Vec<ModelQuad>,
    ) {
        let _ = position;
        self.quads(block, orientation, out);
    }
    /// Appends the quads of the cell `cell` describes, with its neighbours
    /// readable. The extractor calls this one; override it for models that
    /// depend on neighbouring cells. The default calls
    /// [`quads_at`](Self::quads_at).
    fn quads_in(&self, cell: &CellContext<'_>, out: &mut Vec<ModelQuad>) {
        self.quads_at(cell.block, cell.orientation, cell.position, out);
    }
}

/// A well-mixed, deterministic hash of a voxel position and a seed: the
/// same position always gets the same value, neighbours get unrelated ones.
pub fn position_hash(position: IVec3, seed: u64) -> u64 {
    let mut h = seed ^ 0x9e37_79b9_7f4a_7c15;
    for v in [position.x, position.y, position.z] {
        h = (h ^ u64::from(v as u32)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 31;
    }
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 29)
}

/// Position-dependent models over another [`ModelSource`]: weighted random
/// model variants per block (stone that is not all the same) and random
/// offsets (grass and flowers that do not sit on a grid), both chosen by
/// [`position_hash`], so a block keeps its look when its chunk is remeshed.
pub struct VariantModels<'a, M> {
    pub base: M,
    pub library: &'a ModelLibrary,
    pub seed: u64,
    variants: Vec<Vec<(u32, u32)>>,
    jitter: Vec<Vec3>,
}

impl<'a, M: ModelSource> VariantModels<'a, M> {
    pub fn new(base: M, library: &'a ModelLibrary, seed: u64) -> Self {
        Self {
            base,
            library,
            seed,
            variants: Vec::new(),
            jitter: Vec::new(),
        }
    }
    /// `block` picks one of `models` (library ids) by weight.
    pub fn variants(mut self, block: u16, models: &[(u32, u32)]) -> Self {
        let i = usize::from(block);
        if self.variants.len() <= i {
            self.variants.resize(i + 1, Vec::new());
        }
        self.variants[i] = models.iter().filter(|(w, _)| *w > 0).copied().collect();
        self
    }
    /// `block` moves by up to `max` (block units, per axis) from its cell.
    pub fn jitter(mut self, block: u16, max: Vec3) -> Self {
        let i = usize::from(block);
        if self.jitter.len() <= i {
            self.jitter.resize(i + 1, Vec3::ZERO);
        }
        self.jitter[i] = max;
        self
    }
}

impl<M: ModelSource> ModelSource for VariantModels<'_, M> {
    fn quads(&self, block: u16, orientation: Orientation, out: &mut Vec<ModelQuad>) {
        self.base.quads(block, orientation, out);
    }
    fn quads_at(
        &self,
        block: u16,
        orientation: Orientation,
        position: IVec3,
        out: &mut Vec<ModelQuad>,
    ) {
        self.variant(block, orientation, position, out, |out| {
            self.base.quads_at(block, orientation, position, out)
        });
    }
    fn quads_in(&self, cell: &CellContext<'_>, out: &mut Vec<ModelQuad>) {
        self.variant(cell.block, cell.orientation, cell.position, out, |out| {
            self.base.quads_in(cell, out)
        });
    }
}

impl<M: ModelSource> VariantModels<'_, M> {
    /// Picks a variant (or `base`) and applies the jitter.
    fn variant(
        &self,
        block: u16,
        orientation: Orientation,
        position: IVec3,
        out: &mut Vec<ModelQuad>,
        base: impl FnOnce(&mut Vec<ModelQuad>),
    ) {
        let start = out.len();
        let hash = position_hash(position, self.seed);
        let variants = self
            .variants
            .get(usize::from(block))
            .map_or(&[][..], Vec::as_slice);
        let total: u64 = variants.iter().map(|(w, _)| u64::from(*w)).sum();
        let picked = (total > 0)
            .then(|| {
                let mut roll = hash % total;
                variants.iter().find_map(|&(w, model)| {
                    if roll < u64::from(w) {
                        Some(model)
                    } else {
                        roll -= u64::from(w);
                        None
                    }
                })
            })
            .flatten()
            .and_then(|m| self.library.get(m));
        match picked {
            Some(quads) => out.extend(quads.iter().map(|q| q.rotated(orientation))),
            None => base(out),
        }
        let max = self
            .jitter
            .get(usize::from(block))
            .copied()
            .unwrap_or(Vec3::ZERO);
        if max != Vec3::ZERO {
            let unit = |shift: u32| ((hash >> shift) & 0xffff) as f32 / 65535.0 * 2.0 - 1.0;
            let offset = Vec3::new(unit(16), unit(32), unit(48)) * max;
            for q in &mut out[start..] {
                q.positions = q.positions.map(|p| p + offset);
                // Moved quads no longer lie on the cell boundary.
                q.cull = None;
                q.face = q.face.filter(|f| offset[f.axis()] == 0.0);
            }
        }
    }
}

/// Default models: catalog cubes (with per-face materials) or library models.
pub struct CatalogModels<'a> {
    pub catalog: &'a BlockCatalog,
    pub library: &'a ModelLibrary,
}

impl ModelSource for CatalogModels<'_> {
    fn quads(&self, block: u16, orientation: Orientation, out: &mut Vec<ModelQuad>) {
        let Some(def) = self.catalog.get(block) else {
            return;
        };
        if block == AIR {
            return;
        }
        if !def.full_cube && def.model == u32::MAX && def.is_partial() {
            partial_box(def, orientation, out);
            return;
        }
        match self.library.get(def.model) {
            Some(quads) => out.extend(quads.iter().map(|q| q.rotated(orientation))),
            None => {
                for face in Face::ALL {
                    // Material of the local face that ends up facing `face`.
                    let local = orientation.local_face(face);
                    out.push(cube_quad(face, def.materials[local.index()]));
                }
            }
        }
    }
}

/// Box quads of a block that is less than its cell. Out of line, to keep the
/// path of whole cubes tight.
#[cold]
#[inline(never)]
fn partial_box(def: &quasar_voxel::BlockDef, orientation: Orientation, out: &mut Vec<ModelQuad>) {
    for [min, max] in def.all_boxes() {
        out.extend(
            box_quads(Vec3::from(*min), Vec3::from(*max), def.materials)
                .iter()
                .map(|q| q.rotated(orientation)),
        );
    }
}

/// A cell seen by policies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellInfo {
    pub block: u16,
    pub orientation: Orientation,
}

/// Decides whether a quad culled against `face` is hidden by `neighbour`.
pub trait FacePolicy {
    fn hidden(&self, own: CellInfo, neighbour: CellInfo, face: Face) -> bool;
}

/// Whether two sides with the same [`FaceShape::Shape`] still match where
/// they touch, when their blocks are turned differently: a slab and the same
/// slab upside down share a shape, but cover different halves of `face`.
fn same_when_turned(
    own: (&BlockDef, CellInfo),
    neighbour: (&BlockDef, CellInfo),
    face: Face,
) -> bool {
    // The box where it stands, if that is what the shape was made from.
    let turned_box = |(def, cell): (&BlockDef, CellInfo)| {
        let mut boxes = def.all_boxes().iter().filter(|_| def.is_partial());
        let (Some(only), None) = (boxes.next(), boxes.next()) else {
            return None;
        };
        let m = cell.orientation.matrix();
        let [a, b] = only.map(|p| {
            let c = Vec3::from(p) - Vec3::splat(0.5);
            Vec3::from_array(m.map(|r| Vec3::from(r.map(|v| v as f32)).dot(c)))
        });
        Some((a.min(b), a.max(b)))
    };
    if let (Some(a), Some(b)) = (turned_box(own), turned_box(neighbour)) {
        let (ua, va) = tangents(face.axis());
        return [ua, va]
            .into_iter()
            .all(|i| (a.0[i] - b.0[i]).abs() < 1e-4 && (a.1[i] - b.1[i]).abs() < 1e-4);
    }
    // A shape a game numbered itself: only the same way round is safe.
    let axes = |cell: CellInfo, side: Face| {
        // The order `box_face_shape` lists the axes of a side in.
        let (u, v) = match cell.orientation.local_face(side).axis() {
            0 => (IVec3::Y, IVec3::Z),
            1 => (IVec3::X, IVec3::Z),
            _ => (IVec3::Y, IVec3::X),
        };
        [u, v].map(|axis| cell.orientation.rotate(axis))
    };
    axes(own.1, face) == axes(neighbour.1, face.opposite())
}

/// Default face culling from catalog face shapes and layers:
/// opaque full faces hide what they touch; shaped faces of opaque blocks that
/// match as the blocks are turned hide each other; identical non-opaque blocks (glass next to glass)
/// hide their shared face; cutout blocks never hide neighbours.
pub struct CatalogFaces<'a>(pub &'a BlockCatalog);

impl FacePolicy for CatalogFaces<'_> {
    fn hidden(&self, own: CellInfo, neighbour: CellInfo, face: Face) -> bool {
        if neighbour.block == AIR {
            return false;
        }
        let (Some(own_def), Some(n_def)) = (self.0.get(own.block), self.0.get(neighbour.block))
        else {
            return false;
        };
        let own_shape = own_def.faces[own.orientation.local_face(face).index()];
        let n_shape = n_def.faces[neighbour.orientation.local_face(face.opposite()).index()];
        match (n_def.layer, n_shape) {
            (Layer::Opaque, FaceShape::Full) => true,
            (Layer::Opaque, shape) if shape != FaceShape::None && shape == own_shape => {
                own.orientation == neighbour.orientation
                    || same_when_turned((own_def, own), (n_def, neighbour), face)
            }
            (Layer::Cutout, _) => false,
            (_, FaceShape::Full) => own.block == neighbour.block,
            _ => false,
        }
    }
}

/// Inputs of the shading policy for one cell.
pub struct ShadeInput<'a> {
    pub blocks: &'a Snapshot<u16>,
    pub block_light: Option<&'a Snapshot<u8>>,
    pub sky_light: Option<&'a Snapshot<u8>>,
    /// Coloured block light (red, green, blue). When set, fine shading
    /// reads block light from these instead of `block_light`.
    pub colour_light: Option<[&'a Snapshot<u8>; 3]>,
    /// Per block ID: occludes ambient light (AO) and light sampling.
    pub opaque: &'a [bool],
}

impl ShadeInput<'_> {
    #[inline]
    pub fn opaque_at(&self, p: IVec3) -> bool {
        let b = self.blocks.at(p.x, p.y, p.z) as usize;
        self.opaque.get(b).copied().unwrap_or(false)
    }
    /// Block and sky light at a snapshot cell.
    #[inline]
    pub fn light_at(&self, p: IVec3) -> (u8, u8) {
        (
            self.block_light.map_or(0, |s| s.at(p.x, p.y, p.z)),
            self.sky_light.map_or(0, |s| s.at(p.x, p.y, p.z)),
        )
    }
    /// Red, green, blue block light and sky light at a snapshot cell.
    #[inline]
    pub fn light4_at(&self, p: IVec3) -> [f32; 4] {
        let (b, s) = self.light_at(p);
        match self.colour_light {
            Some([r, g, bl]) => [
                f32::from(r.at(p.x, p.y, p.z)),
                f32::from(g.at(p.x, p.y, p.z)),
                f32::from(bl.at(p.x, p.y, p.z)),
                f32::from(s),
            ],
            None => {
                let b = f32::from(b);
                [b, b, b, f32::from(s)]
            }
        }
    }
}

/// One vertex's shading sampled from one layer of cells.
struct CornerSample {
    ao: u8,
    compact: (u8, u8),
    light: [f32; 4],
}

/// Fills a quad's AO, light and triangulation.
pub trait ShadeSource {
    fn shade(&self, input: &ShadeInput<'_>, cell: IVec3, model: &ModelQuad, quad: &mut Quad);
}

/// Default shading: 4-level vertex AO (side, side, corner) with the
/// anisotropy-correcting diagonal flip, and smooth light averaged over the
/// non-opaque cells around each vertex in front of the face.
///
/// With [`fine`](Self::fine), quads also carry [`FineShade`]: smooth light
/// with its fractions, coloured light, and inset faces (slabs, paths) shaded
/// between their own cell and the cell in front by depth. It costs extra
/// time per quad, so it is off by default; turn it on when the vertex format
/// keeps the precision.
#[derive(Clone, Copy, Debug)]
pub struct VertexShade {
    pub ao: bool,
    pub smooth_light: bool,
    pub fine: bool,
}

impl Default for VertexShade {
    fn default() -> Self {
        Self {
            ao: true,
            smooth_light: true,
            fine: false,
        }
    }
}

/// Tangent axes `(u, v)` of a face axis.
pub(crate) fn tangents(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

impl VertexShade {
    /// AO and light of the vertex in direction (`side_u`, `side_v`) in the
    /// layer of cells at `front`.
    fn corner(
        &self,
        input: &ShadeInput<'_>,
        front: IVec3,
        side_u: IVec3,
        side_v: IVec3,
    ) -> CornerSample {
        let s1 = input.opaque_at(front + side_u);
        let s2 = input.opaque_at(front + side_v);
        let c = input.opaque_at(front + side_u + side_v);
        let ao = if !self.ao {
            3
        } else if s1 && s2 {
            0
        } else {
            3 - (u8::from(s1) + u8::from(s2) + u8::from(c))
        };
        if !self.smooth_light {
            return CornerSample {
                ao,
                compact: input.light_at(front),
                light: input.light4_at(front),
            };
        }
        let mut sum = (0u32, 0u32);
        let mut fine = [0f32; 4];
        let mut count = 0u32;
        for (offset, blocked) in [
            (IVec3::ZERO, false),
            (side_u, s1),
            (side_v, s2),
            (side_u + side_v, c || (s1 && s2)),
        ] {
            if !blocked {
                let p = front + offset;
                let (b, s) = input.light_at(p);
                sum.0 += u32::from(b);
                sum.1 += u32::from(s);
                match input.colour_light {
                    Some([r, g, bl]) => {
                        fine[0] += f32::from(r.at(p.x, p.y, p.z));
                        fine[1] += f32::from(g.at(p.x, p.y, p.z));
                        fine[2] += f32::from(bl.at(p.x, p.y, p.z));
                    }
                    None => fine[0] += f32::from(b),
                }
                fine[3] += f32::from(s);
                count += 1;
            }
        }
        let count = count.max(1);
        if input.colour_light.is_none() {
            fine[1] = fine[0];
            fine[2] = fine[0];
        }
        CornerSample {
            ao,
            compact: ((sum.0 / count) as u8, (sum.1 / count) as u8),
            light: fine.map(|f| f / count as f32),
        }
    }
}

impl VertexShade {
    /// The compact-only path (no [`FineShade`]): the fast default.
    fn shade_compact(
        &self,
        input: &ShadeInput<'_>,
        cell: IVec3,
        model: &ModelQuad,
        quad: &mut Quad,
    ) {
        let Some(face) = model.face.filter(|_| model.shade) else {
            let (b, s) = input.light_at(cell);
            quad.light = [b | (s << 4); 4];
            quad.ao = [3; 4];
            return;
        };
        let n = face.normal();
        // Quads flush with the cell boundary sample the neighbour layer;
        // inset quads sample their own cell.
        let flush = model.positions.iter().all(|p| {
            let c = p[face.axis()];
            if face.is_positive() {
                c >= 0.999
            } else {
                c <= 0.001
            }
        });
        let front = if flush { cell + n } else { cell };
        let (ua, va) = tangents(face.axis());
        for (corner, p) in model.positions.iter().enumerate() {
            let du = if p[ua] >= 0.5 { 1 } else { -1 };
            let dv = if p[va] >= 0.5 { 1 } else { -1 };
            let mut side_u = IVec3::ZERO;
            side_u[ua] = du;
            let mut side_v = IVec3::ZERO;
            side_v[va] = dv;
            let s1 = input.opaque_at(front + side_u);
            let s2 = input.opaque_at(front + side_v);
            let c = input.opaque_at(front + side_u + side_v);
            quad.ao[corner] = if !self.ao {
                3
            } else if s1 && s2 {
                0
            } else {
                3 - (u8::from(s1) + u8::from(s2) + u8::from(c))
            };
            let (b, s) = if self.smooth_light {
                let mut sum = (0u32, 0u32);
                let mut count = 0u32;
                for (offset, blocked) in [
                    (IVec3::ZERO, false),
                    (side_u, s1),
                    (side_v, s2),
                    (side_u + side_v, c || (s1 && s2)),
                ] {
                    if !blocked {
                        let (b, s) = input.light_at(front + offset);
                        sum.0 += u32::from(b);
                        sum.1 += u32::from(s);
                        count += 1;
                    }
                }
                ((sum.0 / count.max(1)) as u8, (sum.1 / count.max(1)) as u8)
            } else {
                input.light_at(front)
            };
            quad.light[corner] = (b & 15) | ((s & 15) << 4);
        }
        quad.flipped = u16::from(quad.ao[0]) + u16::from(quad.ao[2])
            < u16::from(quad.ao[1]) + u16::from(quad.ao[3]);
    }
}

impl ShadeSource for VertexShade {
    fn shade(&self, input: &ShadeInput<'_>, cell: IVec3, model: &ModelQuad, quad: &mut Quad) {
        if !self.fine {
            self.shade_compact(input, cell, model, quad);
            return;
        }
        let Some(face) = model.face.filter(|_| model.shade) else {
            let (b, s) = input.light_at(cell);
            quad.light = [b | (s << 4); 4];
            quad.ao = [3; 4];
            if input.colour_light.is_some() {
                quad.fine = Some(FineShade {
                    ao: [1.0; 4],
                    light: [input.light4_at(cell); 4],
                });
            }
            return;
        };
        let n = face.normal();
        // How far the quad sits inside the cell from its boundary face
        // (0 = flush with the boundary).
        let depth = model
            .positions
            .iter()
            .map(|p| {
                let c = p[face.axis()];
                if face.is_positive() { 1.0 - c } else { c }
            })
            .fold(0f32, f32::max)
            .clamp(0.0, 1.0);
        // Compact values: quads flush with the cell boundary sample the
        // neighbour layer; inset quads sample their own cell.
        let flush = depth <= 0.001;
        let front = if flush { cell + n } else { cell };
        let (ua, va) = tangents(face.axis());
        let mut fine = FineShade::default();
        let mut exact = true;
        for (corner, p) in model.positions.iter().enumerate() {
            let du = if p[ua] >= 0.5 { 1 } else { -1 };
            let dv = if p[va] >= 0.5 { 1 } else { -1 };
            let mut side_u = IVec3::ZERO;
            side_u[ua] = du;
            let mut side_v = IVec3::ZERO;
            side_v[va] = dv;
            let own = self.corner(input, front, side_u, side_v);
            quad.ao[corner] = own.ao;
            let (b, s) = own.compact;
            quad.light[corner] = (b & 15) | ((s & 15) << 4);
            // Fine values: inset quads blend the neighbour layer and their
            // own by depth, so a slab's top is shaded between the two.
            let (ao, light) = if flush {
                (f32::from(own.ao) / 3.0, own.light)
            } else {
                let out = self.corner(input, cell + n, side_u, side_v);
                let t = depth;
                let lerp = |a: f32, b: f32| a * (1.0 - t) + b * t;
                (
                    lerp(f32::from(out.ao) / 3.0, f32::from(own.ao) / 3.0),
                    std::array::from_fn(|i| lerp(out.light[i], own.light[i])),
                )
            };
            let compact = FineShade::from_compact([own.ao; 4], [quad.light[corner]; 4]);
            exact &= ao == compact.ao[0] && light == compact.light[0];
            fine.ao[corner] = ao;
            fine.light[corner] = light;
        }
        quad.fine = (!exact).then_some(fine);
        quad.flipped = u16::from(quad.ao[0]) + u16::from(quad.ao[2])
            < u16::from(quad.ao[1]) + u16::from(quad.ao[3]);
    }
}

/// Picks the render layer of each quad.
pub trait LayerRouter {
    fn layer(&self, block: u16, quad: &ModelQuad) -> Layer;
}

/// Layers from catalog definitions.
pub struct CatalogLayers<'a>(pub &'a BlockCatalog);

impl LayerRouter for CatalogLayers<'_> {
    fn layer(&self, block: u16, _quad: &ModelQuad) -> Layer {
        self.0.get(block).map_or(Layer::Opaque, |d| d.layer)
    }
}

/// Cell visit order: axes from slowest to fastest. Default `Y, Z, X`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IterationOrder(pub [usize; 3]);

impl Default for IterationOrder {
    fn default() -> Self {
        Self([1, 2, 0])
    }
}

/// Snapshots read by the extractor (all with the same padding, ≥ 1).
#[derive(Clone, Copy)]
pub struct CulledInput<'a> {
    pub blocks: &'a Snapshot<u16>,
    pub orientation: Option<&'a Snapshot<u8>>,
    pub block_light: Option<&'a Snapshot<u8>>,
    pub sky_light: Option<&'a Snapshot<u8>>,
    /// Coloured block light (see [`ShadeInput::colour_light`]).
    pub colour_light: Option<[&'a Snapshot<u8>; 3]>,
    /// Per block ID: occludes AO/light (see [`ShadeInput::opaque`]).
    pub opaque: &'a [bool],
}

/// Counts from one extraction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtractStats {
    pub quads: usize,
    pub culled: usize,
    pub cells: usize,
}

/// Opacity table from a catalog (index = block ID).
pub fn opaque_table(catalog: &BlockCatalog) -> Vec<bool> {
    catalog.defs().iter().map(|d| d.opaque).collect()
}

/// Per-block model extractor. Reusable; keeps scratch between calls.
#[derive(Debug, Default)]
pub struct CulledModelExtractor {
    pub order: IterationOrder,
    scratch: Vec<ModelQuad>,
}

impl CulledModelExtractor {
    pub fn new(order: IterationOrder) -> Self {
        Self {
            order,
            scratch: Vec::new(),
        }
    }

    /// Extracts every cell for which `include(block)` holds.
    #[allow(clippy::too_many_arguments)]
    pub fn extract<M: ModelSource, F: FacePolicy, S: ShadeSource, R: LayerRouter>(
        &mut self,
        input: CulledInput<'_>,
        models: &M,
        faces: &F,
        shade: &S,
        layers: &R,
        include: impl Fn(u16) -> bool,
        sink: &mut dyn MeshSink,
    ) -> ExtractStats {
        self.extract_with(input, models, faces, shade, layers, include, &mut (), sink)
    }

    /// Like [`extract`](Self::extract), with `emitter` called for every
    /// cell in the same walk, before and after its model quads
    /// ([`CellEmitter`]). Its quads count in the returned stats.
    #[allow(clippy::too_many_arguments)]
    pub fn extract_with<M: ModelSource, F: FacePolicy, S: ShadeSource, R: LayerRouter>(
        &mut self,
        input: CulledInput<'_>,
        models: &M,
        faces: &F,
        shade: &S,
        layers: &R,
        include: impl Fn(u16) -> bool,
        emitter: &mut dyn CellEmitter,
        sink: &mut dyn MeshSink,
    ) -> ExtractStats {
        let pad = input.blocks.pad() as i32;
        assert!(pad >= 1, "culled extraction needs a padded snapshot");
        let n = input.blocks.edge() as i32 - 2 * pad;
        let shade_input = ShadeInput {
            blocks: input.blocks,
            block_light: input.block_light,
            sky_light: input.sky_light,
            colour_light: input.colour_light,
            opaque: input.opaque,
        };
        let origin = input.blocks.coord() * n;
        let mut stats = ExtractStats::default();
        let [slow, mid, fast] = self.order.0;
        let orientation_at =
            |p: IVec3| Orientation(input.orientation.map_or(0, |s| s.at(p.x, p.y, p.z)));
        for a in 0..n {
            for b in 0..n {
                for c in 0..n {
                    let mut cell = IVec3::ZERO;
                    cell[slow] = a;
                    cell[mid] = b;
                    cell[fast] = c;
                    let block = input.blocks.at(cell.x, cell.y, cell.z);
                    let context = CellContext {
                        block,
                        orientation: orientation_at(cell),
                        position: origin + cell,
                        local: cell,
                        input: &input,
                    };
                    stats.quads += emitter.before(&context, sink);
                    if block == AIR || !include(block) {
                        stats.quads += emitter.after(&context, sink);
                        continue;
                    }
                    stats.cells += 1;
                    let own = CellInfo {
                        block,
                        orientation: context.orientation,
                    };
                    self.scratch.clear();
                    models.quads_in(&context, &mut self.scratch);
                    for model in &self.scratch {
                        if let Some(face) = model.cull {
                            let np = cell + face.normal();
                            let neighbour = CellInfo {
                                block: input.blocks.at(np.x, np.y, np.z),
                                orientation: orientation_at(np),
                            };
                            if faces.hidden(own, neighbour, face) {
                                stats.culled += 1;
                                continue;
                            }
                        }
                        let offset = cell.as_vec3();
                        let mut quad = Quad {
                            positions: model.positions.map(|p| p + offset),
                            normal: model.normal(),
                            face: model.face,
                            uv: model.uv,
                            material: model.material,
                            ao: [3; 4],
                            light: [0; 4],
                            tint: model.tint,
                            colors: model.colors,
                            user: model.user,
                            flipped: false,
                            size: [1, 1],
                            fine: None,
                        };
                        shade.shade(&shade_input, cell, model, &mut quad);
                        sink.quad(layers.layer(block, model), &quad);
                        stats.quads += 1;
                    }
                    stats.quads += emitter.after(&context, sink);
                }
            }
        }
        stats
    }
}
