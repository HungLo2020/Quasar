//! Translucent quads, sorted again when the camera moves past them.
use crate::grids::{GridSlot, region_base, region_of};
use crate::upload::ChunkData;
use crate::{ChunkKey, VoxelRenderer};
use quasar_frame::{GraphicsResult, StagingBatch, error};
use quasar_math::DVec3;
use quasar_voxel::Layer;
use quasar_voxel_mesh::{PlaneSorter, SortKey};
use quasar_voxel_view::{DrawRecord, PageAllocation};

pub(crate) struct Translucent {
    pub(crate) stream: u8,
    pub(crate) variant: u8,
    /// Sort data per quad (empty when the order is fixed).
    pub(crate) keys: Vec<SortKey>,
    /// The quads' words in upload order (one element each).
    pub(crate) words: Vec<u32>,
    pub(crate) sorter: PlaneSorter,
    pub(crate) order: Vec<u32>,
    pub(crate) allocation: PageAllocation,
    /// Order set by the game ([`VoxelRenderer::set_translucent_order`]):
    /// not re-sorted.
    pub(crate) fixed: bool,
    /// `order` has yet to go to the GPU.
    pub(crate) stale: bool,
    /// How many of `order`, from the start, face the camera, if the game said it
    /// ([`VoxelRenderer::set_translucent_facing`]).
    pub(crate) facing: Option<u32>,
    /// The cluster of those. No record has it.
    pub(crate) facing_cluster: u32,
}

impl Translucent {
    /// The part of the layer's record that faces the camera.
    fn facing(&self, record: &DrawRecord) -> Option<DrawRecord> {
        Some(DrawRecord {
            count: self.facing?,
            first_cluster: self.facing_cluster,
            ..*record
        })
    }
}

impl ChunkData {
    /// What to draw of `record` where only what faces the camera is wanted.
    pub(crate) fn facing(&self, record: &DrawRecord) -> DrawRecord {
        let key = &record.key;
        let is = |t: &&Translucent| (t.stream, t.variant) == (key.stream, key.variant);
        let own = match key.layer {
            Layer::Translucent => self.translucent.iter().find(is),
            _ => None,
        };
        own.and_then(|t| t.facing(record)).unwrap_or(*record)
    }
}

impl VoxelRenderer {
    /// Says that the first `quads` of the order that the game
    /// [set](Self::set_translucent_order) for a chunk face its camera, and that
    /// the others show it their backs. Passes with
    /// [`translucent_facing`](crate::VoxelGeometryPass::translucent_facing) draw only the
    /// first ones then. A new order or a new upload of the chunk forgets it.
    /// Returns `false` when the chunk has no translucent quads of `variant`.
    pub fn set_translucent_facing(
        &mut self,
        key: ChunkKey,
        variant: u8,
        quads: u32,
    ) -> GraphicsResult<bool> {
        let Some(t) = self.translucent(key, variant) else {
            return Ok(false);
        };
        if !t.fixed {
            return Err(error(
                "set_translucent_facing: set the order of the quads first",
            ));
        }
        if quads as usize > t.order.len() {
            return Err(error(format!(
                "set_translucent_facing: {quads} of {} quads",
                t.order.len()
            )));
        }
        if t.facing != Some(quads) {
            t.facing = Some(quads);
            let cluster = t.facing_cluster;
            // It faces any way, so its count is all of the word.
            self.clusters.change(cluster)[7] = quads;
            self.changes.push(key);
        }
        Ok(true)
    }

    pub(crate) fn translucent(&mut self, key: ChunkKey, variant: u8) -> Option<&mut Translucent> {
        let translucent = &mut self.chunks.get_mut(&key)?.translucent;
        translucent.iter_mut().find(|t| t.variant == variant)
    }

    /// The chunks with translucent geometry and the box around it, in its
    /// grid's voxel space, in a stable order.
    pub fn translucent_chunks(&self) -> impl Iterator<Item = (ChunkKey, [DVec3; 2])> {
        self.translucent_keys.iter().filter_map(|key| {
            let data = self.chunks.get(key)?;
            let base = region_base(region_of(data.placement.origin));
            let boxes = data
                .records
                .iter()
                .filter(|r| r.key.layer == Layer::Translucent)
                .map(|r| [r.min, r.max]);
            let around = boxes.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])?;
            Some((*key, around.map(|corner| base + corner.as_dvec3())))
        })
    }

    /// The bytes of `words`' elements (`words.len() / order.len()` words
    /// each) in `order`.
    fn ordered_bytes(words: &[u32], order: &[u32], bytes: &mut Vec<u8>) {
        bytes.clear();
        if order.is_empty() {
            return;
        }
        let per = words.len() / order.len();
        for &i in order {
            let start = i as usize * per;
            bytes.extend(
                words[start..start + per]
                    .iter()
                    .flat_map(|w| w.to_ne_bytes()),
            );
        }
    }

    /// Sorts the translucent quads of `only`, or of all chunks, for `camera`
    /// where it crossed the plane of one. Returns how many layers have
    /// another order now; [`upload_orders`](Self::upload_orders) sends it.
    pub(crate) fn resort(&mut self, camera: DVec3, only: Option<&[ChunkKey]>) -> usize {
        let mut resorted = 0;
        let all = only.is_none().then_some(&self.translucent_keys);
        for &key in all.into_iter().flatten().chain(only.into_iter().flatten()) {
            if !self.translucent_keys.contains(&key) {
                continue;
            }
            let Some(&slot) = self.grid_index.get(&(key.grid, [0; 3])) else {
                continue;
            };
            let Some(GridSlot {
                transform, cell, ..
            }) = self.grid_slots[slot as usize]
            else {
                continue;
            };
            let data = self.chunks.get_mut(&key).unwrap();
            if data.translucent.is_empty() {
                continue;
            }
            let voxel = transform.rotation.inverse() * (camera - transform.position) / cell;
            let local = ((voxel - data.placement.origin.as_dvec3())
                / f64::from(data.placement.scale))
            .as_vec3();
            for t in &mut data.translucent {
                if !t.fixed && t.sorter.sort_keys(&t.keys, local, &mut t.order) {
                    t.stale = true;
                    self.stale_orders.push(key);
                    resorted += 1;
                }
            }
        }
        resorted
    }

    /// Uploads new orders of translucent quads with the pass's `uploads`, so that one
    /// prepared earlier for another camera keeps its own.
    pub(crate) fn upload_orders(&mut self, uploads: &mut StagingBatch) {
        if self.stale_orders.is_empty() {
            return;
        }
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        for key in std::mem::take(&mut self.stale_orders) {
            let Some(data) = self.chunks.get_mut(&key) else {
                continue;
            };
            for t in data.translucent.iter_mut().filter(|t| t.stale) {
                Self::ordered_bytes(&t.words, &t.order, &mut bytes);
                let buffer = self.streams[t.stream as usize].buffer(t.allocation.page);
                uploads.write(buffer, t.allocation.range.offset, &bytes);
                t.stale = false;
            }
        }
        self.upload_scratch = bytes;
    }
}
