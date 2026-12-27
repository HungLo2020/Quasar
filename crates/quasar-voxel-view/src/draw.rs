//! Where the geometry of each chunk lies in the GPU buffers.
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{Face, GridId, Layer};

/// Layout of an indexed indirect draw (`DrawIndexedIndirectArgs` in the GPU API).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct DrawIndexedIndirect {
    pub index_count: u32,
    pub instance_count: u32,
    pub first_index: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

/// Identity of one drawable piece of voxel geometry.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DrawKey {
    pub grid: GridId,
    /// Chunk or LOD node coordinate.
    pub chunk: IVec3,
    /// LOD level (0 for chunks).
    pub level: u32,
    pub layer: Layer,
    /// Game-defined class within the layer (a material or program variant),
    /// 0 when it has none.
    pub variant: u8,
    /// Geometry stream (game-defined, e.g. 0 = packed quads, 1 = model, 2 = smooth).
    pub stream: u8,
    /// Face-direction group: `Some(face)` when every quad of the record
    /// faces `face` (so it can be skipped when the camera is behind the
    /// record's plane on that axis, see [`DrawRecord::faces_camera`]);
    /// `None` for geometry facing any way.
    pub facing: Option<Face>,
}

impl DrawKey {
    #[allow(clippy::type_complexity)]
    fn order(&self) -> (GridId, (i32, i32, i32), u32, Layer, u8, u8, Option<Face>) {
        (
            self.grid,
            (self.chunk.x, self.chunk.y, self.chunk.z),
            self.level,
            self.layer,
            self.variant,
            self.stream,
            self.facing,
        )
    }
}
impl Ord for DrawKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order().cmp(&other.order())
    }
}
impl PartialOrd for DrawKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Geometry placement and bounds for one key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawRecord {
    pub key: DrawKey,
    pub page: u32,
    /// First element (vertex, quad or index) in the page.
    pub first: u32,
    pub count: u32,
    /// Base vertex for indexed draws.
    pub base_vertex: i32,
    /// Local bounds in grid voxel units.
    pub min: Vec3,
    pub max: Vec3,
    /// Per-draw instance slot (chunk origin / transform index).
    pub instance: u32,
    /// The parts of it that a renderer culls one by one: the first in the
    /// renderer's own table, and how many.
    pub first_cluster: u32,
    pub clusters: u32,
}

impl DrawRecord {
    /// Whether any quad of a face-direction group can face a camera at
    /// `camera` (in the record's own grid voxel units): for a `+X` group
    /// the camera must be beyond the group's lowest `x`, for `-X` below
    /// its highest `x`, and so on. Always `true` for `facing: None`.
    pub fn faces_camera(&self, camera: Vec3) -> bool {
        match self.key.facing {
            None => true,
            Some(face) => {
                let axis = face.axis();
                if face.is_positive() {
                    camera[axis] > self.min[axis]
                } else {
                    camera[axis] < self.max[axis]
                }
            }
        }
    }
}

/// The records of everything that is loaded, in key order.
#[derive(Clone, Debug, Default)]
pub struct DrawList {
    records: std::collections::BTreeMap<DrawKey, DrawRecord>,
}

impl DrawList {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn insert(&mut self, record: DrawRecord) -> Option<DrawRecord> {
        self.records.insert(record.key, record)
    }
    pub fn remove(&mut self, key: &DrawKey) -> Option<DrawRecord> {
        self.records.remove(key)
    }
    pub fn get(&self, key: &DrawKey) -> Option<&DrawRecord> {
        self.records.get(key)
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn records(&self) -> impl Iterator<Item = &DrawRecord> {
        self.records.values()
    }
    /// Removes every record of a chunk (all layers, streams and levels).
    pub fn remove_chunk(&mut self, grid: GridId, chunk: IVec3) -> Vec<DrawRecord> {
        let keys: Vec<DrawKey> = self
            .records
            .keys()
            .filter(|k| k.grid == grid && k.chunk == chunk)
            .copied()
            .collect();
        keys.into_iter()
            .filter_map(|k| self.records.remove(&k))
            .collect()
    }
}
