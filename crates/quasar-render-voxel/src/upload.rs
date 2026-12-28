//! Puts chunks' geometry into the pages, and takes it out and frees it again.
use crate::encoded::{CLUSTER, Clusterer};
use crate::grids::{region_base, region_of};
use crate::rows::Row;
use crate::sort::Translucent;
use crate::{
    ChunkKey, ChunkPlacement, EncodedLayer, FaceGroup, STREAM_CUSTOM, STREAM_MODEL, STREAM_PACKED,
    STREAM_SMOOTH, UploadStats, VoxelRenderer, VoxelVertexFormat, cull, encoded,
};
use quasar_frame::{Gpu, GraphicsResult, StagingBatch, error};
use quasar_math::{IVec3, Vec3};
use quasar_voxel::Layer;
use quasar_voxel_mesh::{
    MeshBuffers, ModelVertex, PackedQuad, PackedSmoothVertex, PlaneSorter, Quad, SortKey,
};
use quasar_voxel_view::{DrawKey, DrawRecord, PageAllocation, PagedArena};
use vulkanic_gal::*;

pub(crate) struct Stream {
    pub(crate) arena: PagedArena,
    /// By number of the page; `None` for those that were released.
    pub(crate) buffers: Vec<Option<Buffer>>,
}

impl Stream {
    /// The buffer of a page that has geometry.
    pub(crate) fn buffer(&self, page: u32) -> &Buffer {
        let buffer = self.buffers[page as usize].as_ref();
        buffer.expect("a page with geometry stays")
    }
}

/// Where an instance has the [`user`](EncodedLayer::user) value.
const USER: usize = 5;

pub(crate) struct ChunkData {
    pub(crate) placement: ChunkPlacement,
    /// The placement's origin, counted from the middle of its region.
    corner: Vec3,
    pub(crate) instance: u32,
    /// Those of other [`user`](EncodedLayer::user) values.
    more_instances: Vec<u32>,
    /// The box around all that isn't see-through, in voxels of the grid.
    pub(crate) casts: Option<(Vec3, Vec3)>,
    /// Another number each time that it is uploaded.
    pub(crate) version: u64,
    allocations: Vec<(u8, PageAllocation)>,
    /// Copies of the chunk's records in the draw list, so that passes in
    /// the game's order find them with one lookup.
    /// Sorted by [`listed_order`].
    pub(crate) records: Vec<DrawRecord>,
    /// The runs of `records` with one layer and variant.
    pub(crate) classes: Vec<Class>,
    pub(crate) translucent: Vec<Translucent>,
    /// The clusters of all records while it is uploaded, and where they are
    /// afterwards. Until then the records count from the first of them.
    new_clusters: Vec<Row>,
    clusters: (u32, usize),
}

impl ChunkData {
    /// Its slots among the instances.
    pub(crate) fn instances(&self) -> impl Iterator<Item = u32> {
        std::iter::once(self.instance).chain(self.more_instances.iter().copied())
    }
}

/// The records of one layer and variant in [`ChunkData::records`].
#[derive(Clone, Copy)]
pub(crate) struct Class {
    pub(crate) code: u32,
    pub(crate) first: u32,
    pub(crate) count: u32,
}

impl Class {
    /// Its draws, of the chunk that it is of.
    pub(crate) fn records(self, chunk: &ChunkData) -> &[DrawRecord] {
        &chunk.records[self.first as usize..][..self.count as usize]
    }
}

/// A layer and variant as one number, in the order of both.
pub(crate) fn class_code(layer: Layer, variant: u8) -> u32 {
    let layer = match layer {
        Layer::Opaque => 0,
        Layer::Cutout => 1,
        Layer::Translucent => 2,
        Layer::Custom(own) => 3 + u32::from(own),
    };
    layer << 8 | u32::from(variant)
}

/// The order of a chunk's records: a layer's variants stay together, and
/// quads that face any way come after those that face one.
fn listed_order(r: &DrawRecord) -> (Layer, u8, u8, usize) {
    let k = &r.key;
    let facing = encoded::group_index(k.facing);
    (k.layer, k.variant, k.stream, facing)
}

/// Uploads now, or with the next [`VoxelRenderer::encode_uploads`].
pub(crate) fn send(
    gpu: &Gpu,
    staged: &mut Option<StagingBatch>,
    buffer: &Buffer,
    offset: u64,
    bytes: &[u8],
) {
    match staged {
        Some(staged) => staged.write(buffer, offset, bytes),
        None => gpu.queue.write_buffer(buffer, offset, bytes),
    }
}

impl VoxelRenderer {
    /// Encodes the uploads since the last call, with
    /// [`VoxelRendererConfig::staged_uploads`]. Returns their bytes.
    ///
    /// Call it once a frame, after the uploads and before the frame's first
    /// render pass, because it records copies. Submit `encoder` before the
    /// passes that draw them. It has to be submitted: chunks whose upload
    /// is lost have no geometry until they are uploaded again.
    ///
    /// [`VoxelRendererConfig::staged_uploads`]: crate::VoxelRendererConfig::staged_uploads
    pub fn encode_uploads(&mut self, encoder: &mut CommandEncoder) -> usize {
        let Some(staged) = &mut self.staged else {
            return 0;
        };
        let bytes = staged.len();
        staged.encode(encoder);
        bytes
    }

    pub(crate) fn encode_custom(format: &VoxelVertexFormat, quad: &Quad, words: &mut Vec<u32>) {
        let start = words.len();
        (format.encode)(quad, words);
        assert_eq!(
            words.len() - start,
            format.words_per_quad as usize,
            "VoxelVertexFormat::encode wrote the wrong number of words"
        );
    }

    pub(crate) fn allocate(
        &mut self,
        gpu: &Gpu,
        stream: u8,
        bytes: &[u8],
    ) -> GraphicsResult<PageAllocation> {
        let element = self.element_bytes(stream);
        let s = &mut self.streams[stream as usize];
        let (allocation, new_page) = s
            .arena
            // Ranges are addressed by element index, so they must start on an
            // element boundary (12, 80 and 16 bytes are all 4-byte multiples,
            // as buffer writes require).
            .allocate(bytes.len() as u64, element)
            .ok_or_else(|| error("voxel geometry larger than a page"))?;
        if new_page {
            let mut usage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
            if stream == STREAM_SMOOTH {
                usage |= BufferUsages::INDEX;
            }
            let page = allocation.page as usize;
            if s.buffers.len() <= page {
                s.buffers.resize(page + 1, None);
            }
            s.buffers[page] = Some(gpu.device.create_buffer(&BufferDescriptor {
                label: Some("voxel geometry page"),
                size: self.config.page_bytes,
                usage,
                mapped_at_creation: false,
            }));
        }
        let buffer = s.buffer(allocation.page);
        send(
            gpu,
            &mut self.staged,
            buffer,
            allocation.range.offset,
            bytes,
        );
        Ok(allocation)
    }

    fn bounds(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
        points.fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), p| (lo.min(p), hi.max(p)),
        )
    }

    /// Starts (replacing) a chunk: frees its old geometry and takes an
    /// instance slot for its placement.
    fn begin_chunk(
        &mut self,
        key: ChunkKey,
        placement: ChunkPlacement,
    ) -> GraphicsResult<ChunkData> {
        if !(placement.scale > 0.0 && placement.scale.is_finite()) {
            return Err(error("chunk placement scale must be positive"));
        }
        self.remove_geometry(key);
        let region = region_of(placement.origin);
        let Some(grid_slot) = self.slot_for(key.grid, region) else {
            return Err(error(
                "voxel upload for an unknown grid; call set_grid first",
            ));
        };
        if let Some(slot) = &mut self.grid_slots[grid_slot as usize] {
            slot.chunks += 1;
        }
        let corner = (placement.origin.as_dvec3() - region_base(region)).as_vec3();
        let [light, light_edge] = self.cell_lights.instance(key);
        let origin = corner;
        let instance = self.instances.add([
            origin.x.to_bits(),
            origin.y.to_bits(),
            origin.z.to_bits(),
            placement.scale.to_bits(),
            grid_slot,
            0,
            light,
            light_edge,
        ]);
        Ok(ChunkData {
            placement,
            corner,
            instance,
            more_instances: Vec::new(),
            casts: None,
            version: 0,
            allocations: Vec::new(),
            records: Vec::new(),
            classes: Vec::new(),
            translucent: Vec::new(),
            new_clusters: Vec::new(),
            clusters: (0, 0),
        })
    }

    /// The slot for draws of `data` with this [`user`](EncodedLayer::user)
    /// value. Draws with the same one can be joined.
    fn instance_with(&mut self, data: &mut ChunkData, user: u32) -> u32 {
        let has = |slot: &u32| self.instances.get(*slot)[USER] == user;
        if let Some(slot) = data.instances().find(has) {
            return slot;
        }
        if data.records.is_empty() {
            self.instances.change(data.instance)[USER] = user;
            return data.instance;
        }
        let mut instance = *self.instances.get(data.instance);
        instance[USER] = user;
        let slot = self.instances.add(instance);
        data.more_instances.push(slot);
        slot
    }

    fn finish_chunk(&mut self, key: ChunkKey, mut data: ChunkData) {
        self.draw_version += 1;
        self.changes.push(key);
        let mut clusters = std::mem::take(&mut data.new_clusters);
        for t in &mut data.translucent {
            let is_own = |r: &&DrawRecord| {
                let key = (r.key.layer, r.key.stream, r.key.variant);
                key == (Layer::Translucent, t.stream, t.variant)
            };
            if let Some(record) = data.records.iter().find(is_own) {
                t.facing_cluster = clusters.len() as u32;
                clusters.push(clusters[record.first_cluster as usize]);
            }
        }
        let first = self.clusters.add(&clusters);
        for t in &mut data.translucent {
            t.facing_cluster += first;
        }
        data.clusters = (first, clusters.len());
        for r in &mut data.records {
            r.first_cluster += first;
            self.draws.insert(*r);
        }
        let casts = data
            .records
            .iter()
            .filter(|r| r.key.layer != Layer::Translucent);
        data.casts = casts.fold(None, |all, r| {
            let (min, max) = all.unwrap_or((r.min, r.max));
            Some((min.min(r.min), max.max(r.max)))
        });
        data.version = self.draw_version;
        data.records.sort_unstable_by_key(listed_order);
        for (first, r) in (0..).zip(&data.records) {
            let code = class_code(r.key.layer, r.key.variant);
            match data.classes.last_mut() {
                Some(class) if class.code == code => class.count += 1,
                _ => data.classes.push(Class {
                    code,
                    first,
                    count: 1,
                }),
            }
        }
        if !data.translucent.is_empty() {
            self.translucent_keys.insert(key);
        }
        self.chunks.insert(key, data);
    }

    /// Records one draw per non-empty group of an allocation whose
    /// elements are laid out group after group. Bounds are chunk-local;
    /// records hold them in grid voxel units. Without `clusters` each group is
    /// one.
    #[allow(clippy::too_many_arguments)]
    fn insert_groups(
        &mut self,
        key: ChunkKey,
        (layer, variant, user): (Layer, u8, u32),
        stream: u8,
        allocation: &PageAllocation,
        groups: &[FaceGroup],
        clusters: &[FaceGroup],
        data: &mut ChunkData,
    ) {
        let instance = self.instance_with(data, user);
        let origin = data.corner;
        let scale = data.placement.scale;
        let mut first = (allocation.range.offset / self.element_bytes(stream)) as u32;
        let place = |group: &FaceGroup| FaceGroup {
            min: origin + group.min * scale,
            max: origin + group.max * scale,
            ..*group
        };
        let mut clusters = clusters.iter();
        for group in groups.iter().filter(|group| group.quads > 0) {
            let first_cluster = data.new_clusters.len() as u32;
            let mut end = first;
            while end < first + group.quads {
                let cluster = clusters.next().unwrap_or(group);
                let row = cull::row(stream, &place(cluster), end);
                end += cluster.quads;
                if cluster.quads > 0 {
                    data.new_clusters.push(row);
                }
            }
            let FaceGroup {
                facing,
                quads: count,
                min,
                max,
            } = place(group);
            let k = DrawKey {
                grid: key.grid,
                chunk: key.chunk,
                level: key.level,
                layer,
                variant,
                stream,
                facing,
            };
            let record = DrawRecord {
                key: k,
                page: allocation.page,
                first,
                count,
                base_vertex: 0,
                min,
                max,
                instance,
                first_cluster,
                clusters: data.new_clusters.len() as u32 - first_cluster,
            };
            data.records.push(record);
            self.most_quads = self.most_quads.max(count);
            first += count;
        }
    }

    /// Copies one encoded custom-format layer into the custom stream.
    fn insert_encoded(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        encoded: &EncodedLayer,
        data: &mut ChunkData,
        bytes: &mut Vec<u8>,
        stats: &mut UploadStats,
    ) -> GraphicsResult<()> {
        let per = self
            .custom
            .as_ref()
            .map_or(1, |f| f.words_per_quad as usize);
        if data.records.iter().any(|DrawRecord { key: k, .. }| {
            k.stream == STREAM_CUSTOM && k.layer == encoded.layer && k.variant == encoded.variant
        }) {
            return Err(error(format!(
                "two encoded {:?} layers of variant {} in one chunk",
                encoded.layer, encoded.variant
            )));
        }
        let quads = encoded.quad_count() as usize;
        if encoded.words.len() != quads * per {
            return Err(error(format!(
                "encoded {:?} layer: {} words for {quads} quads of {per} words",
                encoded.layer,
                encoded.words.len()
            )));
        }
        let mut seen = [false; encoded::GROUPS];
        for group in &encoded.groups {
            let index = encoded::group_index(group.facing);
            if group.quads > 0 && std::mem::replace(&mut seen[index], true) {
                return Err(error(format!(
                    "encoded {:?} layer: two groups facing {:?}",
                    encoded.layer, group.facing
                )));
            }
        }
        let translucent = encoded.layer == Layer::Translucent;
        if !translucent && !encoded.clusters.is_empty() {
            let ends = |groups: &[FaceGroup]| -> Vec<u32> {
                let mut end = 0;
                let ends = groups.iter().map(|group| {
                    end += group.quads;
                    end
                });
                ends.collect()
            };
            let clusters = ends(&encoded.clusters);
            let fits = |end: &u32| *end == 0 || clusters.binary_search(end).is_ok();
            if clusters.last() != Some(&(quads as u32)) || !ends(&encoded.groups).iter().all(fits) {
                return Err(error(format!(
                    "encoded {:?} layer: its clusters don't add up to its groups",
                    encoded.layer
                )));
            }
        }
        if translucent && !encoded.sort_keys.is_empty() && encoded.sort_keys.len() != quads {
            return Err(error(
                "encoded translucent layer: give one sort key per quad, or none",
            ));
        }
        if quads == 0 {
            return Ok(());
        }
        bytes.clear();
        bytes.extend(encoded.words.iter().flat_map(|w| w.to_ne_bytes()));
        let allocation = self.allocate(gpu, STREAM_CUSTOM, bytes)?;
        if translucent {
            // One range: the order inside it is the draw order.
            let (min, max) = encoded.groups.iter().filter(|g| g.quads > 0).fold(
                (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                |(lo, hi), g| (lo.min(g.min), hi.max(g.max)),
            );
            self.insert_groups(
                key,
                (encoded.layer, encoded.variant, encoded.user),
                STREAM_CUSTOM,
                &allocation,
                &[FaceGroup {
                    facing: None,
                    quads: quads as u32,
                    min,
                    max,
                }],
                &[],
                data,
            );
            let fixed = encoded.sort_keys.is_empty();
            data.translucent.push(Translucent {
                stream: STREAM_CUSTOM,
                variant: encoded.variant,
                keys: encoded.sort_keys.clone(),
                words: encoded.words.clone(),
                sorter: PlaneSorter::default(),
                order: if fixed {
                    (0..quads as u32).collect()
                } else {
                    Vec::new()
                },
                allocation,
                fixed,
                stale: false,
                facing: None,
                facing_cluster: 0,
            });
        } else {
            self.insert_groups(
                key,
                (encoded.layer, encoded.variant, encoded.user),
                STREAM_CUSTOM,
                &allocation,
                &encoded.groups,
                &encoded.clusters,
                data,
            );
        }
        data.allocations.push((STREAM_CUSTOM, allocation));
        stats.custom_quads += quads;
        stats.bytes += bytes.len();
        Ok(())
    }

    /// Uploads (replacing) a chunk's geometry. With
    /// [`VoxelRendererConfig::face_groups`] opaque and cutout quads are
    /// grouped by face direction ([`Quad::facing`]) so passes can skip the
    /// groups that cannot face the camera; translucent layers keep their
    /// sort data for re-sorting. With a [`VoxelVertexFormat`] the quads are
    /// encoded here, on the calling thread: a game that encodes on its
    /// meshing workers uses [`Self::upload_encoded`]. Returns what was
    /// uploaded.
    ///
    /// [`VoxelRendererConfig::face_groups`]: crate::VoxelRendererConfig::face_groups
    pub fn upload(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        placement: ChunkPlacement,
        mesh: &MeshBuffers,
    ) -> GraphicsResult<UploadStats> {
        let mut data = self.begin_chunk(key, placement)?;
        let mut stats = UploadStats::default();
        // The staging bytes are reused.
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        let result = self.upload_layers(gpu, key, mesh, &mut data, &mut bytes, &mut stats);
        self.upload_scratch = bytes;
        self.finish_chunk(key, data);
        result.map(|()| stats)
    }

    fn upload_layers(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        mesh: &MeshBuffers,
        data: &mut ChunkData,
        bytes: &mut Vec<u8>,
        stats: &mut UploadStats,
    ) -> GraphicsResult<()> {
        for (layer, buffers) in &mesh.layers {
            let translucent = *layer == Layer::Translucent;
            if let Some(format) = self.custom.clone() {
                if !buffers.quads.is_empty() {
                    let mut encoded = format.encode_layer(*layer, &buffers.quads);
                    if !self.config.face_groups {
                        encoded.merge_groups();
                    }
                    self.insert_encoded(gpu, key, &encoded, data, bytes, stats)?;
                }
            } else if !buffers.quads.is_empty() {
                let buckets =
                    encoded::face_buckets(&buffers.quads, !translucent && self.config.face_groups);
                // Packed quads (opaque and cutout quads that fit the compact
                // format), group by group; the rest are model quads.
                bytes.clear();
                let mut packed: Vec<FaceGroup> = Vec::new();
                let mut clusterer = Clusterer::new(CLUSTER);
                let mut model: [Vec<&Quad>; encoded::GROUPS] = Default::default();
                for (index, bucket) in buckets.iter().enumerate() {
                    for quad in bucket {
                        match (!translucent).then(|| PackedQuad::encode(quad)) {
                            Some(Ok(p)) => {
                                bytes.extend(p.0.iter().flat_map(|w| w.to_ne_bytes()));
                                clusterer.add(FaceGroup::of(quad));
                            }
                            _ => model[index].push(quad),
                        }
                    }
                    packed.extend(clusterer.end_group().map(|group| FaceGroup {
                        facing: encoded::group_facing(index),
                        ..group
                    }));
                }
                let packed_count: u32 = packed.iter().map(|g| g.quads).sum();
                if packed_count > 0 {
                    let allocation = self.allocate(gpu, STREAM_PACKED, bytes)?;
                    self.insert_groups(
                        key,
                        (*layer, 0, 0),
                        STREAM_PACKED,
                        &allocation,
                        &packed,
                        &clusterer.clusters,
                        data,
                    );
                    data.allocations.push((STREAM_PACKED, allocation));
                    stats.packed_quads += packed_count as usize;
                    stats.bytes += bytes.len();
                }
                let model_count: usize = model.iter().map(Vec::len).sum();
                if model_count > 0 {
                    let mut words: Vec<u32> = Vec::with_capacity(model_count * 20);
                    let mut groups = Vec::new();
                    let mut clusterer = Clusterer::new(CLUSTER);
                    for (index, bucket) in model.iter().enumerate() {
                        for quad in bucket {
                            words.extend(ModelVertex::quad(quad).iter().flat_map(|v| v.0));
                            clusterer.add(FaceGroup::of(quad));
                        }
                        groups.extend(clusterer.end_group().map(|group| FaceGroup {
                            facing: encoded::group_facing(index),
                            ..group
                        }));
                    }
                    if translucent {
                        // Sorted quads change places.
                        clusterer.clusters.clear();
                    }
                    bytes.clear();
                    bytes.extend(words.iter().flat_map(|w| w.to_ne_bytes()));
                    let allocation = self.allocate(gpu, STREAM_MODEL, bytes)?;
                    self.insert_groups(
                        key,
                        (*layer, 0, 0),
                        STREAM_MODEL,
                        &allocation,
                        &groups,
                        &clusterer.clusters,
                        data,
                    );
                    data.allocations.push((STREAM_MODEL, allocation));
                    stats.model_quads += model_count;
                    stats.bytes += bytes.len();
                    if translucent {
                        data.translucent.push(Translucent {
                            stream: STREAM_MODEL,
                            variant: 0,
                            keys: model[6].iter().map(|q| SortKey::of(q)).collect(),
                            words,
                            sorter: PlaneSorter::default(),
                            order: Vec::new(),
                            allocation,
                            fixed: false,
                            stale: false,
                            facing: None,
                            facing_cluster: 0,
                        });
                    }
                }
            }
            if !buffers.indices.is_empty() {
                bytes.clear();
                bytes.extend(
                    buffers
                        .vertices
                        .iter()
                        .flat_map(|v| PackedSmoothVertex::encode(v).0)
                        .flat_map(u32::to_ne_bytes),
                );
                let vertex_bytes = bytes.len() as u64;
                bytes.extend(buffers.indices.iter().flat_map(|i| i.to_ne_bytes()));
                let allocation = self.allocate(gpu, STREAM_SMOOTH, bytes)?;
                let to_grid = |p: Vec3| data.corner + p * data.placement.scale;
                let (min, max) = Self::bounds(buffers.vertices.iter().map(|v| to_grid(v.position)));
                let k = DrawKey {
                    grid: key.grid,
                    chunk: key.chunk,
                    level: key.level,
                    layer: *layer,
                    variant: 0,
                    stream: STREAM_SMOOTH,
                    facing: None,
                };
                let record = DrawRecord {
                    key: k,
                    page: allocation.page,
                    first: ((allocation.range.offset + vertex_bytes) / 4) as u32,
                    count: buffers.indices.len() as u32,
                    base_vertex: (allocation.range.offset / 16) as i32,
                    min,
                    max,
                    instance: data.instance,
                    first_cluster: data.new_clusters.len() as u32,
                    clusters: 1,
                };
                let whole = FaceGroup {
                    facing: None,
                    quads: record.count,
                    min,
                    max,
                };
                let row = cull::row(STREAM_SMOOTH, &whole, record.first);
                data.new_clusters.push(row);
                data.records.push(record);
                data.allocations.push((STREAM_SMOOTH, allocation));
                stats.smooth_triangles += buffers.indices.len() / 3;
                stats.bytes += bytes.len();
            }
        }
        Ok(())
    }

    /// Uploads (replacing) a chunk whose quads the game already encoded in
    /// this renderer's [`VoxelVertexFormat`] (on its meshing workers, by
    /// hand or with [`VoxelVertexFormat::encode_layer`]): the render thread
    /// only copies the words. A layer can come in several
    /// [variants](EncodedLayer::variant). Each layer's [`FaceGroup`]s become separate
    /// draws, skipped when they cannot face the camera; translucent layers
    /// sort by their [`SortKey`]s. Needs a renderer made with
    /// [`Self::with_vertex_format`].
    ///
    /// [`FaceGroup`]: crate::FaceGroup
    pub fn upload_encoded(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        placement: ChunkPlacement,
        layers: &[EncodedLayer],
    ) -> GraphicsResult<UploadStats> {
        if self.custom.is_none() {
            return Err(error(
                "upload_encoded needs a renderer with a VoxelVertexFormat (with_vertex_format)",
            ));
        }
        let mut data = self.begin_chunk(key, placement)?;
        let mut stats = UploadStats::default();
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        let mut result = Ok(());
        for layer in layers {
            result = self.insert_encoded(gpu, key, layer, &mut data, &mut bytes, &mut stats);
            if result.is_err() {
                break;
            }
        }
        self.upload_scratch = bytes;
        self.finish_chunk(key, data);
        result.map(|()| stats)
    }

    /// Removes a chunk's geometry and [light](Self::set_chunk_light); its
    /// memory is reused after the current frame is retired.
    pub fn remove(&mut self, key: ChunkKey) -> bool {
        self.clear_chunk_light(key);
        self.remove_geometry(key)
    }

    fn remove_geometry(&mut self, key: ChunkKey) -> bool {
        let Some(data) = self.chunks.remove(&key) else {
            return false;
        };
        self.translucent_keys.remove(&key);
        self.draw_version += 1;
        self.changes.push(key);
        self.clusters.remove(data.clusters.0, data.clusters.1);
        for record in &data.records {
            self.draws.remove(&record.key);
        }
        if !data.allocations.is_empty() {
            self.retirement.wait_for(self.frame);
        }
        for &(stream, allocation) in &data.allocations {
            self.streams[stream as usize]
                .arena
                .free_after(allocation, self.frame);
        }
        for slot in data.instances() {
            self.instances.remove(slot);
        }
        let at = self.instance_grid(data.instance) as usize;
        if let Some(slot) = &mut self.grid_slots[at] {
            slot.chunks -= 1;
            // An outline may be the only thing left in a region; it finds
            // its numbers in region 0 then.
            if slot.chunks == 0 && slot.region != IVec3::ZERO {
                self.grid_index.remove(&(slot.grid, slot.region.to_array()));
                if let Some(regions) = self.grid_regions.get_mut(&slot.grid) {
                    regions.retain(|r| *r as usize != at);
                }
                self.grid_slots[at] = None;
                self.free_grid_slots.push(at as u32);
            }
        }
        true
    }
}
