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
use super::*;
use std::ops::Range;

/// How many vertices a record becomes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordVertices {
    /// One run of vertices: record `vertex_index / n`, corner
    /// `vertex_index % n`. Cheapest for small records such as quads (6).
    Run(u32),
    /// One instance of `n` vertices per record: record `instance_index`.
    Instanced(u32),
}

/// A game program and its render state ([`RecordRenderer::add_program`]).
///
/// # Bindings
///
/// Group 0 belongs to the batch: binding `0` is the records, a read-only
/// storage buffer, and binding `1` the batch's uniform block
/// ([`RecordBatch::set_uniform`]). Both are visible to both stages. The
/// draw's own bind groups follow as groups 1, 2, and so on. GLSL and SPIR-V
/// use the same numbers (`set = 0, binding = 0`).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordProgram {
    pub source: ProgramSource,
    pub vertex_entry: String,
    /// `None`: no fragment stage (a depth-only program).
    pub fragment_entry: Option<String>,
    pub vertices: RecordVertices,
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
            topology: PrimitiveTopology::TriangleList,
            blend: Vec::new(),
            color_writes: Vec::new(),
            depth_compare: CompareFunction::LessEqual,
            depth_write: true,
            depth_bias: DepthBiasState::default(),
            cull: None,
            front_face: FrontFace::Ccw,
        }
    }
    /// [`Self::new`] from WGSL.
    pub fn wgsl(source: impl Into<String>, vertices: RecordVertices) -> Self {
        Self::new(ProgramSource::Wgsl(source.into()), vertices)
    }
}

/// A program added to a [`RecordRenderer`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RecordProgramId(u64);

/// Records and a uniform block on the GPU, kept across frames.
///
/// Writes go to the GPU at the next queue submission, before its commands.
/// So between two submissions a batch has one content: use one batch per
/// set of records a frame needs (draws can share a batch through record
/// ranges).
pub struct RecordBatch {
    stride: u32,
    records: Vec<u8>,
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
    /// as needed and is reused. Contents equal to the last write upload
    /// nothing. Returns the bytes uploaded.
    pub fn write(&mut self, gpu: &Gpu, records: &[u8]) -> GraphicsResult<usize> {
        if !records.len().is_multiple_of(self.stride as usize) {
            return Err(error("records must be a whole number of strides"));
        }
        if self.records == records {
            return Ok(0);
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
        }
        self.records.clear();
        self.records.extend_from_slice(records);
        gpu.queue.write_buffer(&self.record_buffer, 0, records);
        self.uploaded += records.len() as u64;
        Ok(records.len())
    }
    /// Replaces the uniform block (binding 1): a camera, time, fog. Its
    /// layout is the program's `var<uniform>`; it is padded to 16 bytes.
    /// Contents equal to the last call upload nothing. Returns the bytes
    /// uploaded.
    pub fn set_uniform(&mut self, gpu: &Gpu, block: &[u8]) -> GraphicsResult<usize> {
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
        gpu.queue.write_buffer(&self.uniform_buffer, 0, &block);
        self.uploaded += block.len() as u64;
        self.uniform = block;
        Ok(self.uniform.len())
    }
    fn bind(&mut self, gpu: &Gpu) {
        self.group = batch_group(gpu, &self.layout, &self.record_buffer, &self.uniform_buffer);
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

/// One draw: a range of a batch's records through a program.
#[derive(Clone)]
pub struct RecordDraw<'a> {
    pub program: RecordProgramId,
    pub batch: &'a RecordBatch,
    /// Records drawn (clamped to the batch).
    pub records: Range<u32>,
    /// The game's bind groups with their layouts, for groups 1, 2, ...
    pub bind_groups: &'a [(BindGroupLayout, BindGroup)],
}

impl<'a> RecordDraw<'a> {
    /// Every record of `batch`, with no bind groups of its own.
    pub fn new(program: RecordProgramId, batch: &'a RecordBatch) -> Self {
        Self {
            program,
            batch,
            records: 0..batch.len(),
            bind_groups: &[],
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PassFormats {
    pub colors: Vec<TextureFormat>,
    pub depth: Option<TextureFormat>,
    /// Samples per pixel (1: no multisampling).
    pub samples: u32,
}

/// What a recording did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecordStats {
    pub draws: usize,
    pub records: usize,
    /// Pipelines created: 0 in a steady frame.
    pub pipelines_created: usize,
}

struct ProgramGpu {
    program: RecordProgram,
    vertex: ShaderModule,
    fragment: ShaderModule,
    /// By pass formats and the layouts of the draw's own groups.
    pipelines: Vec<(PassFormats, Vec<BindGroupLayout>, RenderPipeline)>,
}

/// Draws [`RecordBatch`]es with game programs.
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
    layout: BindGroupLayout,
    programs: HashMap<RecordProgramId, ProgramGpu>,
    next: u64,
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
        Self {
            layout,
            programs: HashMap::new(),
            next: 1,
        }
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
            uniform: Vec::new(),
            group: batch_group(gpu, &self.layout, &record_buffer, &uniform_buffer),
            record_buffer,
            uniform_buffer,
            layout: self.layout.clone(),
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
        let (RecordVertices::Run(vertices) | RecordVertices::Instanced(vertices)) =
            program.vertices;
        if vertices == 0 {
            return Err(error("a record program needs at least one vertex"));
        }
        let (vertex, fragment) = quasar_frame::validation_scope(gpu, || {
            program.source.compile(gpu, "record program", &[])
        })??;
        let id = RecordProgramId(self.next);
        self.next += 1;
        self.programs.insert(
            id,
            ProgramGpu {
                program,
                vertex,
                fragment,
                pipelines: Vec::new(),
            },
        );
        Ok(id)
    }

    /// Forgets a program and its pipelines. Commands already recorded stay
    /// valid.
    pub fn remove_program(&mut self, id: RecordProgramId) -> bool {
        self.programs.remove(&id).is_some()
    }

    /// Makes the pipeline that a pass of `formats` needs for `program` with
    /// these bind group layouts (groups 1, 2, ...), so its first draw does
    /// not stall. Returns whether one was made.
    pub fn warm_up(
        &mut self,
        gpu: &Gpu,
        program: RecordProgramId,
        formats: &PassFormats,
        layouts: &[BindGroupLayout],
    ) -> GraphicsResult<bool> {
        self.pipeline(gpu, program, formats, &mut layouts.iter())
    }

    fn find<'l>(
        program: &ProgramGpu,
        formats: &PassFormats,
        layouts: impl Iterator<Item = &'l BindGroupLayout> + Clone,
    ) -> Option<usize> {
        program
            .pipelines
            .iter()
            .position(|(f, l, _)| f == formats && l.iter().eq(layouts.clone()))
    }

    fn pipeline<'l>(
        &mut self,
        gpu: &Gpu,
        id: RecordProgramId,
        formats: &PassFormats,
        layouts: &mut (impl Iterator<Item = &'l BindGroupLayout> + Clone),
    ) -> GraphicsResult<bool> {
        let entry = self
            .programs
            .get_mut(&id)
            .ok_or_else(|| error("unknown or removed record program"))?;
        if Self::find(entry, formats, layouts.clone()).is_some() {
            return Ok(false);
        }
        let own: Vec<BindGroupLayout> = layouts.cloned().collect();
        let program = &entry.program;
        let pipeline = quasar_frame::validation_scope(gpu, || {
            let groups: Vec<_> = std::iter::once(&self.layout)
                .chain(&own)
                .map(Some)
                .collect();
            let layout = gpu
                .device
                .create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("records"),
                    bind_group_layouts: &groups,
                    immediate_size: 0,
                });
            let targets: Vec<_> = formats
                .colors
                .iter()
                .enumerate()
                .map(|(i, &format)| {
                    Some(ColorTargetState {
                        format,
                        blend: program.blend.get(i).copied().flatten(),
                        write_mask: program.color_writes.get(i).copied().unwrap_or_default(),
                    })
                })
                .collect();
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("records"),
                    layout: Some(&layout),
                    vertex: VertexState {
                        module: &entry.vertex,
                        entry_point: Some(&program.vertex_entry),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState {
                        topology: program.topology,
                        cull_mode: program.cull,
                        front_face: program.front_face,
                        ..Default::default()
                    },
                    depth_stencil: formats.depth.map(|format| DepthStencilState {
                        format,
                        depth_write_enabled: Some(program.depth_write),
                        depth_compare: Some(program.depth_compare),
                        stencil: Default::default(),
                        bias: program.depth_bias,
                    }),
                    multisample: MultisampleState {
                        count: formats.samples,
                        ..Default::default()
                    },
                    fragment: program.fragment_entry.as_ref().map(|name| FragmentState {
                        module: &entry.fragment,
                        entry_point: Some(name),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        entry.pipelines.push((formats.clone(), own, pipeline));
        Ok(true)
    }

    /// Records `draws`, in order, into a render pass the game opened, whose
    /// attachments have `formats`. The pass's bind groups and pipeline are
    /// left changed; its viewport and scissor are not touched.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        pass: &mut vulkanic_gal::RenderPass<'_>,
        formats: &PassFormats,
        draws: &[RecordDraw<'_>],
    ) -> GraphicsResult<RecordStats> {
        let pipelines_created = self.make_pipelines(gpu, formats, draws)?;
        let mut stats = self.record(pass, formats, draws);
        stats.pipelines_created = pipelines_created;
        Ok(stats)
    }

    fn make_pipelines(
        &mut self,
        gpu: &Gpu,
        formats: &PassFormats,
        draws: &[RecordDraw<'_>],
    ) -> GraphicsResult<usize> {
        let mut created = 0;
        for draw in draws {
            let mut layouts = draw.bind_groups.iter().map(|(layout, _)| layout);
            created += usize::from(self.pipeline(gpu, draw.program, formats, &mut layouts)?);
        }
        Ok(created)
    }

    /// Records draws whose pipelines exist.
    fn record(
        &self,
        pass: &mut vulkanic_gal::RenderPass<'_>,
        formats: &PassFormats,
        draws: &[RecordDraw<'_>],
    ) -> RecordStats {
        let mut stats = RecordStats::default();
        let mut bound = None;
        for draw in draws {
            let end = draw.records.end.min(draw.batch.len());
            let first = draw.records.start.min(end);
            if first == end {
                continue;
            }
            let program = &self.programs[&draw.program];
            let layouts = draw.bind_groups.iter().map(|(layout, _)| layout);
            let index = Self::find(program, formats, layouts).expect("made above");
            if bound != Some((draw.program, index)) {
                pass.set_pipeline(&program.pipelines[index].2);
                bound = Some((draw.program, index));
            }
            pass.set_bind_group(0, &draw.batch.group, &[]);
            for (i, (_, group)) in draw.bind_groups.iter().enumerate() {
                pass.set_bind_group(i as u32 + 1, group, &[]);
            }
            match program.program.vertices {
                RecordVertices::Run(n) => pass.draw(first * n..end * n, 0..1),
                RecordVertices::Instanced(n) => pass.draw(0..n, first..end),
            }
            stats.draws += 1;
            stats.records += (end - first) as usize;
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
        // Before the pass opens: a failure leaves the encoder usable.
        let pipelines_created = self.make_pipelines(gpu, &formats, draws)?;
        let colors: Vec<_> = pass.targets.iter().map(|t| Some(t.attachment())).collect();
        let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(&pass.label),
            color_attachments: &colors,
            depth_stencil_attachment: pass.depth.as_ref().map(|depth| {
                RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(Operations {
                        load: depth.clear.map_or(LoadOp::Load, LoadOp::Clear),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }
            }),
            ..Default::default()
        });
        let mut stats = self.record(&mut render, &formats, draws);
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
