//! Ambient occlusion: less light from all around in corners, creases and
//! under things.
use super::*;
use quasar_math::{Mat4, Vec3, Vec4};

/// How far away a surface is with its openness, for smoothing.
const FORMAT: TextureFormat = TextureFormat::Rg32Float;

/// Settings of [`AmbientOcclusion::prepare`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OcclusionSettings {
    /// How dark it gets where no light from around arrives: 0 not at all, 1
    /// black but for direct light.
    pub strength: f32,
    /// How far away things still shade, in world units.
    pub reach: f32,
    /// In how many directions each pixel looks, 1 to 8.
    pub directions: u32,
    /// How many times to each side, 1 to 16.
    pub steps: u32,
}

impl Default for OcclusionSettings {
    fn default() -> Self {
        Self {
            strength: 1.0,
            reach: 1.0,
            directions: 2,
            steps: 4,
        }
    }
}

impl OcclusionSettings {
    fn valid(&self) -> bool {
        self.strength.is_finite()
            && (0.0..=1.0).contains(&self.strength)
            && self.reach.is_finite()
            && self.reach > 0.0
            && (1..=8).contains(&self.directions)
            && (1..=16).contains(&self.steps)
    }
}

/// Takes light from all around away where it doesn't get to. Works on a
/// finished picture of solid things and its depth.
///
/// Only the ambient part of the light gets less: with
/// [`IndirectLight::ambient_alpha`], solid things leave its share in the
/// alpha of the target, which has to be a floating point one. Alpha is 1
/// afterwards.
pub struct AmbientOcclusion {
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    module: ShaderModule,
    openness: RenderPipeline,
    apply: HashMap<TextureFormat, [RenderPipeline; 2]>,
    params: Buffer,
    found: Option<(Texture, TextureView)>,
    white: TextureView,
}

impl AmbientOcclusion {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let mut picture = image_entry(2, TextureViewDimension::D2, false);
        picture.ty = BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: false },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("ambient occlusion"),
            entries: &[
                image_entry(0, TextureViewDimension::D2, true),
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                picture,
            ],
        });
        let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("ambient occlusion"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let (module, openness) = checked(gpu, || {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("ambient occlusion"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("fullscreen.wgsl"),
                        include_str!("occlusion.wgsl")
                    )
                    .into(),
                ),
            });
            let target = ColorTargetState {
                format: FORMAT,
                blend: None,
                write_mask: ColorWrites::ALL,
            };
            let openness = pipeline(gpu, &pipeline_layout, &module, "openness", target);
            (module, openness)
        })?;
        let (_, white) = picture_of(gpu, 1, 1);
        Ok(Self {
            layout,
            pipeline_layout,
            module,
            openness,
            apply: HashMap::new(),
            params: d.create_buffer(&BufferDescriptor {
                label: Some("ambient occlusion"),
                size: 64 * 2 + 16 * 5,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            found: None,
            white,
        })
    }

    /// Whether it can work on `target`: it needs an alpha with fine steps, and
    /// a depth that shaders can read.
    pub fn fits(target: &RenderTarget) -> bool {
        let format = target.format == TextureFormat::Rgba16Float;
        let readable = |d: &TextureView| {
            let usage = d.texture().usage();
            usage.contains(TextureUsages::TEXTURE_BINDING)
        };
        format && target.depth.as_ref().is_some_and(readable)
    }

    /// The pipelines that put the shade in the alpha and then take it off the
    /// color, for targets of a format.
    fn apply(&mut self, gpu: &Gpu, format: TextureFormat) -> GraphicsResult<()> {
        if self.apply.contains_key(&format) {
            return Ok(());
        }
        let part = |src_factor, dst_factor| BlendComponent {
            src_factor,
            dst_factor,
            operation: BlendOperation::Add,
        };
        let state = |color, alpha, write_mask| ColorTargetState {
            format,
            blend: Some(BlendState { color, alpha }),
            write_mask,
        };
        let keep = part(BlendFactor::Zero, BlendFactor::One);
        let fade = state(
            keep,
            part(BlendFactor::Zero, BlendFactor::SrcAlpha),
            ColorWrites::ALPHA,
        );
        let darken = state(
            part(BlendFactor::Zero, BlendFactor::OneMinusDstAlpha),
            part(BlendFactor::One, BlendFactor::Zero),
            ColorWrites::ALL,
        );
        let (layout, module) = (&self.pipeline_layout, &self.module);
        let both = checked(gpu, || {
            [("fade", fade), ("darken", darken)]
                .map(|(entry, target)| pipeline(gpu, layout, module, entry, target))
        })?;
        self.apply.insert(format, both);
        Ok(())
    }

    /// Darkens `target`, which has to [fit](Self::fits), as seen by
    /// `view_projection` from `eye`.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: Mat4,
        eye: Vec3,
        settings: &OcclusionSettings,
    ) -> GraphicsResult<CommandBuffer> {
        if !settings.valid() {
            return Err(error("invalid ambient occlusion settings"));
        }
        let Some(depth) = target.depth.as_ref().filter(|_| Self::fits(target)) else {
            return Err(error(
                "ambient occlusion needs a floating point target with alpha and a readable depth",
            ));
        };
        // As seen from the eye, for more exact numbers far from the origin.
        let to_clip = view_projection * Mat4::from_translation(eye);
        let from_clip = to_clip.inverse();
        if !from_clip.is_finite() {
            return Err(error("ambient occlusion camera must be invertible"));
        }
        self.apply(gpu, target.format)?;
        let (width, height) = target.size();
        let half = (width.div_ceil(2).max(1), height.div_ceil(2).max(1));
        let fits = |t: &Texture| (t.width(), t.height()) == half;
        if !self.found.as_ref().is_some_and(|(t, _)| fits(t)) {
            self.found = Some(picture_of(gpu, half.0, half.1));
        }
        let Some((_, found)) = &self.found else {
            return Err(error("ambient occlusion has no picture"));
        };
        let toward = |row: usize| to_clip.row(row).truncate().normalize_or_zero();
        let parallel = to_clip.row(3).truncate().length_squared() < 1e-12;
        let mut values = Vec::with_capacity(52);
        values.extend(from_clip.to_cols_array());
        values.extend(to_clip.to_cols_array());
        let row = |v: Vec4| v.to_array();
        values.extend([width, height, half.0, half.1].map(|v| v as f32));
        values.extend(row(toward(0).extend(settings.reach)));
        values.extend(row(toward(1).extend(settings.strength)));
        values.extend(row(toward(2).extend(f32::from(u8::from(parallel)))));
        values.extend([settings.directions as f32, settings.steps as f32, 0.0, 0.0]);
        let data = bytes(values);

        checked(gpu, || {
            let mut encoder = gpu.encoder("ambient occlusion");
            let upload = quasar_frame::staging_buffer(gpu, "ambient occlusion", &data);
            encoder.copy_buffer_to_buffer(&upload, 0, &self.params, 0, data.len() as u64);
            let group = |picture: &TextureView| {
                gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("ambient occlusion"),
                    layout: &self.layout,
                    entries: &bind_entries([
                        (0, BindingResource::TextureView(depth)),
                        (1, self.params.as_entire_binding()),
                        (2, BindingResource::TextureView(picture)),
                    ]),
                })
            };
            let both = &self.apply[&target.format];
            for (view, picture, pipelines) in [
                (found, &self.white, std::slice::from_ref(&self.openness)),
                (&target.color, found, &both[..]),
            ] {
                let group = group(picture);
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("ambient occlusion"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Load,
                            store: StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_bind_group(0, &group, &[]);
                for pipeline in pipelines {
                    pass.set_pipeline(pipeline);
                    pass.draw(0..3, 0..1);
                }
            }
            encoder.finish()
        })
    }
}

fn picture_of(gpu: &Gpu, width: u32, height: u32) -> (Texture, TextureView) {
    let texture = gpu.device.create_texture(&TextureDescriptor {
        label: Some("openness"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: FORMAT,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn pipeline(
    gpu: &Gpu,
    layout: &PipelineLayout,
    module: &ShaderModule,
    entry: &'static str,
    target: ColorTargetState,
) -> RenderPipeline {
    gpu.device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(layout),
            vertex: VertexState {
                module,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(target)],
            }),
            multiview_mask: None,
            cache: None,
        })
}
