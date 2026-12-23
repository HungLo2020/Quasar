//! Linear HDR scene targets, sorted transparent draws and a post chain.
//!
//! The default lit pass may encode sRGB in its fragment shader so it can draw
//! straight into a UNORM swapchain. Blending after that encode is wrong, so
//! transparent work needs a linear target and one final encode. This module
//! provides that path without taking ownership of the frame:
//!
//! 1. [`SceneTarget`] is an `Rgba16Float` colour + depth target. Render
//!    opaque lit/surface/shadowed draws into it with
//!    [`ColorSpace::Linear`](crate::ColorSpace::Linear) output.
//! 2. [`SurfaceRenderState3D::prepare_transparent`] draws
//!    [`SurfaceTransparentDraw3D`]s into the same target, sorted back to front, with alpha, additive or
//!    premultiplied blending and (by default) no depth writes.
//! 3. [`PostChain`] reads the scene view and writes the caller's output
//!    target: exposure, bloom, tonemapping, colour grading and vignette, then
//!    exactly one sRGB encode (in-shader for UNORM targets, by the hardware
//!    for `*Srgb` formats).
//!
//! Every stage takes caller-owned views and returns command buffers or
//! records into the caller's encoder, so raw VulkanicGAL passes can run
//! between any two stages on the same device and frame.
use super::*;

/// Display mapping from HDR scene values to `[0, 1]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tonemap {
    /// Clamp only; for LDR scenes and tests.
    None,
    /// `x / (1 + x)`.
    Reinhard,
    /// Fitted ACES filmic curve.
    #[default]
    Aces,
    /// Leaves what a screen can show as it is, and fits only brighter light
    /// in above that (after Khronos' PBR Neutral).
    Neutral,
}

/// How the composite writes its output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputEncoding {
    /// sRGB in the shader for UNORM targets; linear for `*Srgb` formats
    /// (the hardware encodes) and float targets.
    #[default]
    Auto,
    /// Always write linear values.
    Linear,
    /// Always encode sRGB in the shader.
    Srgb,
}

/// Bright-pass bloom over a mip chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomSettings {
    pub enabled: bool,
    /// Scene brightness (after exposure) where bloom starts.
    pub threshold: f32,
    /// Soft-knee width as a fraction of `threshold` (0 = hard cut).
    pub knee: f32,
    /// Strength of the bloom added back to the scene.
    pub intensity: f32,
    /// Mip levels (1..=8); more levels spread the glow further.
    pub levels: u32,
}

impl Default for BloomSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: 1.0,
            knee: 0.5,
            intensity: 0.6,
            levels: 5,
        }
    }
}

/// Darkens the image towards its corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VignetteSettings {
    /// 0 = off, 1 = black corners.
    pub strength: f32,
    /// Normalised distance from the centre where darkening starts.
    pub radius: f32,
    /// Distance over which it reaches full strength.
    pub softness: f32,
}

impl Default for VignetteSettings {
    fn default() -> Self {
        Self {
            strength: 0.0,
            radius: 0.55,
            softness: 0.45,
        }
    }
}

/// Simple display-space colour grade, applied after tonemapping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorGrade {
    /// 0 = greyscale, 1 = unchanged.
    pub saturation: f32,
    /// Contrast around 18% grey; 1 = unchanged.
    pub contrast: f32,
    /// Per-channel multiplier (tint).
    pub gain: [f32; 3],
    /// Per-channel offset added to shadows.
    pub lift: [f32; 3],
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self {
            saturation: 1.0,
            contrast: 1.0,
            gain: [1.0; 3],
            lift: [0.0; 3],
        }
    }
}

/// Settings for one [`PostChain`] frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostSettings {
    /// Linear multiplier before bloom and tonemapping: 1 changes nothing, 0
    /// is black.
    pub exposure: f32,
    pub tonemap: Tonemap,
    pub bloom: BloomSettings,
    pub vignette: VignetteSettings,
    pub grade: ColorGrade,
    pub output: OutputEncoding,
    /// Smooths the steps of pixels that slanted edges are drawn with, in the
    /// finished picture. Costs one more pass and a texture of its size.
    pub smooth_edges: bool,
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            exposure: 1.0,
            tonemap: Tonemap::default(),
            bloom: BloomSettings::default(),
            vignette: VignetteSettings::default(),
            grade: ColorGrade::default(),
            output: OutputEncoding::default(),
            smooth_edges: false,
        }
    }
}

impl PostSettings {
    /// No bloom, tonemap, grade or vignette: the composite only encodes. Use
    /// it to present an LDR linear scene unchanged.
    pub fn passthrough() -> Self {
        Self {
            tonemap: Tonemap::None,
            bloom: BloomSettings {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        }
    }
    /// Checks that every value is finite and in range.
    pub fn validate(&self) -> GraphicsResult<()> {
        let finite = |values: &[f32]| values.iter().all(|v| v.is_finite());
        let ok = finite(&[
            self.exposure,
            self.bloom.threshold,
            self.bloom.knee,
            self.bloom.intensity,
            self.vignette.strength,
            self.vignette.radius,
            self.vignette.softness,
            self.grade.saturation,
            self.grade.contrast,
        ]) && finite(&self.grade.gain)
            && finite(&self.grade.lift)
            && self.exposure >= 0.0
            && self.bloom.threshold >= 0.0
            && (0.0..=1.0).contains(&self.bloom.knee)
            && self.bloom.intensity >= 0.0
            && (1..=8).contains(&self.bloom.levels)
            && (0.0..=1.0).contains(&self.vignette.strength)
            && self.vignette.radius >= 0.0
            && self.vignette.softness >= 0.0
            && self.grade.saturation >= 0.0
            && self.grade.contrast >= 0.0
            && self.grade.gain.iter().all(|v| *v >= 0.0);
        if ok {
            Ok(())
        } else {
            Err(error("invalid post-processing settings"))
        }
    }
    fn encode_in_shader(&self, format: TextureFormat) -> bool {
        match self.output {
            OutputEncoding::Linear => false,
            OutputEncoding::Srgb => true,
            OutputEncoding::Auto => {
                !format.is_srgb()
                    && matches!(
                        format,
                        TextureFormat::Rgba8Unorm
                            | TextureFormat::Bgra8Unorm
                            | TextureFormat::Rgb10a2Unorm
                    )
            }
        }
    }
    fn params(&self, texel: [f32; 2], format: TextureFormat, bloom: bool) -> [f32; 20] {
        let tonemap = match self.tonemap {
            Tonemap::None => 0.0,
            Tonemap::Reinhard => 1.0,
            Tonemap::Aces => 2.0,
            Tonemap::Neutral => 3.0,
        };
        [
            texel[0],
            texel[1],
            self.bloom.threshold,
            self.bloom.knee,
            self.exposure,
            self.bloom.intensity,
            tonemap,
            f32::from(self.encode_in_shader(format)),
            self.grade.saturation,
            self.grade.contrast,
            self.vignette.strength,
            self.vignette.radius,
            self.grade.gain[0],
            self.grade.gain[1],
            self.grade.gain[2],
            self.vignette.softness,
            self.grade.lift[0],
            self.grade.lift[1],
            self.grade.lift[2],
            f32::from(bloom),
        ]
    }
}

const PARAM_BYTES: u64 = 80;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PostPipelineKey {
    entry: &'static str,
    format: TextureFormat,
    additive: bool,
}

struct BloomLevel {
    _texture: Texture,
    view: TextureView,
    size: (u32, u32),
}

/// Bloom + tonemap + grade + vignette + single sRGB encode. See the
/// module docs.
pub struct PostChain {
    module: ShaderModule,
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    sampler: Sampler,
    black: TextureView,
    pipelines: HashMap<PostPipelineKey, RenderPipeline>,
    levels: Vec<BloomLevel>,
    level_key: ((u32, u32), u32),
    /// The finished picture before its edges are smoothed.
    finished: Option<(Texture, TextureView)>,
    params: Option<Buffer>,
    slot: u64,
    /// By what they read, with the frame that last used them.
    groups: HashMap<(TextureView, TextureView), (BindGroup, u64)>,
    frame: u64,
}

struct PostPass {
    entry: &'static str,
    source: TextureView,
    bloom: TextureView,
    target: TextureView,
    format: TextureFormat,
    additive: bool,
    clear: bool,
    params: [f32; 20],
}

/// What the pass `entry` is part of, for [`PostChain::record_steps`].
fn step_name(entry: &str) -> &'static str {
    match entry {
        "composite" => "post: colors",
        "smooth_edges" => "post: smooth edges",
        _ => "post: bloom",
    }
}

impl PostChain {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let module = checked(gpu, || {
            gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("Quasar post chain"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("fullscreen.wgsl"),
                        include_str!("srgb.wgsl"),
                        include_str!("post.wgsl")
                    )
                    .into(),
                ),
            })
        })?;
        let texture = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("post chain"),
                entries: &[
                    texture(0),
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Sampler(SamplerBindingType::Filtering),
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 2,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: BufferSize::new(PARAM_BYTES),
                        },
                        count: None,
                    },
                    texture(3),
                ],
            });
        let pipeline_layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("post chain"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
        let sampler = gpu.device.create_sampler(&SamplerDescriptor {
            label: Some("post chain linear clamp"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let black = texture_2d(
            &gpu.device,
            "post chain black",
            1,
            1,
            SCENE_FORMAT,
            TextureUsages::TEXTURE_BINDING,
        )?
        .create_view(&Default::default());
        Ok(Self {
            module,
            layout,
            pipeline_layout,
            sampler,
            black,
            pipelines: HashMap::new(),
            levels: Vec::new(),
            level_key: ((0, 0), 0),
            finished: None,
            params: None,
            slot: 256,
            groups: HashMap::new(),
            frame: 0,
        })
    }

    /// The final (largest) bloom level from the last frame that used bloom.
    pub fn bloom_view(&self) -> Option<&TextureView> {
        self.levels.first().map(|level| &level.view)
    }

    fn pipeline(&mut self, gpu: &Gpu, key: PostPipelineKey) -> GraphicsResult<()> {
        if self.pipelines.contains_key(&key) {
            return Ok(());
        }
        let blend = key.additive.then_some(BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent::REPLACE,
        });
        let pipeline = checked(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(key.entry),
                    layout: Some(&self.pipeline_layout),
                    vertex: VertexState {
                        module: &self.module,
                        entry_point: Some("fullscreen"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module: &self.module,
                        entry_point: Some(key.entry),
                        compilation_options: Default::default(),
                        targets: &[Some(ColorTargetState {
                            format: key.format,
                            blend,
                            write_mask: ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        self.pipelines.insert(key, pipeline);
        Ok(())
    }

    fn ensure_levels(&mut self, gpu: &Gpu, size: (u32, u32), count: u32) -> GraphicsResult<()> {
        if self.level_key == (size, count) && !self.levels.is_empty() {
            return Ok(());
        }
        self.levels.clear();
        self.groups.clear();
        let (mut width, mut height) = size;
        for _ in 0..count {
            width = (width / 2).max(1);
            height = (height / 2).max(1);
            let texture = texture_2d(
                &gpu.device,
                "bloom level",
                width,
                height,
                SCENE_FORMAT,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )?;
            let view = texture.create_view(&Default::default());
            self.levels.push(BloomLevel {
                _texture: texture,
                view,
                size: (width, height),
            });
        }
        self.level_key = (size, count);
        Ok(())
    }

    fn finished(&mut self, gpu: &Gpu, target: &RenderTarget) -> GraphicsResult<TextureView> {
        let fits = |(t, _): &(Texture, _)| {
            (t.width(), t.height(), t.format()) == (target.width, target.height, target.format)
        };
        if !self.finished.as_ref().is_some_and(fits) {
            self.groups.clear();
            let texture = texture_2d(
                &gpu.device,
                "finished picture",
                target.width,
                target.height,
                target.format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )?;
            let view = texture.create_view(&Default::default());
            self.finished = Some((texture, view));
        }
        Ok(self.finished.as_ref().expect("made above").1.clone())
    }

    /// Records bloom, composite and edge passes into `encoder`, reading `scene`
    /// (`size` pixels) and writing `target.color`.
    pub fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        scene: &TextureView,
        size: (u32, u32),
        target: &RenderTarget,
        settings: &PostSettings,
    ) -> GraphicsResult<()> {
        let steps = GpuSteps::default();
        self.record_steps(gpu, encoder, scene, size, target, settings, &steps)
    }

    /// [`Self::record`], with bloom, colors and smooth edges as steps of
    /// their own in `steps`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_steps(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        scene: &TextureView,
        size: (u32, u32),
        target: &RenderTarget,
        settings: &PostSettings,
        steps: &GpuSteps,
    ) -> GraphicsResult<()> {
        settings.validate()?;
        if size.0 == 0 || size.1 == 0 || target.width == 0 || target.height == 0 {
            return Err(error("post chain sizes must be nonzero"));
        }
        let texel = |(w, h): (u32, u32)| [1.0 / w as f32, 1.0 / h as f32];
        let mut passes = Vec::new();
        let bloom = settings.bloom.enabled && settings.bloom.intensity > 0.0;
        if bloom {
            self.ensure_levels(gpu, size, settings.bloom.levels)?;
            passes.push(PostPass {
                entry: "prefilter",
                source: scene.clone(),
                bloom: self.black.clone(),
                target: self.levels[0].view.clone(),
                format: SCENE_FORMAT,
                additive: false,
                clear: true,
                params: settings.params(texel(size), SCENE_FORMAT, true),
            });
            for index in 1..self.levels.len() {
                passes.push(PostPass {
                    entry: "downsample",
                    source: self.levels[index - 1].view.clone(),
                    bloom: self.black.clone(),
                    target: self.levels[index].view.clone(),
                    format: SCENE_FORMAT,
                    additive: false,
                    clear: true,
                    params: settings.params(texel(self.levels[index - 1].size), SCENE_FORMAT, true),
                });
            }
            for index in (1..self.levels.len()).rev() {
                passes.push(PostPass {
                    entry: "upsample",
                    source: self.levels[index].view.clone(),
                    bloom: self.black.clone(),
                    target: self.levels[index - 1].view.clone(),
                    format: SCENE_FORMAT,
                    additive: true,
                    clear: false,
                    params: settings.params(texel(self.levels[index].size), SCENE_FORMAT, true),
                });
            }
        }
        let finished = if settings.smooth_edges {
            Some(self.finished(gpu, target)?)
        } else {
            self.finished = None;
            None
        };
        passes.push(PostPass {
            entry: "composite",
            source: scene.clone(),
            bloom: if bloom {
                self.levels[0].view.clone()
            } else {
                self.black.clone()
            },
            target: finished.as_ref().unwrap_or(&target.color).clone(),
            format: target.format,
            additive: false,
            clear: true,
            params: settings.params(texel(size), target.format, bloom),
        });
        if let Some(source) = finished {
            // How the picture's numbers become light.
            let mut params = [0.0; 20];
            params[0] = f32::from(target.format.is_srgb());
            passes.push(PostPass {
                entry: "smooth_edges",
                source,
                bloom: self.black.clone(),
                target: target.color.clone(),
                format: target.format,
                additive: false,
                clear: true,
                params,
            });
        }
        let alignment = u64::from(gpu.device.limits().min_uniform_buffer_offset_alignment).max(1);
        self.slot = PARAM_BYTES.div_ceil(alignment) * alignment;
        let total = self.slot * passes.len() as u64;
        let grown = quasar_frame::grow_buffer(
            gpu,
            &mut self.params,
            "post chain parameters",
            total,
            BufferUsages::UNIFORM,
        )?;
        if grown {
            self.groups.clear();
        }
        let mut data = vec![0u8; total as usize];
        for (index, pass) in passes.iter().enumerate() {
            let start = index * self.slot as usize;
            data[start..start + PARAM_BYTES as usize].copy_from_slice(&bytes(pass.params));
        }
        let upload = quasar_frame::staging_buffer(gpu, "post chain upload", &data);
        let params = self.params.clone().expect("grown above");
        encoder.copy_buffer_to_buffer(&upload, 0, &params, 0, total);
        // Those of a scene that is gone would keep its textures. A few frames
        // are enough for views that take turns.
        self.frame += 1;
        let frame = self.frame;
        self.groups.retain(|_, (_, used)| *used + 4 >= frame);
        for (index, pass) in passes.iter().enumerate() {
            let key = PostPipelineKey {
                entry: pass.entry,
                format: pass.format,
                additive: pass.additive,
            };
            self.pipeline(gpu, key)?;
            let group_key = (pass.source.clone(), pass.bloom.clone());
            if !self.groups.contains_key(&group_key) {
                let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("post chain pass"),
                    layout: &self.layout,
                    entries: &bind_entries([
                        (0, BindingResource::TextureView(&pass.source)),
                        (1, BindingResource::Sampler(&self.sampler)),
                        (
                            2,
                            BindingResource::Buffer(BufferBinding {
                                buffer: &params,
                                offset: 0,
                                size: BufferSize::new(PARAM_BYTES),
                            }),
                        ),
                        (3, BindingResource::TextureView(&pass.bloom)),
                    ]),
                });
                self.groups.insert(group_key.clone(), (group, frame));
            }
            let used = self.groups.get_mut(&group_key).expect("made above");
            used.1 = frame;
            let group = &used.0;
            let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some(pass.entry),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &pass.target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: if pass.clear {
                            LoadOp::Clear(Color::BLACK)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            render.set_pipeline(&self.pipelines[&key]);
            render.set_bind_group(0, group, &[(index as u64 * self.slot) as u32]);
            render.draw(0..3, 0..1);
            drop(render);
            let step = step_name(pass.entry);
            if passes.get(index + 1).map(|p| step_name(p.entry)) != Some(step) {
                steps.end_in(encoder, step);
            }
        }
        Ok(())
    }

    /// Records the chain into a new command buffer for the caller to submit
    /// after the scene's passes.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        scene: &TextureView,
        size: (u32, u32),
        target: &RenderTarget,
        settings: &PostSettings,
    ) -> GraphicsResult<CommandBuffer> {
        checked(gpu, || {
            let mut encoder = gpu.encoder("post chain");
            self.record(gpu, &mut encoder, scene, size, target, settings)?;
            Ok(encoder.finish())
        })?
    }

    /// [`Self::prepare`] for a [`SceneTarget`].
    pub fn prepare_scene(
        &mut self,
        gpu: &Gpu,
        scene: &SceneTarget,
        target: &RenderTarget,
        settings: &PostSettings,
    ) -> GraphicsResult<CommandBuffer> {
        self.prepare(gpu, scene.color_view(), scene.size(), target, settings)
    }

    /// Drops cached GPU objects; the chain can still be used afterwards.
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.levels.clear();
        self.groups.clear();
        self.finished = None;
        self.params = None;
        self.level_key = ((0, 0), 0);
        Ok(())
    }
}
