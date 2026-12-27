//! Block definitions for block worlds and block grids.
//!
//! A [`BlockCatalog`] describes blocks referenced by a block channel: their
//! (possibly multi-cell) footprint, per-face shapes for culling, mount points
//! for attachment and connectivity, and render data for extractors. Blocks are
//! placed in one of the 24 [`Orientation`]s. Placement and removal produce
//! ordinary [`EditBatch`] operations, so they replicate and replay like any
//! other edit.
use crate::chunk::ChannelId;
use crate::edit::EditBatch;
use crate::layout::{ChunkLayout, Face};
use crate::orient::Orientation;
use crate::volume::Volume;
use quasar_math::{IVec3, Vec3};

/// Block ID 0 is always empty space.
pub const AIR: u16 = 0;

/// Shape of one block face for culling. `Full` hides the neighbour's face
/// when both touch; `Shape(n)` faces only hide `Shape(n)` faces they touch.
/// Games number their own shapes below 2^29; [`box_face_shape`] uses the
/// numbers from there on.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FaceShape {
    #[default]
    None,
    Full,
    Shape(u32),
}

/// Render layer of a block's geometry.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Layer {
    #[default]
    Opaque,
    /// Alpha-tested (leaves, grates).
    Cutout,
    /// Blended and sorted (glass, water).
    Translucent,
    /// Game-defined layer.
    Custom(u8),
}

/// One block type.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BlockDef {
    pub name: String,
    /// Occupied cells relative to the anchor (always includes the origin).
    pub footprint: Vec<IVec3>,
    /// Face shapes of each of the block's cells in local orientation, indexed
    /// by [`Face`]. All cells of a larger block have the same ones.
    pub faces: [FaceShape; 6],
    /// Faces (bit per [`Face`]) other blocks may attach to.
    pub mounts: u8,
    /// Whether the block fully blocks light and visibility.
    pub opaque: bool,
    /// Whether every cell is a full unit cube (enables greedy meshing).
    pub full_cube: bool,
    pub layer: Layer,
    /// Model ID for model-based extractors (`u32::MAX` = cube faces).
    pub model: u32,
    /// Material per local face for cube extractors.
    pub materials: [u32; 6],
    /// Light emitted (0..=15).
    pub emission: u8,
    pub collision: bool,
    /// Occupied box of a single-cell block in local block space
    /// (`min`, `max`, each `0..=1`). The unit box is a full cell; anything
    /// smaller (slabs, cut-away walls) is meshed as that box by the default
    /// model source and culls by its derived face shapes.
    #[cfg_attr(feature = "serde", serde(default = "unit_bounds"))]
    pub bounds: [[f32; 3]; 2],
    /// The boxes of a block that is more than one, such as a stair or a
    /// fence ([`with_boxes`](BlockDef::with_boxes)). `bounds` goes around all
    /// of them. Empty for any other block.
    #[cfg_attr(feature = "serde", serde(default))]
    pub boxes: Vec<[[f32; 3]; 2]>,
    /// Where it is solid, if that is not where it looks to be
    /// ([`with_solid_boxes`](BlockDef::with_solid_boxes)). Empty for any
    /// other block.
    #[cfg_attr(feature = "serde", serde(default))]
    pub solid: Vec<[[f32; 3]; 2]>,
    /// How heavy it is for its size, in games where blocks have weight. The
    /// default is 1. What doesn't collide weighs nothing, unless it has a
    /// [`mass`](Self::mass).
    #[cfg_attr(feature = "serde", serde(default = "unit_density"))]
    pub density: f32,
    /// What it weighs in each of its cells, if the cells have a size of 1,
    /// whatever its shape and also if nothing collides with it. `None` goes
    /// by its `density` and how much of the cell is solid.
    #[cfg_attr(feature = "serde", serde(default))]
    pub mass: Option<f32>,
    /// How much it holds back what slides or drives on it: 0 is as slippery
    /// as can be, ice is about 0.03. `None` is like the rest of the ground,
    /// 0.5.
    #[cfg_attr(feature = "serde", serde(default))]
    pub friction: Option<f32>,
}

#[cfg(feature = "serde")]
fn unit_density() -> f32 {
    1.0
}

/// All bits of `BlockDef::mounts`.
const ALL_FACES: u8 = 0x3f;

/// The full cell, `[0, 0, 0]..[1, 1, 1]`.
pub const UNIT_BOUNDS: [[f32; 3]; 2] = [[0.; 3], [1.; 3]];

#[cfg(feature = "serde")]
fn unit_bounds() -> [[f32; 3]; 2] {
    UNIT_BOUNDS
}

/// Face shape of a box face: `Full` when it covers the whole cell face,
/// `Shape(id)` for a partial face on the cell boundary (equal partial
/// rectangles share an id, so two equal walls cull each other) and `None`
/// for faces inside the cell, which never hide or get hidden.
pub fn box_face_shape(min: [f32; 3], max: [f32; 3], face: Face) -> FaceShape {
    let axis = face.axis();
    let on_boundary = if face.is_positive() {
        max[axis] >= 1.
    } else {
        min[axis] <= 0.
    };
    if !on_boundary {
        return FaceShape::None;
    }
    // Side faces list the vertical extent first, so the X and Z sides of a
    // wall share an id and rotated walls still cull each other.
    let (u, v) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (1, 0),
    };
    if min[u] <= 0. && min[v] <= 0. && max[u] >= 1. && max[v] >= 1. {
        return FaceShape::Full;
    }
    // The edges in 64ths, 7 bits each, and whether it is a top or bottom.
    let q = |x: f32| (x.clamp(0., 1.) * 64.).round() as u32;
    let edges = [min[u], min[v], max[u], max[v]];
    let packed = edges
        .iter()
        .fold(u32::from(axis == 1), |id, edge| id << 7 | q(*edge));
    FaceShape::Shape(1 << 29 | packed)
}

/// Whether `boxes` together cover the whole side of the cell at `face`.
fn cover_side(boxes: &[[[f32; 3]; 2]], face: Face) -> bool {
    let axis = face.axis();
    let at_side = |[min, max]: &&[[f32; 3]; 2]| match face.is_positive() {
        true => max[axis] >= 1.,
        false => min[axis] <= 0.,
    };
    let there: Vec<_> = boxes.iter().filter(at_side).collect();
    let across = [(axis + 1) % 3, (axis + 2) % 3];
    // Between two edges next to each other, all is covered or nothing is.
    let middles = across.map(|a| {
        let mut edges = vec![0., 1.];
        edges.extend(there.iter().flat_map(|b| [b[0][a], b[1][a]]));
        edges.sort_by(f32::total_cmp);
        edges.dedup();
        let pairs = edges.windows(2).map(|e| (e[0] + e[1]) / 2.);
        pairs.collect::<Vec<f32>>()
    });
    let [us, vs] = middles;
    let mut spots = us.iter().flat_map(|u| vs.iter().map(move |v| [*u, *v]));
    spots.all(|spot| {
        let holds = |b: &&[[f32; 3]; 2]| {
            (0..2).all(|i| b[0][across[i]] < spot[i] && spot[i] < b[1][across[i]])
        };
        there.iter().any(holds)
    })
}

impl BlockDef {
    /// A solid unit cube with the same material on every face.
    pub fn cube(name: &str, material: u32) -> Self {
        Self {
            name: name.to_owned(),
            footprint: vec![IVec3::ZERO],
            faces: [FaceShape::Full; 6],
            mounts: ALL_FACES,
            opaque: true,
            full_cube: true,
            layer: Layer::Opaque,
            model: u32::MAX,
            materials: [material; 6],
            emission: 0,
            collision: true,
            bounds: UNIT_BOUNDS,
            boxes: Vec::new(),
            solid: Vec::new(),
            density: 1.0,
            mass: None,
            friction: None,
        }
    }
    /// A solid box inside one cell (slab, cut-away wall, pedestal); see
    /// [`Self::with_bounds`].
    pub fn partial(name: &str, material: u32, min: [f32; 3], max: [f32; 3]) -> Self {
        Self::cube(name, material).with_bounds(min, max)
    }
    /// A cell-wide block `height` tall (0..=1), for example a 0.6-high wall
    /// a top-down camera sees over.
    pub fn with_height(self, height: f32) -> Self {
        self.with_bounds([0.; 3], [1., height, 1.])
    }
    /// Shrinks the block to the box `min..max` (local block space). Face
    /// shapes are derived from the box ([`box_face_shape`]); a box smaller
    /// than the cell is no longer a full cube and no longer opaque.
    pub fn with_bounds(mut self, min: [f32; 3], max: [f32; 3]) -> Self {
        let min = min.map(|v| v.clamp(0., 1.));
        let max: [f32; 3] = std::array::from_fn(|a| max[a].clamp(min[a], 1.));
        self.bounds = [min, max];
        self.boxes = Vec::new();
        self.faces = Face::ALL.map(|face| box_face_shape(min, max, face));
        self.full_cube = self.bounds == UNIT_BOUNDS && self.footprint.len() == 1;
        self.with_opacity()
    }
    /// Makes the block of several boxes (local block space): stairs, fences.
    /// Things collide with each of them, and without a
    /// [model](Self::with_model) it looks like them.
    pub fn with_boxes(self, boxes: impl IntoIterator<Item = [[f32; 3]; 2]>) -> Self {
        let boxes = boxes.into_iter().map(|[min, max]| {
            let min = min.map(|v| v.clamp(0., 1.));
            [min, std::array::from_fn(|a| max[a].clamp(min[a], 1.))]
        });
        let boxes: Vec<[[f32; 3]; 2]> = boxes.collect();
        let around = boxes.iter().copied().reduce(|[a, b], [min, max]| {
            [
                std::array::from_fn(|i| min[i].min(a[i])),
                std::array::from_fn(|i| max[i].max(b[i])),
            ]
        });
        let Some([min, max]) = around else {
            return self;
        };
        let mut def = self.with_bounds(min, max);
        if boxes.len() > 1 {
            // Only a side that is covered all over hides what is next to it.
            def.faces = Face::ALL.map(|face| match cover_side(&boxes, face) {
                true => FaceShape::Full,
                false => FaceShape::None,
            });
            def.boxes = boxes;
            def.full_cube = false;
        }
        def.with_opacity()
    }
    /// Makes the block solid in other places than it looks: a fence that is
    /// too high to jump over, or a model with a simple shape. The boxes may
    /// reach up into the cell above, to a height of 2.
    pub fn with_solid_boxes(mut self, boxes: impl IntoIterator<Item = [[f32; 3]; 2]>) -> Self {
        let most = [1., 2., 1.];
        let boxes = boxes.into_iter().map(|[min, max]| {
            let min: [f32; 3] = std::array::from_fn(|a| min[a].clamp(0., most[a]));
            [min, std::array::from_fn(|a| max[a].clamp(min[a], most[a]))]
        });
        self.solid = boxes.collect();
        self
    }
    /// The boxes the block takes up in its cell, one or more (local block
    /// space).
    pub fn all_boxes(&self) -> &[[[f32; 3]; 2]] {
        match self.boxes.is_empty() {
            true => std::slice::from_ref(&self.bounds),
            false => &self.boxes,
        }
    }
    /// The boxes where a turned block is solid, whether or not it
    /// [collides](Self::collision) at all.
    pub fn solid_boxes(&self, turn: Orientation) -> impl Iterator<Item = [Vec3; 2]> + '_ {
        let matrix = turn.matrix();
        let boxes = match self.solid.is_empty() {
            true => self.all_boxes(),
            false => &self.solid,
        };
        boxes.iter().map(move |b| {
            let [min, max] = b.map(Vec3::from_array);
            if turn == Orientation::IDENTITY {
                return [min, max];
            }
            let turned = |v: Vec3| {
                let v = v - 0.5;
                let v = Vec3::from_array(matrix.map(|row| IVec3::from(row).as_vec3().dot(v)));
                // Only upwards may it leave its cell.
                (v + 0.5).clamp(Vec3::ZERO, Vec3::new(1.0, 2.0, 1.0))
            };
            let (a, b) = (turned(min), turned(max));
            [a.min(b), a.max(b)]
        })
    }
    /// How dense what it weighs is: its solid boxes, or its whole cell if
    /// nothing collides with it. That is its [`density`](Self::density), or
    /// what gives it its [`mass`](Self::mass).
    pub fn solid_density(&self) -> f32 {
        let Some(mass) = self.mass else {
            return if self.collision { self.density } else { 0.0 };
        };
        if !self.collision {
            return mass;
        }
        let size = |[a, b]: [Vec3; 2]| (b - a).max(Vec3::ZERO).element_product();
        let volume: f32 = self.solid_boxes(Orientation::IDENTITY).map(size).sum();
        if volume > 0.0 { mass / volume } else { 0.0 }
    }
    /// Whether it is solid in its whole cell and nowhere else.
    pub fn is_solid_cube(&self) -> bool {
        self.solid.is_empty() && !self.is_partial()
    }
    /// Whether the block occupies less than its whole cell.
    pub fn is_partial(&self) -> bool {
        self.bounds != UNIT_BOUNDS || !self.boxes.is_empty()
    }
    /// The empty block.
    pub fn air() -> Self {
        Self {
            name: "air".into(),
            footprint: vec![IVec3::ZERO],
            faces: [FaceShape::None; 6],
            mounts: 0,
            opaque: false,
            full_cube: false,
            layer: Layer::Opaque,
            model: u32::MAX,
            materials: [0; 6],
            emission: 0,
            collision: false,
            bounds: UNIT_BOUNDS,
            boxes: Vec::new(),
            solid: Vec::new(),
            density: 1.0,
            mass: None,
            friction: None,
        }
    }
    pub fn with_layer(mut self, layer: Layer) -> Self {
        self.layer = layer;
        self.with_opacity()
    }
    /// A block is opaque when it is in the opaque layer and fills all of its
    /// cells.
    fn with_opacity(mut self) -> Self {
        self.opaque =
            self.layer == Layer::Opaque && !self.is_partial() && self.faces == [FaceShape::Full; 6];
        self
    }
    pub fn with_footprint(mut self, footprint: Vec<IVec3>) -> Self {
        self.footprint = footprint;
        self.full_cube = false;
        self
    }
    pub fn with_faces(mut self, faces: [FaceShape; 6]) -> Self {
        self.faces = faces;
        self.full_cube = faces.iter().all(|f| *f == FaceShape::Full) && self.footprint.len() == 1;
        self.with_opacity()
    }
    pub fn with_materials(mut self, materials: [u32; 6]) -> Self {
        self.materials = materials;
        self
    }
    pub fn with_emission(mut self, emission: u8) -> Self {
        self.emission = emission.min(15);
        self
    }
    pub fn with_density(mut self, density: f32) -> Self {
        self.density = density;
        self
    }
    pub fn with_mass(mut self, mass: f32) -> Self {
        self.mass = Some(mass);
        self
    }
    pub fn with_friction(mut self, friction: f32) -> Self {
        self.friction = Some(friction);
        self
    }
    pub fn with_model(mut self, model: u32) -> Self {
        self.model = model;
        self
    }
    pub fn with_mounts(mut self, mounts: u8) -> Self {
        self.mounts = mounts;
        self
    }
}

/// Channels a catalog reads and writes.
#[derive(Clone, Copy, Debug)]
pub struct BlockChannels {
    pub block: ChannelId<u16>,
    pub orientation: ChannelId<u8>,
    /// Non-anchor cells of multi-cell blocks store an encoded offset to their
    /// anchor here; 0 for anchors and single-cell blocks. Use a sparse channel.
    pub part: ChannelId<u32>,
}

/// Why a placement failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaceError {
    UnknownBlock,
    InvalidOrientation,
    /// A footprint cell is already occupied.
    Occupied(IVec3),
}

const PART_FLAG: u32 = 1 << 30;

fn encode_part(offset: IVec3) -> u32 {
    let e = |v: i32| (v + 512) as u32 & 1023;
    PART_FLAG | e(offset.x) | (e(offset.y) << 10) | (e(offset.z) << 20)
}

fn decode_part(raw: u32) -> Option<IVec3> {
    (raw & PART_FLAG != 0).then(|| {
        let d = |shift: u32| ((raw >> shift) & 1023) as i32 - 512;
        IVec3::new(d(0), d(10), d(20))
    })
}

/// Block definitions indexed by block ID.
#[derive(Clone, Debug)]
pub struct BlockCatalog {
    defs: Vec<BlockDef>,
}

impl Default for BlockCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockCatalog {
    /// A catalog containing only [`AIR`].
    pub fn new() -> Self {
        Self {
            defs: vec![BlockDef::air()],
        }
    }
    /// Adds a block and returns its ID.
    pub fn add(&mut self, def: BlockDef) -> u16 {
        assert!(
            def.footprint.contains(&IVec3::ZERO),
            "footprints include the anchor"
        );
        assert!(
            def.footprint.iter().all(|c| c.abs().max_element() < 512),
            "footprint offsets must be within ±511"
        );
        let id = u16::try_from(self.defs.len()).expect("at most 65,535 blocks");
        self.defs.push(def);
        id
    }
    pub fn get(&self, id: u16) -> Option<&BlockDef> {
        self.defs.get(id as usize)
    }
    pub fn len(&self) -> usize {
        self.defs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.defs.len() <= 1
    }
    pub fn find(&self, name: &str) -> Option<u16> {
        self.defs
            .iter()
            .position(|d| d.name == name)
            .map(|i| i as u16)
    }
    pub fn defs(&self) -> &[BlockDef] {
        &self.defs
    }
    /// World cells covered by block `id` anchored at `anchor`.
    pub fn footprint(&self, id: u16, orientation: Orientation, anchor: IVec3) -> Vec<IVec3> {
        self.get(id)
            .map(|def| {
                def.footprint
                    .iter()
                    .map(|offset| anchor + orientation.rotate(*offset))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// The anchor cell of whatever block occupies `cell` (itself for
    /// single-cell blocks), or `None` for air.
    pub fn anchor_of<L: ChunkLayout>(
        &self,
        volume: &Volume<L>,
        ch: BlockChannels,
        cell: IVec3,
    ) -> Option<IVec3> {
        if volume.get(ch.block, cell) == AIR {
            return None;
        }
        Some(match decode_part(volume.get(ch.part, cell)) {
            Some(offset) => cell + offset,
            None => cell,
        })
    }
    /// Whether block `id` fits at `anchor` (every footprint cell is air).
    pub fn check_place<L: ChunkLayout>(
        &self,
        volume: &Volume<L>,
        ch: BlockChannels,
        id: u16,
        orientation: Orientation,
        anchor: IVec3,
    ) -> Result<Vec<IVec3>, PlaceError> {
        if id == AIR || self.get(id).is_none() {
            return Err(PlaceError::UnknownBlock);
        }
        if !orientation.is_valid() {
            return Err(PlaceError::InvalidOrientation);
        }
        let cells = self.footprint(id, orientation, anchor);
        if let Some(cell) = cells.iter().find(|c| volume.get(ch.block, **c) != AIR) {
            return Err(PlaceError::Occupied(*cell));
        }
        Ok(cells)
    }
    /// Appends the edits that place block `id`.
    pub fn place<L: ChunkLayout>(
        &self,
        batch: &mut EditBatch,
        volume: &Volume<L>,
        ch: BlockChannels,
        id: u16,
        orientation: Orientation,
        anchor: IVec3,
    ) -> Result<(), PlaceError> {
        self.check_place(volume, ch, id, orientation, anchor)?;
        self.put(batch, ch, id, orientation, anchor);
        Ok(())
    }
    /// Writes block `id` anchored at `anchor` over whatever is there. See
    /// [`place`](Self::place) for one that looks first.
    pub fn put(
        &self,
        batch: &mut EditBatch,
        ch: BlockChannels,
        id: u16,
        orientation: Orientation,
        anchor: IVec3,
    ) {
        for cell in self.footprint(id, orientation, anchor) {
            batch.set(ch.block, cell, id);
            batch.set(ch.orientation, cell, orientation.0);
            let part = if cell == anchor {
                0
            } else {
                encode_part(anchor - cell)
            };
            batch.set(ch.part, cell, part);
        }
    }
    /// Appends the edits that remove the block occupying `cell` (all its
    /// footprint cells). Returns the removed block's anchor.
    pub fn remove<L: ChunkLayout>(
        &self,
        batch: &mut EditBatch,
        volume: &Volume<L>,
        ch: BlockChannels,
        cell: IVec3,
    ) -> Option<IVec3> {
        let anchor = self.anchor_of(volume, ch, cell)?;
        let id = volume.get(ch.block, anchor);
        let orientation = Orientation(volume.get(ch.orientation, anchor));
        for c in self.footprint(id, orientation, anchor) {
            batch.set(ch.block, c, AIR);
            batch.set(ch.orientation, c, 0);
            batch.set(ch.part, c, 0);
        }
        Some(anchor)
    }
    /// Shape of the face of `cell`'s block that faces world direction
    /// `face`.
    pub fn face_shape<L: ChunkLayout>(
        &self,
        volume: &Volume<L>,
        ch: BlockChannels,
        cell: IVec3,
        face: Face,
    ) -> FaceShape {
        let id = volume.get(ch.block, cell);
        let Some(def) = self.get(id) else {
            return FaceShape::None;
        };
        if id == AIR {
            return FaceShape::None;
        }
        let orientation = Orientation(volume.get(ch.orientation, cell));
        let local = orientation.local_face(face);
        def.faces[local.index()]
    }
    /// Whether `cell`'s block offers a mount on world face `face`.
    pub fn mounts<L: ChunkLayout>(
        &self,
        volume: &Volume<L>,
        ch: BlockChannels,
        cell: IVec3,
        face: Face,
    ) -> bool {
        let id = volume.get(ch.block, cell);
        let Some(def) = self.get(id) else {
            return false;
        };
        let orientation = Orientation(volume.get(ch.orientation, cell));
        def.mounts & orientation.local_face(face).bit() != 0
    }
    /// Whether two face-adjacent cells are structurally connected: parts of
    /// one block, or both mount on the shared face.
    pub fn connected<L: ChunkLayout>(
        &self,
        volume: &Volume<L>,
        ch: BlockChannels,
        a: IVec3,
        face: Face,
    ) -> bool {
        let b = a + face.normal();
        let holds = |cell| {
            let id = volume.get(ch.block, cell);
            id != AIR
                && self
                    .get(id)
                    .is_some_and(|def| def.mounts & ALL_FACES == ALL_FACES)
        };
        if holds(a) && holds(b) {
            return true;
        }
        let (Some(anchor_a), Some(anchor_b)) =
            (self.anchor_of(volume, ch, a), self.anchor_of(volume, ch, b))
        else {
            return false;
        };
        anchor_a == anchor_b
            || (self.mounts(volume, ch, a, face) && self.mounts(volume, ch, b, face.opposite()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Schema;
    use crate::edit::EditOptions;
    use crate::layout::Cube16;
    use crate::storage::StorageKind;

    pub(crate) fn grid() -> (Volume<Cube16>, BlockChannels) {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, AIR);
        let orientation = schema.channel("orientation", StorageKind::Paletted, 0u8);
        let part = schema.channel("part", StorageKind::Sparse, 0u32);
        (
            Volume::new(schema),
            BlockChannels {
                block,
                orientation,
                part,
            },
        )
    }

    #[test]
    fn multi_cell_blocks_place_rotate_and_remove_as_a_unit() {
        let (mut volume, ch) = grid();
        let mut catalog = BlockCatalog::new();
        let armor = catalog.add(BlockDef::cube("armor", 1));
        let long = catalog.add(BlockDef::cube("thruster", 2).with_footprint(vec![
            IVec3::ZERO,
            IVec3::Z,
            IVec3::Z * 2,
        ]));
        let mut batch = EditBatch::new();
        catalog
            .place(
                &mut batch,
                &volume,
                ch,
                armor,
                Orientation::IDENTITY,
                IVec3::ZERO,
            )
            .unwrap();
        let turn = Orientation::from_up_forward(Face::PosY, Face::PosX).unwrap();
        catalog
            .place(&mut batch, &volume, ch, long, turn, IVec3::new(1, 0, 0))
            .unwrap();
        volume.apply(&batch, EditOptions::default());
        for x in 1..=3 {
            assert_eq!(
                volume.get(ch.block, IVec3::new(x, 0, 0)),
                long,
                "rotated footprint along +X"
            );
            assert_eq!(
                catalog.anchor_of(&volume, ch, IVec3::new(x, 0, 0)),
                Some(IVec3::new(1, 0, 0))
            );
        }
        assert_eq!(
            catalog.check_place(
                &volume,
                ch,
                armor,
                Orientation::IDENTITY,
                IVec3::new(2, 0, 0)
            ),
            Err(PlaceError::Occupied(IVec3::new(2, 0, 0)))
        );
        assert!(catalog.connected(&volume, ch, IVec3::ZERO, Face::PosX));
        assert!(
            catalog.connected(&volume, ch, IVec3::new(2, 0, 0), Face::PosX),
            "same block"
        );
        let mut removal = EditBatch::new();
        assert_eq!(
            catalog.remove(&mut removal, &volume, ch, IVec3::new(3, 0, 0)),
            Some(IVec3::new(1, 0, 0))
        );
        volume.apply(&removal, EditOptions::default());
        assert!((1..=3).all(|x| volume.get(ch.block, IVec3::new(x, 0, 0)) == AIR));
        assert_eq!(volume.get(ch.block, IVec3::ZERO), armor);
        assert_eq!(
            catalog.check_place(&volume, ch, 99, Orientation::IDENTITY, IVec3::ZERO),
            Err(PlaceError::UnknownBlock)
        );
    }

    #[test]
    fn only_equal_rectangles_share_a_face_shape() {
        let mut seen = std::collections::HashMap::new();
        for i in 0..8u32.pow(4) {
            let edge = |n: u32| (i / 8u32.pow(n) % 8) as f32 / 8.0;
            let (y0, z0, y1, z1) = (edge(0), edge(1), edge(2) + 0.125, edge(3) + 0.125);
            if y0 >= y1 || z0 >= z1 {
                continue;
            }
            for (min, max, face) in [
                ([0.0, y0, z0], [1.0, y1, z1], Face::NegX),
                ([y0, 0.0, z0], [y1, 1.0, z1], Face::PosY),
            ] {
                let shape = box_face_shape(min, max, face);
                let own = (face, [y0, z0, y1, z1].map(f32::to_bits));
                if shape != FaceShape::Full {
                    assert_eq!(*seen.entry(shape).or_insert(own), own);
                }
            }
        }
        assert!(seen.len() > 2000);
    }

    #[test]
    fn opacity_does_not_depend_on_the_order_of_the_builder() {
        let tall = || vec![IVec3::ZERO, IVec3::Y];
        let cube = || BlockDef::cube("a", 1);
        assert!(
            cube()
                .with_footprint(tall())
                .with_layer(Layer::Opaque)
                .opaque
        );
        assert!(
            cube()
                .with_layer(Layer::Opaque)
                .with_footprint(tall())
                .opaque
        );
        assert!(
            !cube()
                .with_layer(Layer::Cutout)
                .with_footprint(tall())
                .opaque
        );
        assert!(!cube().with_height(0.5).with_layer(Layer::Opaque).opaque);
        let open = [FaceShape::None; 6];
        assert!(!cube().with_faces(open).with_layer(Layer::Opaque).opaque);
    }

    #[test]
    fn face_shapes_and_mounts_follow_orientation() {
        let (mut volume, ch) = grid();
        let mut catalog = BlockCatalog::new();
        let mut faces = [FaceShape::Full; 6];
        faces[Face::PosY.index()] = FaceShape::Shape(1); // sloped top
        let slope = catalog.add(
            BlockDef::cube("slope", 1)
                .with_faces(faces)
                .with_mounts(Face::NegY.bit()),
        );
        assert!(!catalog.get(slope).unwrap().full_cube);
        let mut batch = EditBatch::new();
        let flipped = Orientation::from_up_forward(Face::PosX, Face::PosZ).unwrap();
        catalog
            .place(&mut batch, &volume, ch, slope, flipped, IVec3::ZERO)
            .unwrap();
        volume.apply(&batch, EditOptions::default());
        assert_eq!(
            catalog.face_shape(&volume, ch, IVec3::ZERO, Face::PosX),
            FaceShape::Shape(1)
        );
        assert_eq!(
            catalog.face_shape(&volume, ch, IVec3::ZERO, Face::PosY),
            FaceShape::Full
        );
        assert!(catalog.mounts(&volume, ch, IVec3::ZERO, Face::NegX));
        assert!(!catalog.mounts(&volume, ch, IVec3::ZERO, Face::NegY));
        assert_eq!(
            decode_part(encode_part(IVec3::new(-3, 500, -511))),
            Some(IVec3::new(-3, 500, -511))
        );
    }
}
