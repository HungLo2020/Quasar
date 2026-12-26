//! Batches of small game-written records drawn with the game's own program:
//! CPU-driven billboards, rain and snow, a sky with sun and stars, cloud
//! layers, trails, grass, debug lines.
//!
//! The engine does not know what a record is. The game writes `stride`-byte
//! records into a [`RecordBatch`], and its vertex program reads them from a
//! storage buffer and places the vertices. [`RecordRenderer`] keeps the
//! pipelines and draws any number of batches, programs and record ranges in
//! exactly the order given, into the game's own targets or inside a render
//! pass the game already opened.
//!
//! A record can also place a whole model: indexed triangles in the game's
//! own vertex format ([`RecordVertices::Model`]). Model draws and record
//! draws mix freely in one list.
use super::models::clamp;
use super::pipelines::{Compiled, PipelineMaker, parallel, unknown_program};
use super::*;
use quasar_frame::{BlocksInUse, ProgramBinder, ProgramBindings, StagingBatch};
use std::ops::Range;
use std::sync::Arc;

/// How many vertices a record becomes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordVertices {
    /// One run of vertices: record `vertex_index / n`, corner
    /// `vertex_index % n`. Cheapest for small records such as quads (6).
    Run(u32),
    /// One instance of `n` vertices per record: record `instance_index`.
    Instanced(u32),
    /// A model per record: record `instance_index`. The draw says
    /// which model ([`RecordDraw::models`]), so one program and pipeline
    /// serve models of any size. The topology must be a list.
    Model,
}

/// A game program and its render state ([`RecordRenderer::add_program`]).
///
/// # Bindings
///
/// Group 0 belongs to the batch: binding `0` is the records, a read-only
/// storage buffer, and binding `1` the batch's uniform block
/// ([`RecordBatch::set_uniform`]). Both are visible to both stages. What
/// the draw brings itself follows in groups 1, 2, and so on
/// ([`RecordDraw::bindings`]). GLSL and SPIR-V
/// use the same numbers (`set = 0, binding = 0`).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordProgram {
    pub source: ProgramSource,
    pub vertex_entry: String,
    /// `None`: no fragment stage (a depth-only program).
    pub fragment_entry: Option<String>,
    pub vertices: RecordVertices,
    /// The vertex buffers a [`RecordVertices::Model`] program reads, in the
    /// game's own layout. Leave it empty when the program reads vertices
    /// from a storage buffer by `vertex_index`.
    pub vertex_buffers: Vec<VertexLayout>,
    /// `TriangleList` or `LineList` (or any other list or strip).
    pub topology: PrimitiveTopology,
    /// Blend per colour target, in target order (missing entries: no
    /// blending).
    pub blend: Vec<Option<BlendState>>,
    /// Channels written per colour target (missing entries: all).
    pub color_writes: Vec<ColorWrites>,
    /// Ignored in a pass without a depth attachment, like the next two.
    pub depth_compare: CompareFunction,
    pub depth_write: bool,
    pub depth_bias: DepthBiasState,
    /// Draws only where the pass's stencil says so, or marks where it drew,
    /// or both (`None`: neither). Such a program needs a pass whose depth
    /// format has a stencil. The value compared with and written is
    /// [`RecordDraw::stencil_reference`].
    pub stencil: Option<StencilState>,
    /// Faces culled (`None`: double-sided).
    pub cull: Option<Face>,
    pub front_face: FrontFace,
}

impl RecordProgram {
    /// A program with opaque render state: triangles, no blending, depth
    /// write with `LessEqual`, no culling. The entry points are `vs_main`
    /// and `fs_main` for WGSL and `main` otherwise.
    pub fn new(source: ProgramSource, vertices: RecordVertices) -> Self {
        let (vertex, fragment) = match source.get() {
            ProgramSource::Wgsl(_) => ("vs_main", "fs_main"),
            _ => ("main", "main"),
        };
        Self {
            source,
            vertex_entry: vertex.into(),
            fragment_entry: Some(fragment.into()),
            vertices,
            vertex_buffers: Vec::new(),
            topology: PrimitiveTopology::TriangleList,
            blend: Vec::new(),
            color_writes: Vec::new(),
            depth_compare: CompareFunction::LessEqual,
            depth_write: true,
            depth_bias: DepthBiasState::default(),
            stencil: None,
            cull: None,
            front_face: FrontFace::Ccw,
        }
    }
    /// Marks what it draws: the stencil becomes the draw's
    /// [`RecordDraw::stencil_reference`] there. The mask is often not to be
    /// seen itself: then set [`Self::color_writes`] to
    /// `ColorWrites::empty()` and [`Self::depth_write`] to false.
    pub fn marking_stencil(self) -> Self {
        self.with_stencil(CompareFunction::Always, StencilOperation::Replace)
    }
    /// Draws only where the stencil compares so with the draw's
    /// [`RecordDraw::stencil_reference`]: `Equal` for inside a mask,
    /// `NotEqual` for outside it. Leaves the stencil as it is.
    pub fn where_stencil(self, compare: CompareFunction) -> Self {
        self.with_stencil(compare, StencilOperation::Keep)
    }
    fn with_stencil(mut self, compare: CompareFunction, pass_op: StencilOperation) -> Self {
        let face = StencilFaceState {
            compare,
            fail_op: StencilOperation::Keep,
            depth_fail_op: StencilOperation::Keep,
            pass_op,
        };
        self.stencil = Some(StencilState {
            front: face,
            back: face,
            read_mask: 0xff,
            write_mask: 0xff,
        });
        self
    }
    /// [`Self::new`] from WGSL.
    pub fn wgsl(source: impl Into<String>, vertices: RecordVertices) -> Self {
        Self::new(ProgramSource::Wgsl(source.into()), vertices)
    }
}

/// A program added to a [`RecordRenderer`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RecordProgramId(pub(crate) u64);

/// Records and a uniform block on the GPU, kept across frames.
///
/// Writes go to the GPU at the next queue submission, before its commands.
/// So between two submissions a batch has one content: use one batch per
/// set of records a frame needs (draws can share a batch through record
/// ranges). [`stage`](Self::stage) puts them in command order instead.
pub struct RecordBatch {
    stride: u32,
    records: Vec<u8>,
    /// The bytes of `records` that the buffer doesn't have yet.
    changed: Vec<Range<usize>>,
    uniform: Vec<u8>,
    record_buffer: Buffer,
    uniform_buffer: Buffer,
    layout: BindGroupLayout,
    group: BindGroup,
    uploaded: u64,
}

impl RecordBatch {
    /// Records in the batch.
    pub fn len(&self) -> u32 {
        (self.records.len() / self.stride as usize) as u32
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    /// Bytes per record.
    pub fn stride(&self) -> u32 {
        self.stride
    }
    /// Bytes ever uploaded, records and uniforms.
    pub fn uploaded_bytes(&self) -> u64 {
        self.uploaded
    }
    /// Replaces every record (`records` holds whole ones). The buffer grows
    /// as needed and is reused. Only the parts that differ from the last write
    /// are uploaded, in blocks of 4 KiB. Returns the bytes uploaded.
    pub fn write(&mut self, gpu: &Gpu, records: &[u8]) -> GraphicsResult<usize> {
        let bytes = self.set_records(gpu, records)?;
        for part in self.changed.drain(..) {
            let at = part.start as u64;
            gpu.queue
                .write_buffer(&self.record_buffer, at, &self.records[part]);
        }
        Ok(bytes)
    }
    /// [`Self::write`] through `uploads`, which a frame can share between all
    /// its batches: one upload is cheaper than many.
    ///
    /// The records are in place where the game encodes `uploads`, so do that
    /// before the first pass that draws the batch. Don't mix this with
    /// [`Self::write`] in one frame: that one goes first, whatever the order
    /// of the calls.
    pub fn stage(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        records: &[u8],
    ) -> GraphicsResult<usize> {
        let bytes = self.set_records(gpu, records)?;
        for part in self.changed.drain(..) {
            uploads.write(&self.record_buffer, part.start as u64, &self.records[part]);
        }
        Ok(bytes)
    }
    /// Replaces the uniform block (binding 1): a camera, time, fog. Its
    /// layout is the program's `var<uniform>`; it is padded to 16 bytes.
    /// Contents equal to the last call upload nothing. Returns the bytes
    /// uploaded.
    pub fn set_uniform(&mut self, gpu: &Gpu, block: &[u8]) -> GraphicsResult<usize> {
        let bytes = self.set_block(gpu, block)?;
        if bytes > 0 {
            gpu.queue
                .write_buffer(&self.uniform_buffer, 0, &self.uniform);
        }
        Ok(bytes)
    }
    /// [`Self::set_uniform`] through `uploads`, with the rules of
    /// [`Self::stage`].
    pub fn stage_uniform(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        block: &[u8],
    ) -> GraphicsResult<usize> {
        let bytes = self.set_block(gpu, block)?;
        if bytes > 0 {
            uploads.write(&self.uniform_buffer, 0, &self.uniform);
        }
        Ok(bytes)
    }
    /// Takes new records, makes room for them and lists what
    /// [`changed`](Self::changed). Returns how many bytes that is.
    fn set_records(&mut self, gpu: &Gpu, records: &[u8]) -> GraphicsResult<usize> {
        if !records.len().is_multiple_of(self.stride as usize) {
            return Err(error("records must be a whole number of strides"));
        }
        if records.len() as u64 > self.record_buffer.size() {
            let limit = gpu.device.limits().max_storage_buffer_binding_size;
            if records.len() as u64 > limit {
                return Err(error(
                    "record batch exceeds the device's storage buffer size",
                ));
            }
            let size = (records.len() as u64).next_power_of_two().min(limit & !3);
            self.record_buffer = storage(gpu, size);
            self.bind(gpu);
            // It is empty.
            self.records.clear();
        }
        differences(&self.records, records, &mut self.changed);
        self.records.truncate(records.len());
        let held = self.records.len();
        for part in &self.changed {
            let known = part.start.min(held)..part.end.min(held);
            self.records[known.clone()].copy_from_slice(&records[known]);
        }
        self.records.extend_from_slice(&records[held..]);
        let bytes = self.changed.iter().map(Range::len).sum();
        self.uploaded += bytes as u64;
        Ok(bytes)
    }
    /// The same for the uniform block.
    fn set_block(&mut self, gpu: &Gpu, block: &[u8]) -> GraphicsResult<usize> {
        let mut block = block.to_vec();
        block.resize(block.len().next_multiple_of(16).max(16), 0);
        if self.uniform == block {
            return Ok(0);
        }
        if block.len() as u64 > gpu.device.limits().max_uniform_buffer_binding_size {
            return Err(error("record uniform block exceeds the device's limit"));
        }
        if block.len() as u64 > self.uniform_buffer.size() {
            self.uniform_buffer = uniform(gpu, block.len() as u64);
            self.bind(gpu);
        }
        self.uploaded += block.len() as u64;
        self.uniform = block;
        Ok(self.uniform.len())
    }
    fn bind(&mut self, gpu: &Gpu) {
        self.group = batch_group(gpu, &self.layout, &self.record_buffer, &self.uniform_buffer);
    }
}

/// Lists the parts of `new` that are not the same in `old`.
fn differences(old: &[u8], new: &[u8], parts: &mut Vec<Range<usize>>) {
    /// Bytes compared at once.
    const BLOCK: usize = 4 << 10;
    /// Blocks that are the same but cost less to send along than another
    /// upload would.
    const GAP: usize = 2 * BLOCK;
    parts.clear();
    for (i, block) in new.chunks(BLOCK).enumerate() {
        let start = i * BLOCK;
        let block = start..start + block.len();
        if old.get(block.clone()) == Some(&new[block.clone()]) {
            continue;
        }
        match parts.last_mut() {
            Some(last) if block.start <= last.end + GAP => last.end = block.end,
            _ => parts.push(block),
        }
    }
}

fn storage(gpu: &Gpu, size: u64) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some("records"),
        size,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn uniform(gpu: &Gpu, size: u64) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some("record uniforms"),
        size,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn batch_group(
    gpu: &Gpu,
    layout: &BindGroupLayout,
    records: &Buffer,
    uniform: &Buffer,
) -> BindGroup {
    gpu.device.create_bind_group(&BindGroupDescriptor {
        label: Some("record batch"),
        layout,
        entries: &bind_entries([
            (0, records.as_entire_binding()),
            (1, uniform.as_entire_binding()),
        ]),
    })
}

/// One draw: a range of a batch's records, or models placed by them,
/// through a program.
#[derive(Clone)]
pub struct RecordDraw<'a> {
    pub program: RecordProgramId,
    pub batch: &'a RecordBatch,
    /// Records drawn (clamped to the batch).
    pub records: Range<u32>,
    /// What a [`RecordVertices::Model`] program draws, and `None` for the
    /// others.
    pub models: Option<ModelDraws<'a>>,
    /// The value that [`RecordProgram::stencil`] compares with and writes,
    /// so one program serves many masks.
    pub stencil_reference: u32,
    /// The textures, samplers and buffers that the program uses in groups 1,
    /// 2, and so on.
    pub bindings: Option<&'a ProgramBindings>,
    /// Bind groups that the game made itself, with their layouts, for groups
    /// 1, 2, and so on. [`Self::bindings`] then has the groups after them.
    pub bind_groups: &'a [(BindGroupLayout, BindGroup)],
}

impl<'a> RecordDraw<'a> {
    /// Every record of `batch`, with no bindings of its own.
    pub fn new(program: RecordProgramId, batch: &'a RecordBatch) -> Self {
        Self {
            program,
            batch,
            records: 0..batch.len(),
            models: None,
            stencil_reference: 0,
            bindings: None,
            bind_groups: &[],
        }
    }
    /// Models placed by the records of `batch`, with no bindings of its own.
    pub fn models(
        program: RecordProgramId,
        batch: &'a RecordBatch,
        models: ModelDraws<'a>,
    ) -> Self {
        Self {
            models: Some(models),
            ..Self::new(program, batch)
        }
    }
}

/// The depth attachment of a [`RecordPass`].
#[derive(Clone, Debug)]
pub struct PassDepth {
    pub view: TextureView,
    pub format: TextureFormat,
    /// Clear to this depth first (`None`: keep).
    pub clear: Option<f32>,
    /// Clear the stencil of `format` to this first (`None`: keep, so that a
    /// pass can draw through the mask of the one before it).
    pub clear_stencil: Option<u32>,
}

/// The game's targets for one render pass ([`RecordRenderer::encode`]).
#[derive(Clone, Debug, Default)]
pub struct RecordPass {
    pub label: String,
    /// Colour attachments, `@location` order.
    pub targets: Vec<PassTarget>,
    pub depth: Option<PassDepth>,
}

/// Attachment formats of a render pass, for drawing into one the game
/// opened itself ([`RecordRenderer::draw`]).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PassFormats {
    pub colors: Vec<TextureFormat>,
    pub depth: Option<TextureFormat>,
    /// Samples per pixel (1: no multisampling).
    pub samples: u32,
}

/// What a recording did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecordStats {
    /// Draw calls: one per [`RecordDraw`], or one per model range.
    pub draws: usize,
    /// Records drawn, counted once for each model range that uses them.
    pub records: usize,
    /// Pipelines created: 0 in a steady frame.
    pub pipelines_created: usize,
    /// Bind groups made for [`RecordDraw::bindings`]: 0 in a steady frame.
    pub bind_groups_created: usize,
}

struct ProgramGpu {
    compiled: Arc<Compiled>,
    /// By pass formats and the layouts of the draw's own groups.
    pipelines: Vec<(PassFormats, Vec<BindGroupLayout>, RenderPipeline)>,
}

impl ProgramGpu {
    fn find<'l>(
        &self,
        formats: &PassFormats,
        layouts: impl Iterator<Item = &'l BindGroupLayout> + Clone,
    ) -> Option<usize> {
        self.pipelines
            .iter()
            .position(|(f, l, _)| f == formats && l.iter().eq(layouts.clone()))
    }

    /// Makes a pipeline unless it exists. Returns whether it is new.
    fn pipeline<'l>(
        &mut self,
        gpu: &Gpu,
        maker: &PipelineMaker,
        formats: &PassFormats,
        layouts: impl Iterator<Item = &'l BindGroupLayout> + Clone,
    ) -> GraphicsResult<bool> {
        if self.find(formats, layouts.clone()).is_some() {
            return Ok(false);
        }
        let own: Vec<BindGroupLayout> = layouts.cloned().collect();
        let pipeline = maker.make(gpu, &self.compiled, formats, &own)?;
        self.pipelines.push((formats.clone(), own, pipeline));
        Ok(true)
    }
}

/// Notes what is now bound in slot `i`; whether that is something new.
fn changed<T: Copy + PartialEq>(slots: &mut Vec<Option<T>>, i: usize, value: T) -> bool {
    if slots.len() <= i {
        slots.resize(i + 1, None);
    }
    slots[i].replace(value) != Some(value)
}

/// Draws [`RecordBatch`]es, and models placed by them, with game programs.
///
/// ```no_run
/// use quasar_render_3d::*;
/// # fn frame(gpu: &quasar_frame::Gpu, view: vulkanic_gal::TextureView) -> quasar_frame::GraphicsResult<()> {
/// let mut renderer = RecordRenderer::new(gpu);
/// let program = renderer.add_program(gpu, RecordProgram::wgsl(
///     "@group(0) @binding(0) var<storage, read> stars: array<vec4<f32>>;
///      @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
///          let corner = vec2(f32(i % 3u) - 1.0, f32((i % 3u) & 1u));
///          return vec4(stars[i / 3u].xy + corner * stars[i / 3u].z, 0.0, 1.0);
///      }
///      @fragment fn fs_main() -> @location(0) vec4<f32> { return vec4(1.0); }",
///     RecordVertices::Run(3),
/// ))?;
/// let mut stars = renderer.batch(gpu, 16)?;
/// stars.write(gpu, &[0u8; 160])?;
/// let mut encoder = gpu.encoder("frame");
/// let pass = RecordPass {
///     label: "sky".into(),
///     targets: vec![PassTarget {
///         view,
///         format: vulkanic_gal::TextureFormat::Rgba8Unorm,
///         clear: Some([0.0, 0.0, 0.1, 1.0]),
///     }],
///     depth: None,
/// };
/// renderer.encode(gpu, &mut encoder, &pass, &[RecordDraw::new(program, &stars)])?;
/// # Ok(()) }
/// ```
pub struct RecordRenderer {
    maker: PipelineMaker,
    programs: HashMap<RecordProgramId, ProgramGpu>,
    binder: ProgramBinder,
    /// Where the binder has the bindings of each draw being recorded.
    bound: Vec<Option<usize>>,
}

impl RecordRenderer {
    pub fn new(gpu: &Gpu) -> Self {
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("record batch"),
                entries: &[
                    entry(0, BufferBindingType::Storage { read_only: true }),
                    entry(1, BufferBindingType::Uniform),
                ],
            });
        let maker = PipelineMaker::new(layout);
        Self {
            binder: ProgramBinder::new(maker.layouts.clone()),
            maker,
            programs: HashMap::new(),
            bound: Vec::new(),
        }
    }

    /// Makes later pipelines through a cache of your own instead of the one
    /// that `Gpu::keep_pipelines` keeps by itself.
    pub fn set_pipeline_cache(&mut self, cache: Option<PipelineCache>) {
        self.maker.cache = cache;
    }

    /// An empty batch of `stride`-byte records (a multiple of 4).
    pub fn batch(&self, gpu: &Gpu, stride: u32) -> GraphicsResult<RecordBatch> {
        if stride == 0 || !stride.is_multiple_of(4) {
            return Err(error("record stride must be a positive multiple of 4"));
        }
        let record_buffer = storage(gpu, u64::from(stride).max(256));
        let uniform_buffer = uniform(gpu, 256);
        Ok(RecordBatch {
            stride,
            records: Vec::new(),
            changed: Vec::new(),
            uniform: Vec::new(),
            group: batch_group(gpu, &self.maker.layout, &record_buffer, &uniform_buffer),
            record_buffer,
            uniform_buffer,
            layout: self.maker.layout.clone(),
            uploaded: 0,
        })
    }

    /// Compiles a program. Its pipelines are made the first time a pass
    /// needs them (or by [`Self::warm_up`]) and kept until
    /// [`Self::remove_program`].
    pub fn add_program(
        &mut self,
        gpu: &Gpu,
        program: RecordProgram,
    ) -> GraphicsResult<RecordProgramId> {
        let compiled = Compiled::new(gpu, program)?;
        let id = self.maker.id();
        self.insert(id, Arc::new(compiled));
        Ok(id)
    }

    /// [`Self::add_program`] for many, compiled on all processors. The ids
    /// are in the order given. When one fails, none is added.
    pub fn add_programs(
        &mut self,
        gpu: &Gpu,
        programs: Vec<RecordProgram>,
    ) -> GraphicsResult<Vec<RecordProgramId>> {
        let compiled = parallel(None, programs, |program| Compiled::new(gpu, program))
            .into_iter()
            .collect::<GraphicsResult<Vec<_>>>()?;
        let add = |compiled| {
            let id = self.maker.id();
            self.insert(id, Arc::new(compiled));
            id
        };
        Ok(compiled.into_iter().map(add).collect())
    }

    fn insert(&mut self, id: RecordProgramId, compiled: Arc<Compiled>) {
        let pipelines = Vec::new();
        self.programs.insert(
            id,
            ProgramGpu {
                compiled,
                pipelines,
            },
        );
    }

    /// Forgets a program and its pipelines. Commands already recorded stay
    /// valid.
    pub fn remove_program(&mut self, id: RecordProgramId) -> bool {
        self.programs.remove(&id).is_some()
    }

    /// Makes the pipeline that a pass of `formats` needs for `program` with
    /// these bind group layouts (groups 1, 2, ...), so its first draw does
    /// not stall. Returns whether one was made. For a program drawn with
    /// [`RecordDraw::bindings`] use [`Self::warm_up_all`].
    pub fn warm_up(
        &mut self,
        gpu: &Gpu,
        program: RecordProgramId,
        formats: &PassFormats,
        layouts: &[BindGroupLayout],
    ) -> GraphicsResult<bool> {
        let program = self
            .programs
            .get_mut(&program)
            .ok_or_else(unknown_program)?;
        program.pipeline(gpu, &self.maker, formats, layouts.iter())
    }

    /// [`Self::warm_up`] for many pipelines, made on all processors. Do it
    /// while loading, so that a game with a big set of programs does not
    /// stall on its first frame. Returns how many were made; those that
    /// exist, or are listed twice, are skipped. When one fails, the others
    /// are kept and the first error is returned.
    pub fn warm_up_all(
        &mut self,
        gpu: &Gpu,
        requests: &[PipelineRequest],
    ) -> GraphicsResult<usize> {
        let mut build = self.pipeline_build(gpu);
        for request in requests {
            build.add_pipeline(request.clone());
        }
        let installed = self.install(build.run());
        match installed.failures.into_iter().next() {
            Some(failure) => Err(failure.error),
            None => Ok(installed.pipelines),
        }
    }

    /// Starts a list of programs and pipelines to compile on another thread
    /// while this renderer keeps drawing: a shader set the player just
    /// chose, a level that streams in.
    ///
    /// ```no_run
    /// # use quasar_render_3d::*;
    /// # fn frame(gpu: &quasar_frame::Gpu, renderer: &mut RecordRenderer, glass: RecordProgram, formats: PassFormats) {
    /// let mut build = renderer.pipeline_build(gpu).with_threads(2);
    /// let glass = build.add_program(glass);
    /// build.add_pipeline(PipelineRequest::new(glass, formats));
    /// let worker = std::thread::spawn(|| build.run());
    /// // Draw as usual, and in a later frame:
    /// if worker.is_finished() {
    ///     let installed = renderer.install(worker.join().unwrap());
    ///     for failure in &installed.failures {
    ///         eprintln!("{}", failure.error);
    ///     }
    ///     // `glass` can be drawn with from now on.
    /// }
    /// # }
    /// ```
    pub fn pipeline_build(&self, gpu: &Gpu) -> PipelineBuild {
        let known = self.programs.iter();
        let known = known.map(|(&id, entry)| (id, entry.compiled.clone()));
        let made = self.programs.iter().flat_map(|(&program, entry)| {
            let made = entry.pipelines.iter();
            made.map(move |(formats, layouts, _)| PipelineRequest {
                program,
                formats: formats.clone(),
                layouts: layouts.clone(),
                bindings: ProgramBindings::new(),
            })
        });
        PipelineBuild::new(gpu, self.maker.clone(), known.collect(), made.collect())
    }

    /// Takes in what a build of [`Self::pipeline_build`] made. It compiles
    /// nothing, so it fits between two frames. Pipelines that a draw needed
    /// and made in the meantime are kept as they are, and those of programs
    /// removed in the meantime are dropped.
    pub fn install(&mut self, built: BuiltPipelines) -> Installed {
        let mut installed = Installed {
            programs: built.programs.len(),
            pipelines: 0,
            failures: built.failures,
        };
        for (id, compiled) in built.programs {
            self.insert(id, compiled);
        }
        for (request, pipeline) in built.pipelines {
            let Some(entry) = self.programs.get_mut(&request.program) else {
                continue;
            };
            if entry
                .find(&request.formats, request.layouts.iter())
                .is_none()
            {
                let made = (request.formats, request.layouts, pipeline);
                entry.pipelines.push(made);
                installed.pipelines += 1;
            }
        }
        installed
    }

    fn program(&self, id: RecordProgramId) -> GraphicsResult<&ProgramGpu> {
        self.programs.get(&id).ok_or_else(unknown_program)
    }

    /// Records `draws`, in order, into a render pass the game opened, whose
    /// attachments have `formats`. The pass's bind groups, vertex and index
    /// buffers and pipeline are left changed; its viewport and scissor are not touched.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        pass: &mut vulkanic_gal::RenderPass<'_>,
        formats: &PassFormats,
        draws: &[RecordDraw<'_>],
    ) -> GraphicsResult<RecordStats> {
        let (pipelines_created, blocks) = self.make_ready(gpu, formats, draws)?;
        let mut stats = self.record(pass, formats, draws);
        if let Some(blocks) = blocks {
            pass.on_submitted_work_done(move || drop(blocks));
        }
        stats.pipelines_created = pipelines_created;
        Ok(stats)
    }

    /// Makes the bind groups and pipelines that `draws` need. Returns how
    /// many pipelines are new.
    fn make_ready(
        &mut self,
        gpu: &Gpu,
        formats: &PassFormats,
        draws: &[RecordDraw<'_>],
    ) -> GraphicsResult<(usize, Option<BlocksInUse>)> {
        let mut created = 0;
        self.binder.start();
        self.bound.clear();
        for draw in draws {
            let compiled = &self.program(draw.program)?.compiled;
            let program = &compiled.program;
            match (program.vertices, &draw.models) {
                (RecordVertices::Model, Some(models)) => {
                    let records = clamp(&draw.records, &(0..draw.batch.len()));
                    models.check(&program.vertex_buffers, records)?;
                }
                (RecordVertices::Model, None) => {
                    return Err(error("a model program needs a draw with models"));
                }
                (_, Some(_)) => {
                    return Err(error("only a RecordVertices::Model program draws models"));
                }
                (_, None) => {}
            }
            let bound = match draw.bindings {
                Some(bindings) if !bindings.is_empty() => {
                    let compiled = compiled.clone();
                    let first = 1 + draw.bind_groups.len() as u32;
                    let interface = compiled.interface()?;
                    Some(self.binder.bind(gpu, interface, bindings, first)?)
                }
                _ => None,
            };
            self.bound.push(bound);
            let layouts = Self::layouts(draw, bound, &self.binder);
            let program = self.programs.get_mut(&draw.program).expect("found above");
            created += usize::from(program.pipeline(gpu, &self.maker, formats, layouts)?);
        }
        Ok((created, self.binder.finish(gpu)))
    }

    /// The layouts of a draw's own groups.
    fn layouts<'l>(
        draw: &RecordDraw<'l>,
        bound: Option<usize>,
        binder: &'l ProgramBinder,
    ) -> impl Iterator<Item = &'l BindGroupLayout> + Clone {
        let given = draw.bind_groups.iter().map(|(layout, _)| layout);
        given.chain(
            bound
                .into_iter()
                .flat_map(|i| &binder.bound(i).layouts.groups),
        )
    }

    /// Records draws whose pipelines exist.
    fn record(
        &self,
        pass: &mut vulkanic_gal::RenderPass<'_>,
        formats: &PassFormats,
        draws: &[RecordDraw<'_>],
    ) -> RecordStats {
        let mut stats = RecordStats {
            bind_groups_created: self.binder.bind_groups_created(),
            ..RecordStats::default()
        };
        // Neighbouring draws often share all of these: set what changes.
        let mut bound = None;
        let mut groups: Vec<Option<(&BindGroup, &[DynamicOffset])>> = Vec::new();
        let mut vertices: Vec<Option<&Buffer>> = Vec::new();
        let mut indices = None;
        let mut stencil = None;
        for (draw, ready) in draws.iter().zip(&self.bound) {
            let records = clamp(&draw.records, &(0..draw.batch.len()));
            if records.is_empty() {
                continue;
            }
            let program = &self.programs[&draw.program];
            let layouts = Self::layouts(draw, *ready, &self.binder);
            let index = program.find(formats, layouts).expect("made above");
            if bound != Some((draw.program, index)) {
                pass.set_pipeline(&program.pipelines[index].2);
                bound = Some((draw.program, index));
            }
            let own = draw.bind_groups.iter().map(|(_, group)| (group, &[][..]));
            let bindings = ready.iter().flat_map(|i| &self.binder.bound(*i).groups);
            let own = own.chain(bindings.map(|(group, offsets)| (group, &offsets[..])));
            let batch = std::iter::once((&draw.batch.group, &[][..]));
            for (i, group) in batch.chain(own).enumerate() {
                if changed(&mut groups, i, group) {
                    pass.set_bind_group(i as u32, group.0, group.1);
                }
            }
            let reference = Some(draw.stencil_reference);
            if program.compiled.program.stencil.is_some() && stencil != reference {
                pass.set_stencil_reference(draw.stencil_reference);
                stencil = reference;
            }
            match program.compiled.program.vertices {
                RecordVertices::Run(n) => pass.draw(records.start * n..records.end * n, 0..1),
                RecordVertices::Instanced(n) => pass.draw(0..n, records.clone()),
                RecordVertices::Model => {
                    let models = draw.models.as_ref().expect("checked above");
                    for (i, buffer) in models.vertices.iter().enumerate() {
                        if changed(&mut vertices, i, buffer) {
                            pass.set_vertex_buffer(i as u32, buffer.slice(..));
                        }
                    }
                    let index = models.indices.map(|b| (b, models.index_format));
                    if let Some((buffer, format)) = index
                        && indices != index
                    {
                        pass.set_index_buffer(buffer.slice(..), format);
                        indices = index;
                    }
                    for range in models.ranges {
                        let instances = clamp(&range.instances, &records);
                        if range.indices.is_empty() || instances.is_empty() {
                            continue;
                        }
                        stats.draws += 1;
                        stats.records += instances.len();
                        if index.is_some() {
                            let indices = range.indices.clone();
                            pass.draw_indexed(indices, range.base_vertex, instances);
                        } else {
                            pass.draw(range.vertices().expect("checked above"), instances);
                        }
                    }
                    continue;
                }
            }
            stats.draws += 1;
            stats.records += records.len();
        }
        stats
    }

    /// Records one render pass with `draws`, in order, into the game's
    /// encoder.
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &RecordPass,
        draws: &[RecordDraw<'_>],
    ) -> GraphicsResult<RecordStats> {
        let views = pass.targets.iter().map(|t| &t.view);
        let mut views = views.chain(pass.depth.as_ref().map(|d| &d.view));
        let samples = views
            .next()
            .ok_or_else(|| error("a record pass needs a colour or depth target"))?
            .texture()
            .sample_count();
        let formats = PassFormats {
            colors: pass.targets.iter().map(|t| t.format).collect(),
            depth: pass.depth.as_ref().map(|d| d.format),
            samples,
        };
        if let Some(depth) = &pass.depth
            && depth.clear_stencil.is_some()
            && !depth.format.has_stencil_aspect()
        {
            return Err(error(format!(
                "a pass clears the stencil, but {:?} has none",
                depth.format
            )));
        }
        // Before the pass opens: a failure leaves the encoder usable.
        let (pipelines_created, blocks) = self.make_ready(gpu, &formats, draws)?;
        let colors: Vec<_> = pass.targets.iter().map(|t| Some(t.attachment())).collect();
        let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(&pass.label),
            color_attachments: &colors,
            depth_stencil_attachment: pass.depth.as_ref().map(|depth| {
                RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: depth.format.has_depth_aspect().then(|| Operations {
                        load: depth.clear.map_or(LoadOp::Load, LoadOp::Clear),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: depth.format.has_stencil_aspect().then(|| Operations {
                        load: depth.clear_stencil.map_or(LoadOp::Load, LoadOp::Clear),
                        store: StoreOp::Store,
                    }),
                }
            }),
            ..Default::default()
        });
        let mut stats = self.record(&mut render, &formats, draws);
        if let Some(blocks) = blocks {
            render.on_submitted_work_done(move || drop(blocks));
        }
        stats.pipelines_created = pipelines_created;
        Ok(stats)
    }

    /// [`Self::encode`] into a command buffer of its own.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        pass: &RecordPass,
        draws: &[RecordDraw<'_>],
    ) -> GraphicsResult<(CommandBuffer, RecordStats)> {
        quasar_frame::validation_scope(gpu, || {
            let mut encoder = gpu.encoder(&pass.label);
            let stats = self.encode(gpu, &mut encoder, pass, draws)?;
            Ok((encoder.finish(), stats))
        })?
    }
}
