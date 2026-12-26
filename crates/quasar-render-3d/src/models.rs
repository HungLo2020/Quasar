//! Models in the game's own vertex format, drawn by
//! [`RecordRenderer`] next to its record draws.
use super::*;
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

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
    /// Indices drawn, counted from the start of the index buffer. Of models
    /// without indices, the vertices drawn, counted from `base_vertex`.
    pub indices: Range<u32>,
    /// Added to each index. The program's `vertex_index` has it added too.
    pub base_vertex: i32,
    /// The records drawn, one instance each (`instance_index`; clamped to
    /// the draw's [`RecordDraw::records`]).
    pub instances: Range<u32>,
}

impl ModelRange {
    /// What a model without indices draws, counted from the start of the
    /// vertex buffer.
    pub(crate) fn vertices(&self) -> Option<Range<u32>> {
        let from = |at| self.base_vertex.checked_add_unsigned(at);
        let [start, end] = [self.indices.start, self.indices.end].map(from);
        Some(u32::try_from(start?).ok()?..u32::try_from(end?).ok()?)
    }
}

/// The models of a [`RecordDraw`], drawn in the order of `ranges`.
#[derive(Clone, Copy, Debug)]
pub struct ModelDraws<'a> {
    /// One for each of the program's vertex buffers, in order. Empty when
    /// the program reads its vertices from a bind group instead.
    pub vertices: &'a [Buffer],
    /// `None` for models without indices.
    pub indices: Option<&'a Buffer>,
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
        let has_indices = |b| usable(b, BufferUsages::INDEX);
        if !self.indices.is_none_or(has_indices)
            || !self
                .vertices
                .iter()
                .all(|b| usable(b, BufferUsages::VERTEX))
        {
            return Err(error(
                "model buffers need the usages VERTEX and INDEX to be drawn from",
            ));
        }
        let index_bytes = self.index_format.byte_size() as u64;
        let indices = self.indices.map(|b| b.size() / index_bytes);
        let (mut last, mut last_vertex) = (0, 0);
        for range in self.ranges {
            let instances = clamp(&range.instances, &records);
            if range.indices.is_empty() || instances.is_empty() {
                continue;
            }
            match indices {
                Some(count) if u64::from(range.indices.end) > count => {
                    return Err(error(format!(
                        "model range {:?} is outside the index buffer ({count} indices)",
                        range.indices
                    )));
                }
                Some(_) => {}
                None => {
                    let end = range.vertices().ok_or_else(|| {
                        error(format!("model range {range:?} is no range of vertices"))
                    })?;
                    last_vertex = last_vertex.max(end.end);
                }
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
            let (count, what) = match layout.step {
                VertexStepMode::Instance => (last, "instance"),
                VertexStepMode::Vertex => (last_vertex, "vertex"),
            };
            if count > 0 && u64::from(count - 1) * layout.stride + end > buffer.size() {
                return Err(error(format!("a per-{what} buffer is too short")));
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
    /// Where the free run at the end starts, or would.
    fn end(&self) -> u32 {
        let tail = self.free.last_key_value();
        tail.filter(|(start, length)| *start + *length == self.size)
            .map_or(self.size, |(&start, _)| start)
    }
    /// The size that surely has room for `count` more: at least doubled, or
    /// what `limit` allows.
    fn grown(&self, count: u32, limit: u64) -> GraphicsResult<u32> {
        let needed = u64::from(self.end()) + u64::from(count);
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
        self.part(0..u32::MAX, instances)
    }
    /// Some of the model's indices (one of its materials, say), or of its
    /// vertices if it has no indices, drawn for these records of a batch.
    pub fn part(&self, indices: Range<u32>, instances: Range<u32>) -> ModelRange {
        let count = match self.indices {
            0 => self.vertices,
            count => count,
        };
        let indices = clamp(&indices, &(0..count));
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

/// Where the next model goes, and how large the buffers have to be for it.
struct Place {
    model: ModelId,
    /// In vertices and indices. `None`: they stay as they are.
    grown: (Option<u32>, Option<u32>),
}

/// A model on its way to a [`PlacedModels`].
struct Waiting {
    /// The [`ModelChanges`] that it belongs to.
    change: u64,
    model: ModelId,
    vertices: Vec<u8>,
    indices: Vec<u8>,
    /// How large the buffers have to be, in vertices and indices.
    sizes: (u32, u32),
}

/// Room for this many vertices and indices to begin with.
const VERTICES: u32 = 1024;
const INDICES: u32 = 4096;

/// The largest buffer that every device can make.
fn portable_limit() -> u64 {
    Limits::downlevel_defaults().max_buffer_size
}

type Queue = Arc<Mutex<VecDeque<Waiting>>>;

/// The models up to one moment, for the frame that is drawn from them
/// ([`ModelPlacer::changes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelChanges(u64);

/// The half of a [`ModelBuffer`] that adds and removes models, in the thread
/// that makes frames. It needs no graphics card. From [`ModelPlacer::new`], or
/// from [`ModelBuffer::split`].
///
/// The frames that are on their way may be drawn later. So give each one the
/// [`changes`](Self::changes) that it was made with, next to its draws, and
/// [`PlacedModels::apply`] them before it is drawn. As frames are drawn in
/// order, a model that takes the room of a removed one is uploaded after the last
/// frame that shows the old one.
pub struct ModelPlacer {
    stride: u32,
    vertex_space: Space,
    /// `None` for models without indices.
    index_space: Option<Space>,
    /// The device's largest buffer.
    limit: u64,
    models: HashSet<ModelId>,
    next: u64,
    change: u64,
    queue: Queue,
}

impl ModelPlacer {
    /// Both halves of an empty [`ModelBuffer`] for vertices of `stride` bytes
    /// (a multiple of 4), where there is no [`Gpu`] at hand. The first
    /// [`PlacedModels::apply`] makes the buffers.
    ///
    /// They get as large as 256 MiB each, which every device can make. For
    /// more, [split](ModelBuffer::split) a `ModelBuffer`.
    pub fn new(stride: u32) -> GraphicsResult<(Self, PlacedModels)> {
        Self::pair(stride, VERTICES, Some(INDICES), portable_limit())
    }
    /// [`Self::new`] for models that are only vertices.
    pub fn without_indices(stride: u32) -> GraphicsResult<(Self, PlacedModels)> {
        Self::pair(stride, VERTICES, None, portable_limit())
    }

    fn pair(
        stride: u32,
        vertices: u32,
        indices: Option<u32>,
        limit: u64,
    ) -> GraphicsResult<(Self, PlacedModels)> {
        if stride == 0 || !stride.is_multiple_of(4) {
            return Err(error("vertex stride must be a positive multiple of 4"));
        }
        let vertices = vertices.max(1);
        let indices = indices.map(|count| count.max(1));
        if u64::from(vertices) * u64::from(stride) > limit
            || u64::from(indices.unwrap_or(0)) * 4 > limit
        {
            return Err(error("models exceed the device's buffer size"));
        }
        let queue = Queue::default();
        let placer = Self {
            stride,
            vertex_space: Space::new(vertices),
            index_space: indices.map(Space::new),
            limit,
            models: HashSet::new(),
            next: 0,
            change: 0,
            queue: queue.clone(),
        };
        let placed = PlacedModels {
            stride,
            buffers: None,
            sizes: (vertices, indices),
            generation: 0,
            queue,
            ready: VecDeque::new(),
        };
        Ok((placer, placed))
    }

    fn place(&self, vertices: &[u8], indices: &[u32]) -> GraphicsResult<Place> {
        if vertices.is_empty() || !vertices.len().is_multiple_of(self.stride as usize) {
            return Err(error("a model needs a whole number of vertices"));
        }
        let too_many = |_| error("a model has too many vertices or indices");
        let vertex_count =
            u32::try_from(vertices.len() / self.stride as usize).map_err(too_many)?;
        let index_count = u32::try_from(indices.len()).map_err(too_many)?;
        if self.index_space.is_some() == indices.is_empty() {
            return Err(error(match indices.is_empty() {
                true => "a model needs indices, unless its buffer is made `without_indices`",
                false => "these models have no indices",
            }));
        }
        if indices.iter().any(|&index| index >= vertex_count) {
            return Err(error("a model index is outside its vertices"));
        }
        let find = |space: &Space, count, limit| match space.find(count) {
            Some(first) => Ok((first, None)),
            None => {
                let size = space.grown(count, limit)?;
                Ok((space.end(), Some(size)))
            }
        };
        // `base_vertex` is signed.
        let most = (self.limit / u64::from(self.stride)).min(i32::MAX as u64);
        let (first_vertex, more_vertices) = find(&self.vertex_space, vertex_count, most)?;
        let (first_index, more_indices) = match &self.index_space {
            Some(space) => find(space, index_count, self.limit / 4)?,
            None => (0, None),
        };
        Ok(Place {
            model: ModelId {
                first_vertex,
                vertices: vertex_count,
                first_index,
                indices: index_count,
                serial: self.next,
            },
            grown: (more_vertices, more_indices),
        })
    }

    fn take(&mut self, place: &Place) {
        let Place { model, grown } = place;
        for (space, grown, first, count) in [
            (
                Some(&mut self.vertex_space),
                grown.0,
                model.first_vertex,
                model.vertices,
            ),
            (
                self.index_space.as_mut(),
                grown.1,
                model.first_index,
                model.indices,
            ),
        ] {
            let Some(space) = space else { continue };
            if let Some(size) = grown {
                space.grow(size);
            }
            space.take(first, count);
        }
        self.next += 1;
        self.models.insert(*model);
    }

    /// Adds a model: whole vertices, and indices counted from its own first
    /// vertex (none for models [without](ModelBuffer::without_indices)). It can
    /// be drawn in frames that get the [`changes`](Self::changes) from now on.
    pub fn add(&mut self, vertices: Vec<u8>, indices: &[u32]) -> GraphicsResult<ModelId> {
        let place = self.place(&vertices, indices)?;
        self.take(&place);
        let waiting = Waiting {
            change: self.change + 1,
            model: place.model,
            vertices,
            indices: index_bytes(indices),
            sizes: (
                self.vertex_space.size,
                self.index_space.as_ref().map_or(0, |space| space.size),
            ),
        };
        lock(&self.queue).push_back(waiting);
        Ok(place.model)
    }

    /// Frees a model's room for later ones; `false` when it is gone already.
    /// Frames that already have their [`changes`](Self::changes) may still
    /// draw it, others not.
    pub fn remove(&mut self, model: ModelId) -> bool {
        let removed = self.models.remove(&model);
        if removed {
            self.vertex_space
                .release(model.first_vertex, model.vertices);
            if let Some(space) = &mut self.index_space {
                space.release(model.first_index, model.indices);
            }
        }
        removed
    }

    /// What a frame needs whose draws are made now. Put it in the frame's
    /// snapshot.
    pub fn changes(&mut self) -> ModelChanges {
        self.change += 1;
        ModelChanges(self.change)
    }

    /// Models held.
    pub fn len(&self) -> usize {
        self.models.len()
    }
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

fn lock(queue: &Queue) -> std::sync::MutexGuard<'_, VecDeque<Waiting>> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

fn index_bytes(indices: &[u32]) -> Vec<u8> {
    indices.iter().flat_map(|i| i.to_ne_bytes()).collect()
}

struct Buffers {
    vertices: Buffer,
    indices: Option<Buffer>,
}

/// The buffers of a [`ModelBuffer`], for whoever draws from them. From
/// [`ModelBuffer::split`] or [`ModelPlacer::new`], for a thread of its own.
///
/// # Panics
///
/// Those of [`ModelPlacer::new`] have no buffers before the first
/// [`apply`](Self::apply) succeeded. Asking for them, also with
/// [`draws`](Self::draws), panics.
pub struct PlacedModels {
    stride: u32,
    /// `None` until a device is there.
    buffers: Option<Buffers>,
    /// How large they are, in vertices and indices, or will be.
    sizes: (u32, Option<u32>),
    generation: u64,
    queue: Queue,
    /// Out of the queue, but not uploaded yet.
    ready: VecDeque<Waiting>,
}

impl PlacedModels {
    /// Uploads the models that a frame needs. Call it before the frame is
    /// drawn, for frames in the order they were made. The changes of a frame
    /// that was never drawn come with the next one's.
    pub fn apply(&mut self, gpu: &Gpu, changes: ModelChanges) -> GraphicsResult<()> {
        {
            let mut queue = lock(&self.queue);
            let count = queue.partition_point(|waiting| waiting.change <= changes.0);
            self.ready.extend(queue.drain(..count));
        }
        let (mut vertices, mut indices) = self.sizes;
        if let Some(last) = self.ready.back() {
            vertices = vertices.max(last.sizes.0);
            indices = indices.map(|count| count.max(last.sizes.1));
        }
        self.resize(gpu, (vertices, indices))?;
        for waiting in std::mem::take(&mut self.ready) {
            self.write(gpu, &waiting.model, &waiting.vertices, &waiting.indices);
        }
        Ok(())
    }

    /// Makes the buffers, or replaces those that are smaller than this by larger
    /// ones with the same contents. After an error they are as before.
    fn resize(&mut self, gpu: &Gpu, sizes: (u32, Option<u32>)) -> GraphicsResult<()> {
        if self.buffers.is_some() && sizes == self.sizes {
            return Ok(());
        }
        let old = self.buffers.as_ref();
        let vertices = old.map(|b| &b.vertices).filter(|_| sizes.0 == self.sizes.0);
        let indices = old.and_then(|b| b.indices.as_ref());
        let indices = indices.filter(|_| sizes.1 == self.sizes.1);
        let new = quasar_frame::validation_scope(gpu, || Buffers {
            vertices: vertices
                .cloned()
                .unwrap_or_else(|| vertex_buffer(gpu, self.stride, sizes.0)),
            indices: sizes.1.map(|count| {
                let same = indices.cloned();
                same.unwrap_or_else(|| index_buffer(gpu, count))
            }),
        })?;
        if let Some(old) = old {
            let mut encoder = gpu.encoder("grow models");
            let pairs = [
                (Some(&old.vertices), Some(&new.vertices)),
                (old.indices.as_ref(), new.indices.as_ref()),
            ];
            for (old, new) in pairs {
                if let (Some(old), Some(new)) = (old, new)
                    && old != new
                {
                    encoder.copy_buffer_to_buffer(old, 0, new, 0, old.size());
                }
            }
            gpu.queue.submit([encoder.finish()]);
            self.generation += 1;
        }
        self.buffers = Some(new);
        self.sizes = sizes;
        Ok(())
    }

    fn write(&self, gpu: &Gpu, model: &ModelId, vertices: &[u8], indices: &[u8]) {
        let buffers = self.buffers();
        let at = u64::from(model.first_vertex) * u64::from(self.stride);
        gpu.queue.write_buffer(&buffers.vertices, at, vertices);
        if let Some(buffer) = &buffers.indices {
            let at = u64::from(model.first_index) * 4;
            gpu.queue.write_buffer(buffer, at, indices);
        }
    }

    fn buffers(&self) -> &Buffers {
        let buffers = self.buffers.as_ref();
        buffers.expect("call `PlacedModels::apply` before drawing the first frame")
    }

    /// Draws `ranges` out of these buffers, through a program with one
    /// vertex buffer. For a program that reads them as a storage buffer, set
    /// [`ModelDraws::vertices`] to `&[]`.
    pub fn draws<'a>(&'a self, ranges: &'a [ModelRange]) -> ModelDraws<'a> {
        let buffers = self.buffers();
        ModelDraws {
            vertices: std::slice::from_ref(&buffers.vertices),
            indices: buffers.indices.as_ref(),
            index_format: IndexFormat::Uint32,
            ranges,
        }
    }
    /// Every model's vertices; also usable as a storage buffer.
    pub fn vertex_buffer(&self) -> &Buffer {
        &self.buffers().vertices
    }
    /// Every model's indices (`u32`), if they have any.
    pub fn index_buffer(&self) -> Option<&Buffer> {
        self.buffers().indices.as_ref()
    }
    /// Changes when the buffers were replaced by larger ones: bind groups
    /// made with [`Self::vertex_buffer`] must then be made again. Models
    /// keep their place, and frames that were submitted keep the old buffers.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// Many models of one vertex format in one vertex and one index buffer, so
/// that drawing different ones needs no buffer switch.
///
/// Programs read the vertices through a [`VertexLayout`], or from a storage
/// buffer: bind [`vertex_buffer`](PlacedModels::vertex_buffer) in a group of the
/// draw and index it with `vertex_index`.
///
/// A game that draws on another thread than it makes its models in
/// [splits](Self::split) it, or begins with the halves
/// ([`ModelPlacer::new`]).
pub struct ModelBuffer {
    placer: ModelPlacer,
    placed: PlacedModels,
}

/// What can be drawn: the buffers.
impl std::ops::Deref for ModelBuffer {
    type Target = PlacedModels;

    fn deref(&self) -> &PlacedModels {
        &self.placed
    }
}

impl ModelBuffer {
    /// An empty one for vertices of `stride` bytes (a multiple of 4).
    pub fn new(gpu: &Gpu, stride: u32) -> GraphicsResult<Self> {
        Self::with_capacity(gpu, stride, VERTICES, INDICES)
    }
    /// One with room for this many vertices and indices. It grows as needed.
    pub fn with_capacity(
        gpu: &Gpu,
        stride: u32,
        vertices: u32,
        indices: u32,
    ) -> GraphicsResult<Self> {
        Self::make(gpu, stride, vertices, Some(indices))
    }
    /// One for models that are only vertices, such as triangles that a program
    /// reads from a storage buffer, with room for this many. It grows as
    /// needed.
    pub fn without_indices(gpu: &Gpu, stride: u32, vertices: u32) -> GraphicsResult<Self> {
        Self::make(gpu, stride, vertices, None)
    }

    fn make(gpu: &Gpu, stride: u32, vertices: u32, indices: Option<u32>) -> GraphicsResult<Self> {
        let limit = gpu.device.limits().max_buffer_size;
        let (placer, mut placed) = ModelPlacer::pair(stride, vertices, indices, limit)?;
        placed.resize(gpu, placed.sizes)?;
        Ok(Self { placer, placed })
    }

    /// Uploads a model: whole vertices, and indices counted from its own
    /// first vertex. When the buffers have no room left they are replaced
    /// by larger ones with the same contents
    /// ([`generation`](PlacedModels::generation)).
    pub fn add(&mut self, gpu: &Gpu, vertices: &[u8], indices: &[u32]) -> GraphicsResult<ModelId> {
        // The buffers first, so that a failure changes nothing.
        let place = self.placer.place(vertices, indices)?;
        let held = self.placed.sizes;
        let sizes = (place.grown.0.unwrap_or(held.0), place.grown.1.or(held.1));
        self.placed.resize(gpu, sizes)?;
        self.placer.take(&place);
        self.placed
            .write(gpu, &place.model, vertices, &index_bytes(indices));
        Ok(place.model)
    }

    /// Frees a model's room for later ones; `false` when it is gone already.
    /// Do it after submitting the frames that draw it: a model added in its
    /// place is uploaded before any commands submitted later.
    pub fn remove(&mut self, model: ModelId) -> bool {
        self.placer.remove(model)
    }

    /// For a game that makes frames in one thread and draws them in another,
    /// as with a submit thread: the first half stays, the second goes where the
    /// frames are drawn. The models in it stay.
    pub fn split(self) -> (ModelPlacer, PlacedModels) {
        (self.placer, self.placed)
    }

    /// Models held.
    pub fn len(&self) -> usize {
        self.placer.len()
    }
    pub fn is_empty(&self) -> bool {
        self.placer.is_empty()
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
