//! Indexed models in the game's own vertex format, drawn by
//! [`RecordRenderer`] next to its record draws.
use super::*;
use std::ops::Range;

/// One vertex buffer of a model program: what a vertex holds, in the game's
/// own layout ([`RecordProgram::vertex_buffers`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VertexLayout {
    /// Bytes from one vertex to the next.
    pub stride: u64,
    /// Whether the buffer advances per vertex or per instance.
    pub step: VertexStepMode,
    pub attributes: Vec<VertexAttribute>,
}

impl VertexLayout {
    /// A tightly packed vertex: `formats` one after the other, at shader
    /// locations 0, 1, 2 and so on.
    pub fn packed(formats: &[VertexFormat]) -> Self {
        let mut stride = 0;
        let attributes = (0..)
            .zip(formats)
            .map(|(shader_location, &format)| {
                let offset = stride;
                stride += format.size();
                VertexAttribute {
                    format,
                    offset,
                    shader_location,
                }
            })
            .collect();
        Self {
            stride,
            step: VertexStepMode::Vertex,
            attributes,
        }
    }
}

/// Part of the shared buffers, drawn for some records of the batch: one
/// model, or one of its pieces.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModelRange {
    /// Indices drawn, counted from the start of the index buffer.
    pub indices: Range<u32>,
    /// Added to each index. The program's `vertex_index` has it added too.
    pub base_vertex: i32,
    /// The records drawn, one instance each (`instance_index`; clamped to
    /// the draw's [`RecordDraw::records`]).
    pub instances: Range<u32>,
}

/// The models of a [`RecordDraw`], drawn in the order of `ranges`.
#[derive(Clone, Copy, Debug)]
pub struct ModelDraws<'a> {
    /// One for each of the program's vertex buffers, in order. Empty when
    /// the program reads its vertices from a bind group instead.
    pub vertices: &'a [Buffer],
    pub indices: &'a Buffer,
    pub index_format: IndexFormat,
    pub ranges: &'a [ModelRange],
}

impl ModelDraws<'_> {
    /// Refuses what the device would only report once the pass has ended,
    /// taking the whole frame with it.
    pub(crate) fn check(
        &self,
        layouts: &[VertexLayout],
        records: Range<u32>,
    ) -> GraphicsResult<()> {
        if self.vertices.len() != layouts.len() {
            return Err(error(format!(
                "the model program reads {} vertex buffers, the draw has {}",
                layouts.len(),
                self.vertices.len()
            )));
        }
        let usable = |buffer: &Buffer, usage| buffer.usage().contains(usage);
        if !usable(self.indices, BufferUsages::INDEX)
            || !self
                .vertices
                .iter()
                .all(|b| usable(b, BufferUsages::VERTEX))
        {
            return Err(error(
                "model buffers need the usages VERTEX and INDEX to be drawn from",
            ));
        }
        let indices = self.indices.size() / self.index_format.byte_size() as u64;
        let mut last = 0;
        for range in self.ranges {
            let instances = clamp(&range.instances, &records);
            if range.indices.is_empty() || instances.is_empty() {
                continue;
            }
            if u64::from(range.indices.end) > indices {
                return Err(error(format!(
                    "model range {:?} is outside the index buffer ({indices} indices)",
                    range.indices
                )));
            }
            last = last.max(instances.end);
        }
        for (buffer, layout) in self.vertices.iter().zip(layouts) {
            let end = layout
                .attributes
                .iter()
                .map(|a| a.offset + a.format.size())
                .max()
                .unwrap_or(0);
            if layout.step == VertexStepMode::Instance
                && last > 0
                && u64::from(last - 1) * layout.stride + end > buffer.size()
            {
                return Err(error("a per-instance vertex buffer is too short"));
            }
        }
        Ok(())
    }
}

/// `range` inside `within`; empty when they do not meet.
pub(crate) fn clamp(range: &Range<u32>, within: &Range<u32>) -> Range<u32> {
    let end = range.end.min(within.end);
    range.start.max(within.start).min(end)..end
}

/// Free runs of a buffer, in elements.
#[derive(Debug, Default)]
struct Space {
    size: u32,
    /// Start and length, neighbours always merged.
    free: BTreeMap<u32, u32>,
}

impl Space {
    fn new(size: u32) -> Self {
        let mut space = Self::default();
        space.grow(size);
        space
    }
    fn grow(&mut self, size: u32) {
        let old = std::mem::replace(&mut self.size, size);
        self.release(old, size - old);
    }
    /// The first run with room for `count`.
    fn find(&self, count: u32) -> Option<u32> {
        let mut free = self.free.iter();
        free.find(|(_, length)| **length >= count)
            .map(|(&start, _)| start)
    }
    fn take(&mut self, start: u32, count: u32) {
        let length = self.free.remove(&start).expect("found above");
        self.release(start + count, length - count);
    }
    fn release(&mut self, mut start: u32, mut count: u32) {
        if count == 0 {
            return;
        }
        if let Some((&before, &length)) = self.free.range(..start).next_back()
            && before + length == start
        {
            (start, count) = (before, length + count);
        }
        if let Some(length) = self.free.remove(&(start + count)) {
            count += length;
        }
        self.free.insert(start, count);
    }
    /// The size that surely has room for `count` more: at least doubled, or
    /// what `limit` allows.
    fn grown(&self, count: u32, limit: u64) -> GraphicsResult<u32> {
        let tail = self.free.last_key_value();
        let used = tail
            .filter(|(start, length)| *start + *length == self.size)
            .map_or(self.size, |(&start, _)| start);
        let needed = u64::from(used) + u64::from(count);
        let limit = limit.min(u64::from(u32::MAX));
        if needed > limit {
            return Err(error("models exceed the device's buffer size"));
        }
        Ok(needed.max(u64::from(self.size) * 2).min(limit) as u32)
    }
}

/// A model in a [`ModelBuffer`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelId {
    first_vertex: u32,
    vertices: u32,
    first_index: u32,
    indices: u32,
    serial: u64,
}

impl ModelId {
    /// The whole model, drawn for these records of a batch.
    pub fn instances(&self, instances: Range<u32>) -> ModelRange {
        self.part(0..self.indices, instances)
    }
    /// Some of the model's indices (one of its materials, say), drawn for
    /// these records of a batch.
    pub fn part(&self, indices: Range<u32>, instances: Range<u32>) -> ModelRange {
        let indices = clamp(&indices, &(0..self.indices));
        ModelRange {
            indices: self.first_index + indices.start..self.first_index + indices.end,
            base_vertex: self.first_vertex as i32,
            instances,
        }
    }
    pub fn vertex_count(&self) -> u32 {
        self.vertices
    }
    pub fn index_count(&self) -> u32 {
        self.indices
    }
}

/// Many models of one vertex format in one vertex and one index buffer, so
/// that drawing different ones needs no buffer switch.
///
/// Programs read the vertices through a [`VertexLayout`], or from a storage
/// buffer: bind [`Self::vertex_buffer`] in a group of the draw and index it
/// with `vertex_index`.
pub struct ModelBuffer {
    stride: u32,
    vertices: Buffer,
    indices: Buffer,
    vertex_space: Space,
    index_space: Space,
    models: std::collections::HashSet<ModelId>,
    next: u64,
    generation: u64,
}

impl ModelBuffer {
    /// An empty one for vertices of `stride` bytes (a multiple of 4).
    pub fn new(gpu: &Gpu, stride: u32) -> GraphicsResult<Self> {
        Self::with_capacity(gpu, stride, 1024, 4096)
    }
    /// One with room for this many vertices and indices. It grows as needed.
    pub fn with_capacity(
        gpu: &Gpu,
        stride: u32,
        vertices: u32,
        indices: u32,
    ) -> GraphicsResult<Self> {
        if stride == 0 || !stride.is_multiple_of(4) {
            return Err(error("vertex stride must be a positive multiple of 4"));
        }
        let limit = gpu.device.limits().max_buffer_size;
        let (vertices, indices) = (vertices.max(1), indices.max(1));
        if u64::from(vertices) * u64::from(stride) > limit || u64::from(indices) * 4 > limit {
            return Err(error("models exceed the device's buffer size"));
        }
        let (vertex_data, index_data) = quasar_frame::validation_scope(gpu, || {
            (
                vertex_buffer(gpu, stride, vertices),
                index_buffer(gpu, indices),
            )
        })?;
        Ok(Self {
            stride,
            vertices: vertex_data,
            indices: index_data,
            vertex_space: Space::new(vertices),
            index_space: Space::new(indices),
            models: Default::default(),
            next: 0,
            generation: 0,
        })
    }

    /// Uploads a model: whole vertices, and indices counted from its own
    /// first vertex. When the buffers have no room left they are replaced
    /// by larger ones with the same contents ([`Self::generation`]).
    pub fn add(&mut self, gpu: &Gpu, vertices: &[u8], indices: &[u32]) -> GraphicsResult<ModelId> {
        if vertices.is_empty() || !vertices.len().is_multiple_of(self.stride as usize) {
            return Err(error("a model needs a whole number of vertices"));
        }
        let too_many = |_| error("a model has too many vertices or indices");
        let vertex_count =
            u32::try_from(vertices.len() / self.stride as usize).map_err(too_many)?;
        let index_count = u32::try_from(indices.len()).map_err(too_many)?;
        if index_count == 0 {
            return Err(error("a model needs indices"));
        }
        if indices.iter().any(|&index| index >= vertex_count) {
            return Err(error("a model index is outside its vertices"));
        }
        let limit = gpu.device.limits().max_buffer_size;
        let stride = u64::from(self.stride);
        // Both sizes first, so that a failure changes nothing.
        let grow = |space: &Space, count, limit| match space.find(count) {
            Some(_) => Ok(None),
            None => space.grown(count, limit).map(Some),
        };
        let more_vertices = grow(
            &self.vertex_space,
            vertex_count,
            // `base_vertex` is signed.
            (limit / stride).min(i32::MAX as u64),
        )?;
        let more_indices = grow(&self.index_space, index_count, limit / 4)?;
        let larger = quasar_frame::validation_scope(gpu, || {
            (
                more_vertices.map(|n| (n, vertex_buffer(gpu, self.stride, n))),
                more_indices.map(|n| (n, index_buffer(gpu, n))),
            )
        })?;
        if larger.0.is_some() || larger.1.is_some() {
            let mut encoder = gpu.encoder("grow models");
            for (slot, space, larger) in [
                (&mut self.vertices, &mut self.vertex_space, larger.0),
                (&mut self.indices, &mut self.index_space, larger.1),
            ] {
                if let Some((size, buffer)) = larger {
                    encoder.copy_buffer_to_buffer(slot, 0, &buffer, 0, slot.size());
                    *slot = buffer;
                    space.grow(size);
                }
            }
            gpu.queue.submit([encoder.finish()]);
            self.generation += 1;
        }
        let first_vertex = self.vertex_space.find(vertex_count).expect("grown above");
        let first_index = self.index_space.find(index_count).expect("grown above");
        self.vertex_space.take(first_vertex, vertex_count);
        self.index_space.take(first_index, index_count);
        gpu.queue
            .write_buffer(&self.vertices, u64::from(first_vertex) * stride, vertices);
        let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_ne_bytes()).collect();
        gpu.queue
            .write_buffer(&self.indices, u64::from(first_index) * 4, &bytes);
        let id = ModelId {
            first_vertex,
            vertices: vertex_count,
            first_index,
            indices: index_count,
            serial: self.next,
        };
        self.next += 1;
        self.models.insert(id);
        Ok(id)
    }

    /// Frees a model's room for later ones; `false` when it is gone already.
    /// Do it after submitting the frames that draw it: a model added in its
    /// place is uploaded before any commands submitted later.
    pub fn remove(&mut self, model: ModelId) -> bool {
        let removed = self.models.remove(&model);
        if removed {
            self.vertex_space
                .release(model.first_vertex, model.vertices);
            self.index_space.release(model.first_index, model.indices);
        }
        removed
    }

    /// Draws `ranges` out of these buffers, through a program with one
    /// vertex buffer. For a program that reads them as a storage buffer, set
    /// [`ModelDraws::vertices`] to `&[]`.
    pub fn draws<'a>(&'a self, ranges: &'a [ModelRange]) -> ModelDraws<'a> {
        ModelDraws {
            vertices: std::slice::from_ref(&self.vertices),
            indices: &self.indices,
            index_format: IndexFormat::Uint32,
            ranges,
        }
    }
    /// Every model's vertices; also usable as a storage buffer.
    pub fn vertex_buffer(&self) -> &Buffer {
        &self.vertices
    }
    /// Every model's indices (`u32`).
    pub fn index_buffer(&self) -> &Buffer {
        &self.indices
    }
    /// Changes when the buffers were replaced by larger ones: bind groups
    /// made with [`Self::vertex_buffer`] must then be made again. Models
    /// keep their place.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Models held.
    pub fn len(&self) -> usize {
        self.models.len()
    }
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

fn vertex_buffer(gpu: &Gpu, stride: u32, count: u32) -> Buffer {
    model_buffer(
        gpu,
        "model vertices",
        u64::from(stride) * u64::from(count),
        BufferUsages::VERTEX | BufferUsages::STORAGE,
    )
}

fn index_buffer(gpu: &Gpu, count: u32) -> Buffer {
    model_buffer(
        gpu,
        "model indices",
        u64::from(count) * 4,
        BufferUsages::INDEX,
    )
}

fn model_buffer(gpu: &Gpu, label: &str, size: u64, usage: BufferUsages) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_layouts_follow_the_formats() {
        let layout = VertexLayout::packed(&[
            VertexFormat::Float32x3,
            VertexFormat::Unorm8x4,
            VertexFormat::Float32,
        ]);
        assert_eq!(layout.stride, 20);
        let places: Vec<_> = layout
            .attributes
            .iter()
            .map(|a| (a.shader_location, a.offset))
            .collect();
        assert_eq!(places, [(0, 0), (1, 12), (2, 16)]);
    }

    #[test]
    fn ranges_clamp_to_the_records() {
        assert_eq!(clamp(&(2..9), &(0..5)), 2..5);
        assert_eq!(clamp(&(0..9), &(3..5)), 3..5);
        assert!(clamp(&(7..9), &(0..5)).is_empty());
        assert!(clamp(&(0..2), &(3..5)).is_empty());
    }

    #[test]
    fn space_is_reused_and_never_handed_out_twice() {
        let mut space = Space::new(64);
        let mut held: Vec<(u32, u32)> = Vec::new();
        let mut random = 7u32;
        for _ in 0..5_000 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let count = random >> 28 | 1;
            if random & 0x100 == 0 && !held.is_empty() {
                let (start, count) = held.swap_remove(random as usize / 512 % held.len());
                space.release(start, count);
            } else if held.len() < 100 {
                let start = space.find(count).unwrap_or_else(|| {
                    space.grow(space.grown(count, u64::MAX).unwrap());
                    space.find(count).unwrap()
                });
                space.take(start, count);
                assert!(start + count <= space.size);
                assert!(
                    held.iter()
                        .all(|&(s, c)| start + count <= s || s + c <= start)
                );
                held.push((start, count));
            }
        }
        for (start, count) in held.drain(..) {
            space.release(start, count);
        }
        assert_eq!(space.free, BTreeMap::from([(0, space.size)]));
        assert!(space.grown(10, u64::from(space.size)).is_ok());
        assert!(space.grown(space.size + 1, u64::from(space.size)).is_err());
    }
}
