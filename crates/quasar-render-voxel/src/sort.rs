//! Translucent quads, sorted again when the camera moves past them.
use crate::grids::{GridSlot, region_base, region_of};
use crate::{ChunkKey, VoxelRenderer};
use quasar_frame::Gpu;
use quasar_math::DVec3;
use quasar_voxel::Layer;
use quasar_voxel_mesh::{PlaneSorter, SortKey};
use quasar_voxel_view::PageAllocation;
use vulkanic_gal::*;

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
}

impl VoxelRenderer {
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

    /// Uploads new orders of translucent quads with `encoder`, so that a pass
    /// prepared earlier for another camera keeps its own.
    pub(crate) fn upload_orders(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder) {
        if self.stale_orders.is_empty() {
            return;
        }
        let mut uploads = quasar_frame::StagingBatch::new();
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        for key in std::mem::take(&mut self.stale_orders) {
            let Some(data) = self.chunks.get_mut(&key) else {
                continue;
            };
            for t in data.translucent.iter_mut().filter(|t| t.stale) {
                Self::ordered_bytes(&t.words, &t.order, &mut bytes);
                let buffer = &self.streams[t.stream as usize].buffers[t.allocation.page as usize];
                uploads.write(buffer, t.allocation.range.offset, &bytes);
                t.stale = false;
            }
            self.sent_orders.push(key);
        }
        self.upload_scratch = bytes;
        uploads.encode(gpu, encoder, "voxel quad orders");
    }
}
