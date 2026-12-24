use crate::canvas::{MAX_QUADS, MaskId, QuadMask};
use crate::{
    BlendMode, Canvas, CustomPass, DisplayOptions, Filter, PixelState, Rect, Sprite, TextureId,
    Textures, Transform2D, Viewport,
};
use quasar_frame::{
    CompletionPolicy, FrameReport, FrameSurface, Gpu, GraphicsResult, OffscreenTarget,
    RenderTarget, StagingBatch, TextureDesc, error, rgba8_texture, texture_2d,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use vulkanic_gal as gpu;
use vulkanic_gal::util::DeviceExt;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentOutcome {
    Presented,
    Deferred,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicTexture {
    id: TextureId,
    size: (u32, u32),
}
impl DynamicTexture {
    pub fn id(self) -> TextureId {
        self.id
    }
    pub fn size(self) -> (u32, u32) {
        self.size
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadOp {
    Clear,
    Load,
}
#[derive(Debug, Default, Clone, Copy)]
pub struct RenderStats {
    pub quads: usize,
    pub batches: usize,
    pub geometry_upload_bytes: usize,
    pub texture_upload_bytes: usize,
}
/// Bytes of instance data per quad.
const QUAD_BYTES: usize = 96;
/// Bytes of the per-frame uniform.
const FRAME_BYTES: u64 = 64;
/// What a [`CustomPass`] recorder gets: the encoder the 2D quads are being
/// recorded into, with every quad before the pass already recorded and
/// none after it. Record native render passes into `encoder`; load (do not
/// clear) `target` to keep the 2D pixels under them.
pub struct CustomPassContext<'a> {
    pub gpu: &'a Gpu,
    pub pass: &'a CustomPass,
    pub encoder: &'a mut gpu::CommandEncoder,
    pub target: &'a RenderTarget,
    /// Where the canvas lands in `target`.
    pub viewport: Viewport,
    /// The canvas size in pixels.
    pub canvas: (u32, u32),
    /// The canvas size in logical units ([`Canvas::extent`]).
    pub extent: [f32; 2],
}
impl CustomPassContext<'_> {
    /// Logical canvas units to target pixels.
    pub fn canvas_to_target(&self) -> Transform2D {
        Transform2D::scale(
            self.viewport.width as f32 / self.extent[0],
            self.viewport.height as f32 / self.extent[1],
        )
        .then(Transform2D::translation(
            self.viewport.x as f32,
            self.viewport.y as f32,
        ))
    }
    /// The caller's local space (the 2D transform when the pass was
    /// recorded) to target pixels.
    pub fn local_to_target(&self) -> Transform2D {
        self.pass.transform.then(self.canvas_to_target())
    }
    /// The caller's local space to the screen, for passes that take a matrix.
    #[cfg(feature = "lights")]
    pub fn local_to_clip(&self) -> quasar_math::Mat4 {
        let to = self.local_to_target();
        let (x, y) = (
            2.0 / self.target.width as f32,
            -2.0 / self.target.height as f32,
        );
        quasar_math::Mat4::from_cols_array_2d(&[
            [to.x[0] * x, to.x[1] * y, 0.0, 0.0],
            [to.y[0] * x, to.y[1] * y, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [
                to.translation[0] * x - 1.0,
                to.translation[1] * y + 1.0,
                0.5,
                1.0,
            ],
        ])
    }
    /// The pass clip as a target scissor rectangle `(x, y, width, height)`,
    /// covering the pixels whose centres are inside the clip (the same
    /// pixels a 2D quad under that clip can touch). `None` when empty.
    pub fn scissor(&self) -> Option<(u32, u32, u32, u32)> {
        let to = self.canvas_to_target();
        let [x0, y0] = to.point([self.pass.clip.x, self.pass.clip.y]);
        let [x1, y1] = to.point([
            self.pass.clip.x + self.pass.clip.width,
            self.pass.clip.y + self.pass.clip.height,
        ]);
        let edge = |v: f32, max: u32| ((v - 0.5).ceil().max(0.0) as u32).min(max);
        let (x0, x1) = (edge(x0, self.target.width), edge(x1, self.target.width));
        let (y0, y1) = (edge(y0, self.target.height), edge(y1, self.target.height));
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
    }
}
/// Records a canvas's custom passes. See [`RenderState2D::prepare_with`].
pub type PassRecorder<'r> = dyn FnMut(CustomPassContext<'_>) -> GraphicsResult<()> + 'r;
fn blend_state(blend: BlendMode) -> Option<gpu::BlendState> {
    use crate::{BlendComponent, BlendFactor as F, BlendOperation as Op};
    let factor = |f: F| match f {
        F::Zero => gpu::BlendFactor::Zero,
        F::One => gpu::BlendFactor::One,
        F::Src => gpu::BlendFactor::Src,
        F::OneMinusSrc => gpu::BlendFactor::OneMinusSrc,
        F::SrcAlpha => gpu::BlendFactor::SrcAlpha,
        F::OneMinusSrcAlpha => gpu::BlendFactor::OneMinusSrcAlpha,
        F::Dst => gpu::BlendFactor::Dst,
        F::OneMinusDst => gpu::BlendFactor::OneMinusDst,
        F::DstAlpha => gpu::BlendFactor::DstAlpha,
        F::OneMinusDstAlpha => gpu::BlendFactor::OneMinusDstAlpha,
    };
    let component = |c: BlendComponent| {
        let operation = match c.operation {
            Op::Add => gpu::BlendOperation::Add,
            Op::Subtract => gpu::BlendOperation::Subtract,
            Op::ReverseSubtract => gpu::BlendOperation::ReverseSubtract,
            Op::Min => gpu::BlendOperation::Min,
            Op::Max => gpu::BlendOperation::Max,
        };
        // Min and Max require One factors.
        let (src, dst) = match c.operation {
            Op::Min | Op::Max => (F::One, F::One),
            _ => (c.src_factor, c.dst_factor),
        };
        gpu::BlendComponent {
            src_factor: factor(src),
            dst_factor: factor(dst),
            operation,
        }
    };
    blend.factors().map(|f| gpu::BlendState {
        color: component(f.color),
        alpha: component(f.alpha),
    })
}
fn pack_color(c: crate::Color) -> u32 {
    u32::from_le_bytes(c.0)
}
/// A native, single-use command buffer. Upstream wgpu retains its referenced resources.
pub struct Prepared2D {
    pub commands: gpu::CommandBuffer,
    pub stats: RenderStats,
}
/// The kind of render pass that a [`PreparedCanvas`] is drawn into. The pass
/// has one color attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanvasTarget {
    pub format: gpu::TextureFormat,
    /// Its size in pixels.
    pub size: (u32, u32),
    /// The format of the depth attachment, if the pass has one. The canvas
    /// neither reads nor writes it.
    pub depth: Option<gpu::TextureFormat>,
    pub samples: u32,
}
impl CanvasTarget {
    /// Without depth, one sample for each pixel.
    pub fn new(format: gpu::TextureFormat, size: (u32, u32)) -> Self {
        Self {
            format,
            size,
            depth: None,
            samples: 1,
        }
    }
}
/// A canvas on the graphics card, from [`RenderState2D::prepare_canvas`].
pub struct PreparedCanvas {
    quads: gpu::Buffer,
    frame: gpu::Buffer,
    group: gpu::BindGroup,
    draws: Vec<Draw>,
    images: Vec<(TextureId, u64)>,
    stats: RenderStats,
    target: CanvasTarget,
    options: DisplayOptions,
}
impl PreparedCanvas {
    /// Draws it into `pass`, over what is there. This only binds and draws. The
    /// pass's viewport and scissor should cover the whole target, as they do
    /// unless the game set others. Bind groups 0 and 1 and the pipeline are
    /// different afterwards.
    pub fn draw(&self, pass: &mut gpu::RenderPass<'_>) {
        draw(pass, &self.group, &self.draws);
    }
    /// What it was prepared for.
    pub fn target(&self) -> CanvasTarget {
        self.target
    }
    /// What preparing or updating it last took.
    pub fn stats(&self) -> RenderStats {
        self.stats
    }
}
fn draw(pass: &mut gpu::RenderPass<'_>, geometry: &gpu::BindGroup, draws: &[Draw]) {
    pass.set_bind_group(0, geometry, &[]);
    for draw in draws {
        pass.set_pipeline(&draw.pipeline);
        pass.set_stencil_reference(draw.reference);
        pass.set_bind_group(1, &draw.images, &[]);
        pass.draw(0..6, draw.quads.clone());
    }
}
struct TextureGpu {
    view: gpu::TextureView,
    /// No two that one renderer makes have the same number.
    number: u64,
    dynamic: bool,
    initialized: bool,
}
// Reference and alpha/index effects are dynamic draw data, not pipeline state.
fn pipeline_pixels(p: PixelState) -> PixelState {
    PixelState {
        read_mask: p.read_mask,
        write_mask: p.write_mask,
        color_write: p.color_write,
        ..Default::default()
    }
}
/// What a pipeline has to know of a pass: format, depth format and samples.
type Attachments = (gpu::TextureFormat, Option<gpu::TextureFormat>, u32);
/// For canvases that use pixel masks.
const STENCIL: gpu::TextureFormat = gpu::TextureFormat::Depth24PlusStencil8;
/// Quads that one call draws, with all it takes.
struct Draw {
    pipeline: gpu::RenderPipeline,
    images: gpu::BindGroup,
    reference: u32,
    quads: std::ops::Range<u32>,
}
/// A checked canvas as bytes and draws, for one kind of target.
struct Packed {
    quads: Vec<u8>,
    frame: Vec<u8>,
    batches: Vec<Batch>,
    draws: Vec<Draw>,
    viewport: Viewport,
    /// Whether it uses pixel masks.
    masked: bool,
}
struct Batch {
    texture: TextureId,
    palette: TextureId,
    mask: TextureId,
    pixels: PixelState,
    blend: BlendMode,
    linear: bool,
    first: u32,
    count: u32,
}
/// Image, palette, mask and whether the sampler is linear.
type BindingKey = (TextureId, TextureId, TextureId, bool);
/// The most combinations of images that are kept from one frame to the next.
const MAX_BINDINGS: usize = 4096;
type PipelineKey = (Attachments, PixelState, BlendMode);
/// Draws canvases, with what it keeps on the graphics card for that. Use one
/// for each [`Textures`] store: it forgets every image that the store it draws
/// from doesn't have.
pub struct RenderState2D {
    layout: gpu::PipelineLayout,
    geometry_layout: gpu::BindGroupLayout,
    image_layout: gpu::BindGroupLayout,
    shader: gpu::ShaderModule,
    pipelines: HashMap<PipelineKey, gpu::RenderPipeline>,
    images: BTreeMap<TextureId, TextureGpu>,
    pending: BTreeMap<TextureId, Vec<u8>>,
    bindings: HashMap<BindingKey, gpu::BindGroup>,
    /// [`Textures::revision`] that `images` was last checked against.
    checked: Option<u64>,
    samplers: [gpu::Sampler; 2],
    masks: HashMap<(u32, u32), gpu::Texture>,
    /// [`TextureGpu::number`] of the last one.
    last_number: u64,
    stats: RenderStats,
    geometry: Option<gpu::Buffer>,
    viewport_buffer: Option<gpu::Buffer>,
    geometry_group: Option<gpu::BindGroup>,
    released: bool,
}
impl RenderState2D {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let device = &gpu.device;
        if device.limits().max_storage_buffers_per_shader_stage < 1
            || device.limits().max_bind_groups < 2
        {
            return Err(error(
                "2D rendering requires vertex storage buffers and two bind groups",
            ));
        }
        let geometry_layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("2D geometry"),
            entries: &[
                gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: gpu::BindingType::Buffer {
                        ty: gpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: gpu::BindingType::Buffer {
                        ty: gpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let image_layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("2D images"),
            entries: &[
                gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: gpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Sampler(gpu::SamplerBindingType::Filtering),
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                gpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: gpu::ShaderStages::FRAGMENT,
                    ty: gpu::BindingType::Texture {
                        sample_type: gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
            label: Some("2D"),
            bind_group_layouts: &[Some(&geometry_layout), Some(&image_layout)],
            immediate_size: 0,
        });
        let shader = quasar_frame::validation_scope(gpu, || {
            device.create_shader_module(gpu::ShaderModuleDescriptor {
                label: Some("2D WGSL"),
                source: gpu::ShaderSource::Wgsl(include_str!("quad.wgsl").into()),
            })
        })?;
        let samplers = [gpu::FilterMode::Nearest, gpu::FilterMode::Linear].map(|filter| {
            device.create_sampler(&gpu::SamplerDescriptor {
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        });
        Ok(Self {
            layout,
            geometry_layout,
            image_layout,
            shader,
            samplers,
            pipelines: HashMap::new(),
            images: BTreeMap::new(),
            pending: BTreeMap::new(),
            bindings: HashMap::new(),
            checked: None,
            masks: HashMap::new(),
            last_number: 0,
            stats: RenderStats::default(),
            geometry: None,
            viewport_buffer: None,
            geometry_group: None,
            released: false,
        })
    }
    pub fn stats(&self) -> RenderStats {
        self.stats
    }
    pub fn dynamic_texture_count(&self) -> usize {
        self.images.values().filter(|t| t.dynamic).count()
    }
    /// The native view retains the caller's texture; no resource copy or second device.
    pub fn register_texture(
        &mut self,
        gpu: &Gpu,
        assets: &mut Textures,
        view: &gpu::TextureView,
    ) -> GraphicsResult<TextureId> {
        self.register(gpu, assets, view, false)
    }
    /// [`Self::register_texture`] for a single-channel `R8Unorm` view whose
    /// red channel is coverage (a glyph atlas): it draws as white with that
    /// alpha, with every filter, like a
    /// [`CoverageImage`](crate::CoverageImage).
    pub fn register_coverage_texture(
        &mut self,
        gpu: &Gpu,
        assets: &mut Textures,
        view: &gpu::TextureView,
    ) -> GraphicsResult<TextureId> {
        self.register(gpu, assets, view, true)
    }
    fn register(
        &mut self,
        gpu: &Gpu,
        assets: &mut Textures,
        view: &gpu::TextureView,
        coverage: bool,
    ) -> GraphicsResult<TextureId> {
        if self.released {
            return Err(error("2D renderer released"));
        }
        let texture = view.texture();
        if texture.dimension() != gpu::TextureDimension::D2
            || texture.depth_or_array_layers() != 1
            || !texture
                .usage()
                .contains(gpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(error(
                "shared image requires a sampled single-layer texture",
            ));
        }
        let format = texture.format();
        if coverage && format != gpu::TextureFormat::R8Unorm {
            return Err(error("a coverage texture must be R8Unorm"));
        }
        if !coverage
            && !matches!(
                format,
                gpu::TextureFormat::Rgba8Unorm
                    | gpu::TextureFormat::Bgra8Unorm
                    | gpu::TextureFormat::Rgba8UnormSrgb
                    | gpu::TextureFormat::Bgra8UnormSrgb
            )
        {
            return Err(error(
                "shared image must be RGBA8/BGRA8 (register R8Unorm coverage with \
                 register_coverage_texture)",
            ));
        }
        quasar_frame::validation_scope(gpu, || {
            gpu.device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("validate shared image"),
                layout: &self.image_layout,
                entries: &[
                    gpu::BindGroupEntry {
                        binding: 0,
                        resource: gpu::BindingResource::TextureView(view),
                    },
                    gpu::BindGroupEntry {
                        binding: 1,
                        resource: gpu::BindingResource::Sampler(&self.samplers[0]),
                    },
                    gpu::BindGroupEntry {
                        binding: 2,
                        resource: gpu::BindingResource::TextureView(view),
                    },
                    gpu::BindGroupEntry {
                        binding: 3,
                        resource: gpu::BindingResource::TextureView(view),
                    },
                ],
            })
        })?;
        let id = assets
            .declare(texture.width(), texture.height(), coverage)
            .map_err(error)?;
        let number = self.next_number();
        self.images.insert(
            id,
            TextureGpu {
                view: view.clone(),
                number,
                dynamic: false,
                initialized: true,
            },
        );
        Ok(id)
    }
    fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }
    /// Forgets a texture from [`Self::register_texture`] (for example a
    /// render target that was resized). Frames already prepared keep the
    /// view alive until the GPU is done with them.
    pub fn unregister_texture(
        &mut self,
        assets: &mut Textures,
        id: TextureId,
    ) -> GraphicsResult<()> {
        if !self.images.get(&id).is_some_and(|t| !t.dynamic) {
            return Err(error("unknown registered texture"));
        }
        self.images.remove(&id);
        assets.remove(id);
        self.unbind(id);
        Ok(())
    }
    pub fn create_dynamic_texture(
        &mut self,
        gpu: &Gpu,
        assets: &mut Textures,
        width: u32,
        height: u32,
    ) -> GraphicsResult<DynamicTexture> {
        if self.released {
            return Err(error("2D renderer released"));
        }
        let texture = texture_2d(
            &gpu.device,
            "2D dynamic",
            width,
            height,
            gpu::TextureFormat::Rgba8Unorm,
            gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_DST,
        )?;
        let id = assets.declare_external(width, height).map_err(error)?;
        let number = self.next_number();
        self.images.insert(
            id,
            TextureGpu {
                view: texture.create_view(&Default::default()),
                number,
                dynamic: true,
                initialized: false,
            },
        );
        Ok(DynamicTexture {
            id,
            size: (width, height),
        })
    }
    pub fn update_dynamic_texture(
        &mut self,
        texture: DynamicTexture,
        rgba: &[u8],
    ) -> GraphicsResult<()> {
        self.update_dynamic_texture_owned(texture, rgba.to_vec())
    }
    pub fn update_dynamic_texture_owned(
        &mut self,
        texture: DynamicTexture,
        rgba: Vec<u8>,
    ) -> GraphicsResult<()> {
        if !self.images.get(&texture.id).is_some_and(|t| t.dynamic)
            || rgba.len() as u64 != u64::from(texture.size.0) * u64::from(texture.size.1) * 4
        {
            return Err(error("invalid dynamic texture or pixel length"));
        }
        self.pending.insert(texture.id, rgba);
        Ok(())
    }
    pub fn destroy_dynamic_texture(
        &mut self,
        _gpu: &Gpu,
        assets: &mut Textures,
        texture: DynamicTexture,
    ) -> GraphicsResult<()> {
        if !self.images.get(&texture.id).is_some_and(|t| t.dynamic) {
            return Err(error("unknown dynamic texture"));
        }
        self.images.remove(&texture.id);
        self.pending.remove(&texture.id);
        assets.remove(texture.id);
        self.unbind(texture.id);
        Ok(())
    }
    fn image(&mut self, gpu: &Gpu, assets: &Textures, id: TextureId) -> GraphicsResult<()> {
        if let Some(pixels) = self.pending.remove(&id) {
            // Immutable generations preserve queued and abandoned prepared frames.
            let (width, height) = assets
                .dimensions(id)
                .ok_or_else(|| error("missing dynamic texture metadata"))?;
            let (_, view) = rgba8_texture(gpu, "2D dynamic generation", width, height, &pixels)?;
            self.stats.texture_upload_bytes += pixels.len();
            let number = self.next_number();
            self.images.insert(
                id,
                TextureGpu {
                    view,
                    number,
                    dynamic: true,
                    initialized: true,
                },
            );
            self.unbind(id);
        }
        if let Some(texture) = self.images.get(&id) {
            return if texture.initialized {
                Ok(())
            } else {
                Err(error("dynamic texture must be updated before drawing"))
            };
        }
        let image = assets
            .texels(id)
            .ok_or_else(|| error("missing texture or unregistered external image"))?;
        let format = if image.bytes == 1 {
            gpu::TextureFormat::R8Unorm
        } else {
            gpu::TextureFormat::Rgba8Unorm
        };
        let size = (image.width, image.height);
        let texture =
            TextureDesc::new("2D immutable image", format, size).filled(gpu, image.data)?;
        self.stats.texture_upload_bytes += image.data.len();
        let number = self.next_number();
        self.images.insert(
            id,
            TextureGpu {
                view: texture.create_view(&Default::default()),
                number,
                dynamic: false,
                initialized: true,
            },
        );
        Ok(())
    }
    fn pipeline(
        &mut self,
        gpu: &Gpu,
        attachments: Attachments,
        pixels: PixelState,
        blend: BlendMode,
    ) -> GraphicsResult<()> {
        let pixels = pipeline_pixels(pixels);
        let key = (attachments, pixels, blend);
        let (format, depth, samples) = attachments;
        if self.pipelines.contains_key(&key) {
            return Ok(());
        }
        if self.pipelines.len() >= 256 {
            return Err(error(
                "2D pipeline state budget exceeded in one preparation",
            ));
        }
        let face = gpu::StencilFaceState {
            compare: if pixels.read_mask != 0 {
                gpu::CompareFunction::Equal
            } else {
                gpu::CompareFunction::Always
            },
            pass_op: if pixels.write_mask != 0 {
                gpu::StencilOperation::Replace
            } else {
                gpu::StencilOperation::Keep
            },
            ..Default::default()
        };
        let pipeline = quasar_frame::validation_scope(gpu, || {
            gpu.device
                .create_render_pipeline(&gpu::RenderPipelineDescriptor {
                    label: Some("2D pipeline"),
                    layout: Some(&self.layout),
                    vertex: gpu::VertexState {
                        module: &self.shader,
                        entry_point: Some("vertex"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: gpu::PrimitiveState {
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: depth.map(|format| gpu::DepthStencilState {
                        format,
                        depth_write_enabled: format.has_depth_aspect().then_some(false),
                        depth_compare: format
                            .has_depth_aspect()
                            .then_some(gpu::CompareFunction::Always),
                        stencil: gpu::StencilState {
                            front: face,
                            back: face,
                            read_mask: u32::from(pixels.read_mask),
                            write_mask: u32::from(pixels.write_mask),
                        },
                        bias: Default::default(),
                    }),
                    multisample: gpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(gpu::FragmentState {
                        module: &self.shader,
                        entry_point: Some("fragment"),
                        compilation_options: Default::default(),
                        targets: &[Some(gpu::ColorTargetState {
                            format,
                            blend: blend_state(blend),
                            write_mask: if pixels.color_write {
                                gpu::ColorWrites::ALL
                            } else {
                                gpu::ColorWrites::empty()
                            },
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        self.pipelines.insert(key, pipeline);
        Ok(())
    }
    /// Records the canvas. Custom passes in it are skipped; use
    /// [`Self::prepare_with`] to draw them.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        canvas: &Canvas,
        assets: &Textures,
        target: &RenderTarget,
        options: DisplayOptions,
        load: LoadOp,
    ) -> GraphicsResult<Prepared2D> {
        self.prepare_with(gpu, canvas, assets, target, options, load, &mut |_| Ok(()))
    }
    /// Records the canvas, calling `record` at each of its custom passes in
    /// draw order, between the quads before and after it. The 2D render
    /// pass is ended before each call and resumed (loading colour and
    /// stencil) after it.
    #[allow(
        clippy::too_many_arguments,
        reason = "prepare's arguments plus the recorder"
    )]
    pub fn prepare_with(
        &mut self,
        gpu: &Gpu,
        canvas: &Canvas,
        assets: &Textures,
        target: &RenderTarget,
        options: DisplayOptions,
        load: LoadOp,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<Prepared2D> {
        quasar_frame::validation_scope(gpu, || {
            let mut encoder = gpu.encoder("2D drawing");
            let stats = self.encode_inner(
                gpu,
                &mut encoder,
                canvas,
                assets,
                target,
                options,
                load,
                record,
            )?;
            Ok(Prepared2D {
                commands: encoder.finish(),
                stats,
            })
        })?
    }
    /// [`Self::prepare_with`] into the caller's own `encoder`, for a game
    /// that draws its UI in the middle of a frame it records itself: no
    /// command buffer of its own, and no boundary around it.
    ///
    /// The uploads are copies in the same encoder, so the canvas draws after
    /// what `encoder` already holds and before what is recorded next, and
    /// several canvases can go into one encoder. No render pass may be open
    /// on `encoder`. After an error the encoder may hold part of the canvas:
    /// drop it. Validation errors in recorded commands surface when the
    /// caller finishes the encoder.
    #[allow(clippy::too_many_arguments, reason = "prepare_with's plus the encoder")]
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut gpu::CommandEncoder,
        canvas: &Canvas,
        assets: &Textures,
        target: &RenderTarget,
        options: DisplayOptions,
        load: LoadOp,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<RenderStats> {
        quasar_frame::validation_scope(gpu, || {
            self.encode_inner(gpu, encoder, canvas, assets, target, options, load, record)
        })?
    }
    /// Forgets what was bound together with an image.
    fn unbind(&mut self, id: TextureId) {
        self.bindings
            .retain(|(image, palette, mask, _), _| ![*image, *palette, *mask].contains(&id));
    }
    /// Drops cached images `assets` no longer holds. Only looks again after
    /// `assets` changed.
    fn forget_removed(&mut self, assets: &Textures) {
        if self.checked == Some(assets.revision()) {
            return;
        }
        self.checked = Some(assets.revision());
        let before = self.images.len();
        self.images.retain(|id, _| assets.dimensions(*id).is_some());
        if self.images.len() != before {
            let images = &self.images;
            self.bindings.retain(|(image, palette, mask, _), _| {
                [image, palette, mask]
                    .iter()
                    .all(|id| images.contains_key(id))
            });
        }
    }
    /// Checks the canvas and gets everything ready that its draws take, apart
    /// from the buffers.
    fn pack(
        &mut self,
        gpu: &Gpu,
        canvas: &Canvas,
        assets: &Textures,
        target: &CanvasTarget,
        options: DisplayOptions,
    ) -> GraphicsResult<Packed> {
        if self.released {
            return Err(error("2D renderer released"));
        }
        options.validate().map_err(error)?;
        if canvas.quads.len() > MAX_QUADS
            || (canvas.quads.len().max(1) * QUAD_BYTES) as u64
                > gpu.device.limits().max_storage_buffer_binding_size
        {
            return Err(error("2D quad budget exceeded"));
        }
        let viewport = Viewport::calculate((canvas.width, canvas.height), target.size, options)
            .ok_or_else(|| error("invalid 2D viewport"))?;
        let unknown = |m: &QuadMask| assets.dimensions(m.texture).is_none() || !m.finite();
        if canvas.masks.iter().any(unknown) {
            return Err(error("missing or nonfinite mask"));
        }
        for q in &canvas.quads {
            if assets.dimensions(q.texture).is_none()
                || q.palette.is_some_and(|p| {
                    assets.dimensions(p.texture) != Some((256, 1)) || assets.is_coverage(p.texture)
                })
            {
                return Err(error("missing image or invalid 256x1 palette"));
            }
            if q.origin
                .iter()
                .chain(&q.x)
                .chain(&q.y)
                .any(|f| !f.is_finite())
            {
                return Err(error("nonfinite quad geometry"));
            }
        }
        if canvas.passes.windows(2).any(|w| w[0].at > w[1].at)
            || canvas
                .passes
                .last()
                .is_some_and(|p| p.at > canvas.quads.len())
        {
            return Err(error("custom passes out of draw order"));
        }
        self.forget_removed(assets);
        self.stats = RenderStats {
            quads: canvas.quads.len(),
            ..Default::default()
        };
        let mut data = Vec::with_capacity(canvas.quads.len() * QUAD_BYTES);
        let mut batches: Vec<Batch> = Vec::new();
        let mut next_pass = 0;
        for (index, q) in canvas.quads.iter().enumerate() {
            // Custom passes end batches, so each batch is in one segment.
            let mut split = false;
            while canvas.passes.get(next_pass).is_some_and(|p| p.at <= index) {
                split = true;
                next_pass += 1;
            }
            let image = assets.dimensions(q.texture).unwrap();
            let filter = match q.palette {
                Some(_) => Filter::Nearest,
                None => q.filter.unwrap_or(options.filter),
            };
            // `linear` picks the sampler; bit 19 samples at the solved
            // coordinate (linear), bit 20 at the interpolated one.
            let linear = matches!(filter, Filter::Linear | Filter::LinearSampled);
            let interpolated = matches!(filter, Filter::NearestSampled | Filter::LinearSampled);
            // Bit 22: the source is normalized already.
            let normalized = q.source_uv.filter(|_| interpolated);
            let source = normalized.unwrap_or_else(|| q.texels(image));
            let flags = u32::from(q.palette.is_some())
                | (u32::from(linear && !interpolated) << 19)
                | (u32::from(interpolated) << 20)
                | (u32::from(q.palette.is_none() && assets.is_coverage(q.texture)) << 21)
                | (u32::from(normalized.is_some()) << 22)
                | (q.palette
                    .and_then(|p| p.transparent_index)
                    .map_or(0, |i| u32::from(i) + 1)
                    << 1)
                | (q.pixels.exclude_index.map_or(0, |i| u32::from(i) + 1) << 10);
            let mask = q
                .mask
                .map(|MaskId(i)| (i, canvas.masks[i as usize].texture));
            let masking = mask.map_or(0, |(i, texture)| {
                (u32::from(assets.is_coverage(texture)) << 12) | ((i + 1) << 16)
            });
            let values = [
                q.origin[0],
                q.origin[1],
                q.x[0],
                q.x[1],
                q.y[0],
                q.y[1],
                f32::from_bits(flags),
                f32::from_bits(
                    u32::from(q.pixels.alpha_min)
                        | (u32::from(q.pixels.discard_zero_alpha) << 8)
                        | ((q.blend.weight() as u32) << 9)
                        | masking,
                ),
                source.x,
                source.y,
                source.width,
                source.height,
                q.color.0[0] as f32 / 255.,
                q.color.0[1] as f32 / 255.,
                q.color.0[2] as f32 / 255.,
                q.color.0[3] as f32 / 255.,
                q.clip.x,
                q.clip.y,
                q.clip.x + q.clip.width,
                q.clip.y + q.clip.height,
            ];
            data.extend(values.into_iter().flat_map(f32::to_ne_bytes));
            let corners = q.corners.map_or([u32::MAX; 4], |c| c.map(pack_color));
            data.extend(corners.into_iter().flat_map(u32::to_ne_bytes));
            let palette = q.palette.map_or(q.texture, |p| p.texture);
            let mask = mask.map_or(q.texture, |(_, texture)| texture);
            if !split
                && let Some(b) = batches.last_mut()
                && b.texture == q.texture
                && b.blend == q.blend
                && b.palette == palette
                && b.mask == mask
                && b.pixels == q.pixels
                && b.linear == linear
            {
                b.count += 1;
            } else {
                batches.push(Batch {
                    texture: q.texture,
                    palette,
                    mask,
                    pixels: q.pixels,
                    blend: q.blend,
                    linear,
                    first: index as u32,
                    count: 1,
                });
            }
        }
        let entries = canvas.quads.len() + canvas.masks.len();
        if canvas.masks.len() > usize::from(u16::MAX)
            || (entries * QUAD_BYTES) as u64 > gpu.device.limits().max_storage_buffer_binding_size
        {
            return Err(error("2D mask budget exceeded"));
        }
        for mask in &canvas.masks {
            let image = assets.dimensions(mask.texture).unwrap();
            let source = mask.source_in(image);
            let mut entry = [0f32; QUAD_BYTES / 4];
            entry[..2].copy_from_slice(&mask.origin);
            entry[2..4].copy_from_slice(&mask.x);
            entry[4..6].copy_from_slice(&mask.y);
            entry[8..12].copy_from_slice(&[source.x, source.y, source.width, source.height]);
            data.extend(entry.into_iter().flat_map(f32::to_ne_bytes));
        }
        self.stats.geometry_upload_bytes = data.len();
        self.stats.batches = batches.len();
        let masked = batches
            .iter()
            .any(|b| b.pixels.read_mask != 0 || b.pixels.write_mask != 0);
        let depth = if masked { Some(STENCIL) } else { target.depth };
        let attachments = (target.format, depth, target.samples);
        let key = |b: &Batch| (attachments, pipeline_pixels(b.pixels), b.blend);
        // A steady frame has every pipeline: nothing to count or evict.
        if batches
            .iter()
            .any(|b| !self.pipelines.contains_key(&key(b)))
        {
            let required: HashSet<_> = batches.iter().map(key).collect();
            if required.len() > 256 {
                return Err(error(
                    "2D pipeline state budget exceeded in one preparation",
                ));
            }
            let missing = required
                .iter()
                .filter(|key| !self.pipelines.contains_key(key))
                .count();
            if self.pipelines.len() + missing > 256 {
                self.pipelines.retain(|key, _| required.contains(key));
            }
        }
        for b in &batches {
            self.image(gpu, assets, b.texture)?;
            self.image(gpu, assets, b.palette)?;
            self.image(gpu, assets, b.mask)?;
            self.pipeline(gpu, attachments, b.pixels, b.blend)?;
        }
        for b in &batches {
            let a = &self.images[&b.texture].view;
            let p = &self.images[&b.palette].view;
            let m = &self.images[&b.mask].view;
            let key = (b.texture, b.palette, b.mask, b.linear);
            self.bindings.entry(key).or_insert_with(|| {
                gpu.device.create_bind_group(&gpu::BindGroupDescriptor {
                    label: Some("2D images"),
                    layout: &self.image_layout,
                    entries: &[
                        gpu::BindGroupEntry {
                            binding: 0,
                            resource: gpu::BindingResource::TextureView(a),
                        },
                        gpu::BindGroupEntry {
                            binding: 1,
                            resource: gpu::BindingResource::Sampler(
                                &self.samplers[usize::from(b.linear)],
                            ),
                        },
                        gpu::BindGroupEntry {
                            binding: 2,
                            resource: gpu::BindingResource::TextureView(p),
                        },
                        gpu::BindGroupEntry {
                            binding: 3,
                            resource: gpu::BindingResource::TextureView(m),
                        },
                    ],
                })
            });
        }
        if self.bindings.len() > MAX_BINDINGS {
            let used: HashSet<_> = batches
                .iter()
                .map(|b| (b.texture, b.palette, b.mask, b.linear))
                .collect();
            self.bindings.retain(|key, _| used.contains(key));
            if self.bindings.len() > MAX_BINDINGS {
                return Err(error("2D image binding budget exceeded"));
            }
        }
        if data.is_empty() {
            data.resize(QUAD_BYTES, 0);
        }
        // The sampled filters compute clip positions from pixels when the
        // canvas maps one-to-one onto the target. A projected canvas that
        // covers its target does so from units, for every quad.
        let extent = canvas.extent();
        let projected =
            canvas.projection().is_some() && (viewport.width, viewport.height) == target.size;
        let clip_extent = if projected {
            (extent[0], extent[1])
        } else if canvas.projection().is_none()
            && (canvas.width, canvas.height) == (viewport.width, viewport.height)
        {
            (target.size.0 as f32, target.size.1 as f32)
        } else {
            (0., 0.)
        };
        let uniform: [f32; 12] = [
            extent[0],
            extent[1],
            extent[0] / viewport.width as f32,
            extent[1] / viewport.height as f32,
            viewport.x as f32 / target.size.0 as f32,
            viewport.y as f32 / target.size.1 as f32,
            viewport.width as f32 / target.size.0 as f32,
            viewport.height as f32 / target.size.1 as f32,
            viewport.x as f32,
            viewport.y as f32,
            clip_extent.0,
            clip_extent.1,
        ];
        let mut frame_data: Vec<_> = uniform.into_iter().flat_map(f32::to_ne_bytes).collect();
        let order = [
            canvas.quad_vertex_order().packed(),
            u32::from(projected),
            canvas.quads.len() as u32,
            0,
        ];
        frame_data.extend(order.into_iter().flat_map(u32::to_ne_bytes));
        let draws = batches.iter().map(|b| Draw {
            pipeline: self.pipelines[&key(b)].clone(),
            images: self.bindings[&(b.texture, b.palette, b.mask, b.linear)].clone(),
            reference: u32::from(b.pixels.reference),
            quads: b.first..b.first + b.count,
        });
        Ok(Packed {
            draws: draws.collect(),
            quads: data,
            frame: frame_data,
            batches,
            viewport,
            masked,
        })
    }
    fn geometry_group(
        &self,
        gpu: &Gpu,
        quads: &gpu::Buffer,
        frame: &gpu::Buffer,
    ) -> gpu::BindGroup {
        gpu.device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("2D geometry"),
            layout: &self.geometry_layout,
            entries: &quasar_frame::bind_entries([
                (0, quads.as_entire_binding()),
                (1, frame.as_entire_binding()),
            ]),
        })
    }
    /// Gets `canvas` ready to be drawn into render passes of the game, as often
    /// as it stays the same: it keeps its quads on the graphics card. Draw it
    /// with [`PreparedCanvas::draw`], and change it with
    /// [`Self::update_canvas`].
    ///
    /// `options` place it in a target of `target.size`; for another size it
    /// has to be prepared again. Its clear color isn't used. Custom passes and
    /// pixel masks ([`PixelState`]) are errors, because they need passes of
    /// their own: [`Self::encode`] has them.
    pub fn prepare_canvas(
        &mut self,
        gpu: &Gpu,
        canvas: &Canvas,
        assets: &Textures,
        target: CanvasTarget,
        options: DisplayOptions,
    ) -> GraphicsResult<PreparedCanvas> {
        quasar_frame::validation_scope(gpu, || {
            let packed = self.pack_shared(gpu, canvas, assets, &target, options)?;
            let filled = |label, contents: &[u8], usage| {
                (gpu.device).create_buffer_init(&gpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: usage | gpu::BufferUsages::COPY_DST,
                })
            };
            let quads = filled("2D canvas", &packed.quads, gpu::BufferUsages::STORAGE);
            let frame = filled("2D viewport", &packed.frame, gpu::BufferUsages::UNIFORM);
            Ok(PreparedCanvas {
                group: self.geometry_group(gpu, &quads, &frame),
                images: self.numbers(&packed.batches),
                draws: packed.draws,
                stats: self.stats,
                quads,
                frame,
                target,
                options,
            })
        })?
    }
    /// Makes `prepared` show `canvas` instead of what it had. The new quads go
    /// into `uploads`: encode them before the pass that draws it. Frames
    /// recorded earlier keep what they show. After an error `prepared` is as it
    /// was.
    pub fn update_canvas(
        &mut self,
        gpu: &Gpu,
        prepared: &mut PreparedCanvas,
        canvas: &Canvas,
        assets: &Textures,
        uploads: &mut StagingBatch,
    ) -> GraphicsResult<()> {
        quasar_frame::validation_scope(gpu, || {
            let (target, options) = (prepared.target, prepared.options);
            let packed = self.pack_shared(gpu, canvas, assets, &target, options)?;
            let mut quads = Some(prepared.quads.clone());
            let size = packed.quads.len() as u64;
            let usage = gpu::BufferUsages::STORAGE;
            if quasar_frame::grow_buffer(gpu, &mut quads, "2D canvas", size, usage)?
                && let Some(quads) = quads
            {
                prepared.group = self.geometry_group(gpu, &quads, &prepared.frame);
                prepared.quads = quads;
            }
            uploads.write(&prepared.quads, 0, &packed.quads);
            uploads.write(&prepared.frame, 0, &packed.frame);
            prepared.images = self.numbers(&packed.batches);
            prepared.draws = packed.draws;
            prepared.stats = self.stats;
            Ok(())
        })?
    }
    /// Whether `prepared` still has the right images. It doesn't after one of
    /// them was removed, or a dynamic texture got new pixels: then update it or
    /// prepare it again. What a game renders into a [registered
    /// texture](Self::register_texture) always shows.
    pub fn is_current(&self, prepared: &PreparedCanvas, assets: &Textures) -> bool {
        prepared.images.iter().all(|(id, number)| {
            self.images.get(id).is_some_and(|i| i.number == *number)
                && !self.pending.contains_key(id)
                && assets.dimensions(*id).is_some()
        })
    }
    /// [`Self::pack`] for a pass that the game shares.
    fn pack_shared(
        &mut self,
        gpu: &Gpu,
        canvas: &Canvas,
        assets: &Textures,
        target: &CanvasTarget,
        options: DisplayOptions,
    ) -> GraphicsResult<Packed> {
        if !canvas.passes.is_empty() || canvas.uses_pixel_masks() {
            return Err(error(
                "a prepared canvas can't have custom passes or pixel masks: use encode",
            ));
        }
        self.pack(gpu, canvas, assets, target, options)
    }
    /// The images of `batches`, each once, and their numbers.
    fn numbers(&self, batches: &[Batch]) -> Vec<(TextureId, u64)> {
        let ids = batches.iter().flat_map(|b| [b.texture, b.palette, b.mask]);
        let ids: std::collections::BTreeSet<_> = ids.collect();
        ids.into_iter()
            .map(|id| (id, self.images[&id].number))
            .collect()
    }
    #[allow(clippy::too_many_arguments, reason = "encode's arguments")]
    fn encode_inner(
        &mut self,
        gpu: &Gpu,
        encoder: &mut gpu::CommandEncoder,
        canvas: &Canvas,
        assets: &Textures,
        target: &RenderTarget,
        options: DisplayOptions,
        load: LoadOp,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<RenderStats> {
        let kind = CanvasTarget {
            depth: None,
            ..CanvasTarget::new(target.format, target.size())
        };
        let packed = self.pack(gpu, canvas, assets, &kind, options)?;
        let Packed {
            quads: mut data,
            frame: frame_data,
            batches,
            draws,
            viewport,
            masked,
        } = packed;
        let geometry_size = data.len() as u64;
        let geometry_changed = quasar_frame::grow_buffer(
            gpu,
            &mut self.geometry,
            "2D quads",
            geometry_size,
            gpu::BufferUsages::STORAGE,
        )?;
        let viewport_changed = quasar_frame::grow_buffer(
            gpu,
            &mut self.viewport_buffer,
            "2D viewport",
            FRAME_BYTES,
            gpu::BufferUsages::UNIFORM,
        )?;
        data.extend_from_slice(&frame_data);
        let upload = quasar_frame::staging_buffer(gpu, "2D frame upload", &data);
        encoder.copy_buffer_to_buffer(
            &upload,
            0,
            self.geometry.as_ref().unwrap(),
            0,
            geometry_size,
        );
        encoder.copy_buffer_to_buffer(
            &upload,
            geometry_size,
            self.viewport_buffer.as_ref().unwrap(),
            0,
            FRAME_BYTES,
        );
        if geometry_changed || viewport_changed || self.geometry_group.is_none() {
            let quads = self.geometry.as_ref().unwrap();
            let frame = self.viewport_buffer.as_ref().unwrap();
            self.geometry_group = Some(self.geometry_group(gpu, quads, frame));
        }
        let geometry_group = self.geometry_group.as_ref().unwrap();
        let mask = if masked {
            if self.masks.len() >= 8 && !self.masks.contains_key(&target.size()) {
                self.masks.clear();
            }
            if let std::collections::hash_map::Entry::Vacant(e) = self.masks.entry(target.size()) {
                e.insert(texture_2d(
                    &gpu.device,
                    "2D stencil",
                    target.width,
                    target.height,
                    gpu::TextureFormat::Depth24PlusStencil8,
                    gpu::TextureUsages::RENDER_ATTACHMENT,
                )?);
            }
            Some(self.masks[&target.size()].create_view(&Default::default()))
        } else {
            None
        };
        let clear = canvas.clear.0.map(|c| f64::from(c) / 255.);
        let segments = canvas.passes.len() + 1;
        let mut next_batch = 0;
        for segment in 0..segments {
            let end = canvas
                .passes
                .get(segment)
                .map_or(canvas.quads.len(), |p| p.at);
            let first = next_batch;
            while batches
                .get(next_batch)
                .is_some_and(|b| (b.first as usize) < end)
            {
                next_batch += 1;
            }
            // The first segment always runs, to clear; later ones only draw.
            if segment == 0 || next_batch > first {
                let color = [Some(gpu::RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: match (segment, load) {
                            (0, LoadOp::Clear) => gpu::LoadOp::Clear(gpu::Color {
                                r: clear[0],
                                g: clear[1],
                                b: clear[2],
                                a: clear[3],
                            }),
                            _ => gpu::LoadOp::Load,
                        },
                        store: gpu::StoreOp::Store,
                    },
                })];
                let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                    label: Some("2D"),
                    color_attachments: &color,
                    depth_stencil_attachment: mask.as_ref().map(|view| {
                        gpu::RenderPassDepthStencilAttachment {
                            view,
                            depth_ops: None,
                            stencil_ops: Some(gpu::Operations {
                                load: if segment == 0 {
                                    gpu::LoadOp::Clear(0)
                                } else {
                                    gpu::LoadOp::Load
                                },
                                store: if segment + 1 < segments {
                                    gpu::StoreOp::Store
                                } else {
                                    gpu::StoreOp::Discard
                                },
                            }),
                        }
                    }),
                    ..Default::default()
                });
                draw(&mut pass, geometry_group, &draws[first..next_batch]);
            }
            if let Some(custom) = canvas.passes.get(segment) {
                record(CustomPassContext {
                    gpu,
                    pass: custom,
                    encoder: &mut *encoder,
                    target,
                    viewport,
                    canvas: (canvas.width, canvas.height),
                    extent: canvas.extent(),
                })?;
            }
        }
        Ok(self.stats)
    }
    pub fn release_targets(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.masks.clear();
        Ok(())
    }
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.geometry_group = None;
        self.geometry = None;
        self.viewport_buffer = None;
        self.released = true;
        self.images.clear();
        self.bindings.clear();
        self.pending.clear();
        self.masks.clear();
        self.pipelines.clear();
        Ok(())
    }
}

pub struct Renderer2D {
    pub gpu: Gpu,
    pub state: RenderState2D,
    surface: Option<FrameSurface>,
    options: DisplayOptions,
    overlap: bool,
    report: FrameReport,
    device_name: String,
}
impl Renderer2D {
    pub fn headless() -> GraphicsResult<Self> {
        Self::from_gpu(Gpu::headless()?)
    }
    pub fn from_gpu(gpu: Gpu) -> GraphicsResult<Self> {
        let state = RenderState2D::new(&gpu)?;
        let device_name = gpu.adapter.get_info().name;
        Ok(Self {
            gpu,
            state,
            surface: None,
            options: DisplayOptions::default(),
            overlap: false,
            report: FrameReport::default(),
            device_name,
        })
    }
    pub fn for_window<W>(
        window: Arc<W>,
        size: (u32, u32),
        options: DisplayOptions,
    ) -> GraphicsResult<Self>
    where
        W: gpu::DisplayAndWindowHandle + std::fmt::Debug + Send + Sync + 'static,
    {
        let (gpu, surface) = FrameSurface::for_window(window, size.0, size.1)?;
        let mut r = Self::from_gpu(gpu)?;
        r.set_options(options)?;
        r.surface = Some(surface);
        Ok(r)
    }
    pub fn options(&self) -> DisplayOptions {
        self.options
    }
    pub fn set_options(&mut self, options: DisplayOptions) -> GraphicsResult<()> {
        options.validate().map_err(error)?;
        self.options = options;
        Ok(())
    }
    pub fn set_frame_overlap(&mut self, enabled: bool) {
        self.overlap = enabled;
    }
    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some(surface) = &mut self.surface {
            surface.resize(width, height);
        }
    }
    pub fn stats(&self) -> RenderStats {
        self.state.stats()
    }
    pub fn frame_report(&self) -> &FrameReport {
        &self.report
    }
    pub fn device_name(&self) -> &str {
        &self.device_name
    }
    pub fn backend_info(&self) -> gpu::AdapterInfo {
        self.gpu.adapter.get_info()
    }
    pub fn viewport(&self, canvas: &Canvas) -> Option<Viewport> {
        Viewport::calculate(
            (canvas.width, canvas.height),
            self.surface
                .as_ref()
                .map_or((canvas.width, canvas.height), FrameSurface::size),
            self.options,
        )
    }
    pub fn present(
        &mut self,
        canvas: &Canvas,
        textures: &Textures,
    ) -> GraphicsResult<PresentOutcome> {
        self.present_uploaded(canvas, textures, |_| Ok(None), &mut |_| Ok(()))
    }
    /// [`Self::present`], calling `record` at each custom pass.
    pub fn present_with(
        &mut self,
        canvas: &Canvas,
        textures: &Textures,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<PresentOutcome> {
        self.present_uploaded(canvas, textures, |_| Ok(None), record)
    }
    fn present_uploaded(
        &mut self,
        canvas: &Canvas,
        textures: &Textures,
        upload: impl FnOnce(&Gpu) -> GraphicsResult<Option<gpu::CommandBuffer>>,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<PresentOutcome> {
        let surface = self
            .surface
            .as_mut()
            .ok_or_else(|| error("renderer has no presentation surface"))?;
        let Some(frame) = surface.acquire(&self.gpu)? else {
            return Ok(PresentOutcome::Deferred);
        };
        let prepare_start = std::time::Instant::now();
        let mut commands: Vec<_> = upload(&self.gpu)?.into_iter().collect();
        let prepared = self.state.prepare_with(
            &self.gpu,
            canvas,
            textures,
            &frame.target,
            self.options,
            LoadOp::Clear,
            record,
        )?;
        commands.push(prepared.commands);
        let prepare_nanos = quasar_frame::nanos(prepare_start.elapsed());
        self.report = surface.present(
            &self.gpu,
            frame,
            commands,
            if self.overlap {
                CompletionPolicy::Poll
            } else {
                CompletionPolicy::Wait
            },
        )?;
        self.report.prepare_nanos = prepare_nanos;
        Ok(PresentOutcome::Presented)
    }
    pub fn render_to_image(
        &mut self,
        canvas: &Canvas,
        textures: &Textures,
    ) -> GraphicsResult<Vec<u8>> {
        self.image_uploaded(canvas, textures, |_| Ok(None), &mut |_| Ok(()))
    }
    /// [`Self::render_to_image`], calling `record` at each custom pass. The
    /// target is RGBA8 at the canvas size.
    pub fn render_to_image_with(
        &mut self,
        canvas: &Canvas,
        textures: &Textures,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<Vec<u8>> {
        self.image_uploaded(canvas, textures, |_| Ok(None), record)
    }
    fn image_uploaded(
        &mut self,
        canvas: &Canvas,
        textures: &Textures,
        upload: impl FnOnce(&Gpu) -> GraphicsResult<Option<gpu::CommandBuffer>>,
        record: &mut PassRecorder<'_>,
    ) -> GraphicsResult<Vec<u8>> {
        let target = OffscreenTarget::new(&self.gpu, canvas.width, canvas.height)?;
        let image = target.render(&self.gpu, |gpu, target| {
            let mut commands: Vec<_> = upload(gpu)?.into_iter().collect();
            commands.push(
                self.state
                    .prepare_with(
                        gpu,
                        canvas,
                        textures,
                        target,
                        self.options,
                        LoadOp::Clear,
                        record,
                    )?
                    .commands,
            );
            Ok(commands)
        })?;
        self.report = image.profile;
        Ok(image.rgba)
    }
    pub fn dynamic_texture_count(&self) -> usize {
        self.state.dynamic_texture_count()
    }
    pub fn create_dynamic_texture(
        &mut self,
        assets: &mut Textures,
        width: u32,
        height: u32,
    ) -> GraphicsResult<DynamicTexture> {
        self.state
            .create_dynamic_texture(&self.gpu, assets, width, height)
    }
    pub fn update_dynamic_texture(&mut self, t: DynamicTexture, rgba: &[u8]) -> GraphicsResult<()> {
        self.state.update_dynamic_texture(t, rgba)
    }
    pub fn update_dynamic_texture_owned(
        &mut self,
        t: DynamicTexture,
        rgba: Vec<u8>,
    ) -> GraphicsResult<()> {
        self.state.update_dynamic_texture_owned(t, rgba)
    }
    pub fn destroy_dynamic_texture(
        &mut self,
        assets: &mut Textures,
        t: DynamicTexture,
    ) -> GraphicsResult<()> {
        self.state.destroy_dynamic_texture(&self.gpu, assets, t)
    }
}
pub struct FramebufferPresenter {
    pub renderer: Renderer2D,
    source: (u32, u32),
    textures: Textures,
    texture: gpu::Texture,
    canvas: Canvas,
}
impl FramebufferPresenter {
    pub fn new<W>(
        window: Arc<W>,
        size: (u32, u32),
        source: (u32, u32),
        options: DisplayOptions,
    ) -> GraphicsResult<Self>
    where
        W: gpu::DisplayAndWindowHandle + std::fmt::Debug + Send + Sync + 'static,
    {
        Self::from_renderer(Renderer2D::for_window(window, size, options)?, source)
    }
    pub fn from_renderer(mut renderer: Renderer2D, source: (u32, u32)) -> GraphicsResult<Self> {
        let texture = texture_2d(
            &renderer.gpu.device,
            "software framebuffer",
            source.0,
            source.1,
            gpu::TextureFormat::Rgba8Unorm,
            gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_DST,
        )?;
        let mut textures = Textures::default();
        let view = texture.create_view(&Default::default());
        let id = renderer
            .state
            .register_texture(&renderer.gpu, &mut textures, &view)?;
        let mut canvas = Canvas::new(source.0, source.1).map_err(error)?;
        canvas.sprite(Sprite::new(
            id,
            Rect::new(0., 0., source.0 as f32, source.1 as f32),
        ));
        Ok(Self {
            renderer,
            source,
            textures,
            texture,
            canvas,
        })
    }
    fn validate_pixels(&self, pixels: &[u8]) -> GraphicsResult<()> {
        if pixels.len() as u64 != u64::from(self.source.0) * u64::from(self.source.1) * 4 {
            return Err(error("invalid framebuffer pixel length"));
        }
        Ok(())
    }
    fn upload(
        gpu: &Gpu,
        texture: &gpu::Texture,
        pixels: &[u8],
    ) -> GraphicsResult<Option<gpu::CommandBuffer>> {
        let mut encoder = gpu.encoder("software framebuffer upload");
        quasar_frame::upload_rgba8(gpu, &mut encoder, texture, pixels)?;
        Ok(Some(encoder.finish()))
    }
    pub fn present(&mut self, pixels: &[u8]) -> GraphicsResult<PresentOutcome> {
        self.validate_pixels(pixels)?;
        let outcome = self.renderer.present_uploaded(
            &self.canvas,
            &self.textures,
            |gpu| Self::upload(gpu, &self.texture, pixels),
            &mut |_| Ok(()),
        )?;
        if outcome == PresentOutcome::Presented {
            self.renderer.state.stats.texture_upload_bytes += pixels.len();
        }
        Ok(outcome)
    }
    pub fn present_owned(&mut self, pixels: Vec<u8>) -> GraphicsResult<PresentOutcome> {
        self.present(&pixels)
    }
    pub fn render_to_image(&mut self, pixels: &[u8]) -> GraphicsResult<Vec<u8>> {
        self.validate_pixels(pixels)?;
        let image = self.renderer.image_uploaded(
            &self.canvas,
            &self.textures,
            |gpu| Self::upload(gpu, &self.texture, pixels),
            &mut |_| Ok(()),
        )?;
        self.renderer.state.stats.texture_upload_bytes += pixels.len();
        Ok(image)
    }
    pub fn source_size(&self) -> (u32, u32) {
        self.source
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        self.renderer.resize(w, h)
    }
    pub fn options(&self) -> DisplayOptions {
        self.renderer.options()
    }
    pub fn set_options(&mut self, o: DisplayOptions) -> GraphicsResult<()> {
        self.renderer.set_options(o)
    }
    pub fn viewport(&self) -> Option<Viewport> {
        self.renderer.viewport(&self.canvas)
    }
    pub fn set_frame_overlap(&mut self, v: bool) {
        self.renderer.set_frame_overlap(v)
    }
    pub fn stats(&self) -> RenderStats {
        self.renderer.stats()
    }
    pub fn device_name(&self) -> &str {
        self.renderer.device_name()
    }
    pub fn backend_info(&self) -> gpu::AdapterInfo {
        self.renderer.backend_info()
    }
    pub fn frame_report(&self) -> &FrameReport {
        self.renderer.frame_report()
    }
}
