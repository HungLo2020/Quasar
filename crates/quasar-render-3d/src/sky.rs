//! Skies.
use super::*;
use quasar_frame::rgba8_texture;
use quasar_math::{Mat4, Vec3};
use quasar_outdoors::{AIR_AROUND, AIR_UP, AirNow, BodyNow, MAX_BODIES, SkyNow, Sunward};

/// The WGSL functions that give a sky's color in any direction, for shaders
/// that reflect it: `sky_soft(direction, cloud_steps)`. Bind
/// [`SkyScene::bytes`] as a uniform `var<uniform> sky: Sky`.
pub const SKY_WGSL: &str = include_str!("sky.wgsl");

/// A sky to draw. Colors are linear. [`SkyScene::new`] makes it of a
/// [`SkyNow`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkyScene {
    pub top: [f32; 3],
    pub horizon: [f32; 3],
    /// The color along the horizon, and how far up it reaches, 0 to 1.
    pub haze: [f32; 3],
    pub covered: f32,
    /// The color along the horizon toward the sun, if it is another one.
    pub sunward: Option<Sunward>,
    /// Where the color of the sky comes from, in place of `top` and `horizon`,
    /// which then are only what is there at night. The sun is the first of
    /// `bodies`.
    pub scattered: Option<AirNow>,
    pub bodies: Vec<BodyNow>,
    /// How bright the stars are, and how far they have turned.
    pub stars: f32,
    pub stars_turned: f32,
    /// How much clouds cover, from 0 to 1, their color in full light and on
    /// the other side, and how far they have drifted along X and Z.
    pub clouds: f32,
    pub cloud_colors: [[f32; 3]; 2],
    pub drifted: [f32; 2],
    /// Toward what lights the clouds.
    pub light: Vec3,
    /// Turns everything, in radians.
    pub turn: f32,
    /// How bright the picture is, if [`SkyRenderer::set_picture`] gave one.
    pub picture_light: f32,
    /// The colors are as they look on a screen, and it is drawn as light
    /// ([`chosen_light`]).
    pub decode_colors: bool,
}

impl SkyScene {
    /// The sky of `now`. `fog` is what the scene is drawn in, and
    /// `decode_colors` is for a target that holds light.
    pub fn new(now: &SkyNow, fog: Option<&Fog>, decode_colors: bool) -> Self {
        let fog = fog.filter(|f| f.end.is_finite());
        let [top, horizon] = match &now.scattered {
            Some(air) => air.night,
            None => [now.top, now.horizon],
        };
        Self {
            top,
            horizon,
            sunward: fog.map_or(now.sunward, |f| f.sunward),
            scattered: now.scattered.clone(),
            haze: fog.map_or(now.horizon, |f| f.color),
            // Thick fog hides also what is above.
            covered: fog.map_or(0.0, |f| (250.0 / f.end.max(1.0)).powf(1.3).clamp(0.0, 1.0)),
            bodies: now.bodies.clone(),
            stars: now.stars,
            stars_turned: now.stars_turned,
            clouds: now.clouds,
            cloud_colors: now.cloud_colors,
            drifted: now.drifted,
            light: now.light.map_or(Vec3::Y, |l| -l.direction),
            turn: now.turn,
            picture_light: now.picture_light,
            decode_colors,
        }
    }

    /// How large [`Self::bytes`] are.
    pub const SIZE: u64 = 16 * (11 + 3 * MAX_BODIES + AIR_AROUND * AIR_UP) as u64;

    /// The uniform that [`SKY_WGSL`] reads.
    pub fn bytes(&self, picture: bool) -> Vec<u8> {
        let with = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        let count = self.bodies.len().min(MAX_BODIES);
        let mut all = vec![
            with(self.top, self.stars),
            with(self.horizon, self.stars_turned),
            with(self.haze, self.covered.clamp(0.0, 1.0)),
            with(self.cloud_colors[0], self.clouds.clamp(0.0, 1.0)),
            with(self.cloud_colors[1], count as f32),
            with(
                self.light.to_array(),
                f32::from(u8::from(picture)) + if self.decode_colors { 2.0 } else { 0.0 },
            ),
            [
                self.drifted[0],
                self.drifted[1],
                self.turn,
                self.picture_light,
            ],
        ];
        let sunward = self.sunward;
        all.push(with(
            sunward.map_or([0.0; 3], |s| s.color),
            sunward.map_or(0.0, |s| s.sharpness),
        ));
        all.push(with(
            sunward.map_or([0.0; 3], |s| s.direction.to_array()),
            0.0,
        ));
        let air = self.scattered.as_ref();
        all.push(air.map_or([0.0; 4], |a| {
            [a.view.dip, a.view.forward, a.grey, a.bright.max(1e-3)]
        }));
        all.push(air.map_or([0.0; 4], |a| with(a.sun.to_array(), 0.0)));
        for b in self.bodies.iter().take(count) {
            all.push(with(b.direction.to_array(), b.radius.cos()));
            all.push(with(b.color, b.glow));
            all.push([b.radius, b.phase, b.clear, 0.0]);
        }
        all.resize(11 + 3 * MAX_BODIES, [0.0; 4]);
        let mut data: Vec<u8> = (all.as_flattened().iter())
            .flat_map(|v| v.to_ne_bytes())
            .collect();
        if let Some(air) = air {
            for [thin, dust] in &air.view.table {
                let [r, g, b] = [0, 1, 2].map(|i| thin[i] * air.light[i]);
                let [x, y, z] = [0, 1, 2].map(|i| dust[i] * air.light[i]);
                let halves = [r, g, b, x, y, z, 0.0, 0.0];
                data.extend(halves.iter().flat_map(|v| half(*v).to_ne_bytes()));
            }
        }
        data.resize(Self::SIZE as usize, 0);
        data
    }
}

/// A number that isn't negative in half as many bits.
fn half(value: f32) -> u16 {
    // The exponent counts from another number; what is too small is nothing,
    // and what is too large the largest there is.
    let bits = value.clamp(0.0, 65504.0).to_bits();
    let small = (bits >> 13).saturating_sub((127 - 15) << 10);
    if small < 1 << 10 {
        // Even steps down to nothing.
        (value.max(0.0) * 16_777_216.0) as u16
    } else {
        small as u16
    }
}

pub(crate) fn uniform_entry(binding: u32) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::VERTEX_FRAGMENT,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(crate) fn uniform(gpu: &Gpu, label: &str, contents: &[u8]) -> Buffer {
    gpu.device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some(label),
        contents,
        usage: BufferUsages::UNIFORM,
    })
}

/// A pipeline that draws over `format`, behind or in front of what is there.
pub(crate) fn over(
    gpu: &Gpu,
    layout: &BindGroupLayout,
    module: &ShaderModule,
    format: TextureFormat,
    blend: Option<BlendState>,
    topology: PrimitiveTopology,
) -> RenderPipeline {
    let d = &gpu.device;
    let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("sky"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    gpu.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("sky"),
        layout: Some(&layout),
        vertex: VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState {
            topology,
            ..PrimitiveState::default()
        },
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend,
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn begin<'e>(encoder: &'e mut CommandEncoder, target: &RenderTarget) -> RenderPass<'e> {
    encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("sky"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &target.color,
            resolve_target: None,
            depth_slice: None,
            ops: Operations {
                load: LoadOp::Load,
                store: StoreOp::Store,
            },
        })],
        depth_stencil_attachment: target.depth.as_ref().map(|view| {
            RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }
        }),
        ..Default::default()
    })
}

/// Draws a [`SkyScene`] wherever nothing solid is. Needs a target with a
/// depth.
pub struct SkyRenderer {
    layout: BindGroupLayout,
    module: ShaderModule,
    sampler: Sampler,
    none: TextureView,
    picture: Option<TextureView>,
    pipeline: Option<(TextureFormat, RenderPipeline)>,
}

impl SkyRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu))?
    }

    fn create(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let source = format!(
            "@group(0) @binding(0) var<uniform> sky: Sky;\n{SKY_WGSL}\n{}",
            include_str!("sky_draw.wgsl")
        );
        let none = Pixels {
            size: (1, 1),
            rgba: &[255; 4],
        };
        Ok(Self {
            layout: d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("sky"),
                entries: &[
                    uniform_entry(0),
                    uniform_entry(1),
                    image_entry(2, TextureViewDimension::D2, false),
                    sampler_entry(3, false),
                ],
            }),
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("sky"),
                source: ShaderSource::Wgsl(source.into()),
            }),
            sampler: d.create_sampler(&SamplerDescriptor {
                label: Some("sky"),
                address_mode_u: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            none: one_picture(gpu, none)?,
            picture: None,
            pipeline: None,
        })
    }

    /// A picture that goes all around instead of the drawn sky.
    pub fn set_picture(&mut self, gpu: &Gpu, picture: Option<Pixels<'_>>) -> GraphicsResult<()> {
        self.picture = picture.map(|p| one_picture(gpu, p)).transpose()?;
        Ok(())
    }

    /// The picture it draws, if it has one.
    pub fn picture(&self) -> Option<&TextureView> {
        self.picture.as_ref()
    }

    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: Mat4,
        eye: Vec3,
        scene: &SkyScene,
    ) -> GraphicsResult<CommandBuffer> {
        if target.depth.is_none() {
            return Err(error("a sky needs a target with a depth"));
        }
        if self
            .pipeline
            .as_ref()
            .is_none_or(|(f, _)| *f != target.format)
        {
            let triangles = PrimitiveTopology::TriangleList;
            let pipeline = checked(gpu, || {
                over(
                    gpu,
                    &self.layout,
                    &self.module,
                    target.format,
                    None,
                    triangles,
                )
            })?;
            self.pipeline = Some((target.format, pipeline));
        }
        // Around the eye, so that far from the middle of the world nothing
        // shakes.
        let back = (view_projection * Mat4::from_translation(eye)).inverse();
        let view = bytes(back.to_cols_array().into_iter().chain([0.0; 4]));
        let (sky, view) = (
            uniform(gpu, "sky", &scene.bytes(self.picture.is_some())),
            uniform(gpu, "sky view", &view),
        );
        let picture = self.picture.as_ref().unwrap_or(&self.none);
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("sky"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, sky.as_entire_binding()),
                (1, view.as_entire_binding()),
                (2, BindingResource::TextureView(picture)),
                (3, BindingResource::Sampler(&self.sampler)),
            ]),
        });
        let mut encoder = gpu.encoder("sky");
        {
            let mut pass = begin(&mut encoder, target);
            pass.set_pipeline(&self.pipeline.as_ref().expect("made above").1);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        Ok(encoder.finish())
    }
}

fn one_picture(gpu: &Gpu, picture: Pixels<'_>) -> GraphicsResult<TextureView> {
    // Colors as they look on a screen, like all others of a sky: the
    // shaders decode them where that is asked for.
    let (width, height) = picture.size;
    let (_, view) = rgba8_texture(gpu, "sky picture", width, height, picture.rgba)?;
    Ok(view)
}
