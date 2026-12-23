//! Skies, and what falls out of them.
use super::*;
use quasar_math::{Mat4, Vec3};
use quasar_outdoors::{BodyNow, MAX_BODIES, SkyNow};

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
        Self {
            top: now.top,
            horizon: now.horizon,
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
    pub const SIZE: u64 = 16 * (7 + 3 * MAX_BODIES as u64);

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
        for b in self.bodies.iter().take(count) {
            all.push(with(b.direction.to_array(), b.radius.cos()));
            all.push(with(b.color, b.glow));
            all.push([b.radius, b.phase, b.clear, 0.0]);
        }
        all.resize(Self::SIZE as usize / 16, [0.0; 4]);
        all.as_flattened()
            .iter()
            .flat_map(|v| v.to_ne_bytes())
            .collect()
    }
}

fn uniform_entry(binding: u32) -> BindGroupLayoutEntry {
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

fn uniform(gpu: &Gpu, label: &str, contents: &[u8]) -> Buffer {
    gpu.device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some(label),
        contents,
        usage: BufferUsages::UNIFORM,
    })
}

fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
}

/// A pipeline that draws over `format`, behind or in front of what is there.
fn over(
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
    d.create_render_pipeline(&RenderPipelineDescriptor {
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

fn begin<'e>(encoder: &'e mut CommandEncoder, target: &RenderTarget) -> RenderPass<'e> {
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
        let view = floats(back.to_cols_array().into_iter().chain([0.0; 4]));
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
    let (width, height) = picture.size;
    if picture.rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err(error("a picture's pixels don't fit its size"));
    }
    let texture = texture_2d(
        &gpu.device,
        "sky picture",
        width,
        height,
        // Colors as they look on a screen, like all others of a sky: the
        // shaders decode them where that is asked for.
        TextureFormat::Rgba8Unorm,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    )?;
    gpu.queue.write_texture(
        texture.as_image_copy(),
        picture.rgba,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        texture.size(),
    );
    Ok(texture.create_view(&Default::default()))
}

/// Seconds after which the sway of what falls starts over (the same as in
/// `falling.wgsl`).
const TIME_WRAP: f64 = 600.0;

/// What falls or is blown about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallingKind {
    Rain,
    Snow,
    Dust,
}

/// Rain, snow or dust around the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Falling {
    pub kind: FallingKind,
    /// From 0 to 1.
    pub amount: f32,
    /// As it is lit.
    pub color: [f32; 4],
    /// Along X and Z, in units a second.
    pub wind: [f32; 2],
    /// Seconds that go by for it.
    pub time: f64,
}

impl Falling {
    /// What falls in the weather of `now`, with how much light there is for
    /// it. `ambient` is the scene's.
    pub fn of(now: &SkyNow, ambient: [f32; 3]) -> Vec<Self> {
        let Some(weather) = &now.weather else {
            return Vec::new();
        };
        let light = now
            .light
            .map_or([0.0; 3], |l| l.color.map(|c| c * l.intensity * 0.5));
        let lit = |c: [f32; 4]| {
            let rgb = |i: usize| c[i] * (ambient[i] * 1.4 + light[i]).min(1.6);
            [rgb(0), rgb(1), rgb(2), c[3]]
        };
        [
            (FallingKind::Rain, weather.rain, weather.rain_color),
            (FallingKind::Snow, weather.snow, weather.snow_color),
            (FallingKind::Dust, weather.dust, weather.dust_color),
        ]
        .into_iter()
        .filter(|(_, amount, _)| *amount > 0.0)
        .map(|(kind, amount, color)| Self {
            kind,
            amount,
            color: lit(color),
            wind: now.wind,
            time: now.time,
        })
        .collect()
    }
}

/// The highest things around the camera, seen from above: a map of their
/// depth, and what turns a place of the world into one of the map.
#[derive(Clone, Debug)]
pub struct RoofMap {
    pub depth: TextureView,
    pub view_projection: Mat4,
}

/// Draws [`Falling`] things.
pub struct FallingRenderer {
    layout: BindGroupLayout,
    module: ShaderModule,
    pipeline: Option<(TextureFormat, RenderPipeline)>,
    none: TextureView,
}

impl FallingRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu))?
    }

    fn create(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let none = texture_2d(
            d,
            "no roof",
            1,
            1,
            TextureFormat::Depth32Float,
            TextureUsages::TEXTURE_BINDING,
        )?;
        Ok(Self {
            layout: d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("falling"),
                entries: &[
                    uniform_entry(0),
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::VERTEX,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Depth,
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            }),
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("falling"),
                source: ShaderSource::Wgsl(include_str!("falling.wgsl").into()),
            }),
            pipeline: None,
            none: none.create_view(&Default::default()),
        })
    }

    /// Draws one kind. With a `roof` map it stays outside, and rain splashes
    /// on what it hits. `right` and `up` are the camera's.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: Mat4,
        eye: Vec3,
        [right, up]: [Vec3; 2],
        falling: &Falling,
        roof: Option<&RoofMap>,
    ) -> GraphicsResult<CommandBuffer> {
        if target.depth.is_none() {
            return Err(error("weather needs a target with a depth"));
        }
        if self
            .pipeline
            .as_ref()
            .is_none_or(|(f, _)| *f != target.format)
        {
            let strip = PrimitiveTopology::TriangleStrip;
            let blend = Some(BlendState::ALPHA_BLENDING);
            let pipeline = checked(gpu, || {
                over(gpu, &self.layout, &self.module, target.format, blend, strip)
            })?;
            self.pipeline = Some((target.format, pipeline));
        }
        let amount = falling.amount.clamp(0.0, 1.0);
        let wind = Vec3::new(falling.wind[0], 0.0, falling.wind[1]);
        let (velocity, size, shape, most, splashes) = match falling.kind {
            FallingKind::Rain => (
                Vec3::NEG_Y * 17.0 + wind * 0.6,
                26.0,
                [0.007, 0.035, 0.0],
                9000.0,
                3000.0,
            ),
            FallingKind::Snow => (
                Vec3::NEG_Y * 1.6 + wind * 0.5,
                24.0,
                [0.026, 0.0, 0.35],
                11000.0,
                0.0,
            ),
            FallingKind::Dust => (
                Vec3::NEG_Y * 0.2 + wind,
                36.0,
                [0.022, 0.012, 0.5],
                9000.0,
                0.0,
            ),
        };
        let drops = (most * amount).ceil();
        let splashes = if roof.is_some() {
            (splashes * amount).ceil()
        } else {
            0.0
        };
        let along = |v: f32| (f64::from(v) * falling.time).rem_euclid(size) as f32;
        let kind = match falling.kind {
            FallingKind::Rain => 0.0,
            FallingKind::Snow => 1.0,
            FallingKind::Dust => 2.0,
        };
        let time = falling.time.rem_euclid(TIME_WRAP) as f32;
        let place = roof.map_or(Mat4::IDENTITY, |r| r.view_projection);
        let c = falling.color;
        let data = view_projection
            .to_cols_array()
            .into_iter()
            .chain(place.to_cols_array())
            .chain([eye.x, eye.y, eye.z, size as f32])
            .chain([
                along(velocity.x),
                along(velocity.y),
                along(velocity.z),
                kind,
            ])
            .chain([velocity.x, velocity.y, velocity.z, time])
            .chain(c)
            .chain([right.x, right.y, right.z])
            .chain([f32::from(u8::from(roof.is_some()))])
            .chain([up.x, up.y, up.z, drops])
            .chain([shape[0], shape[1], shape[2], 0.0]);
        let data = uniform(gpu, "falling", &floats(data));
        let map = roof.map_or(&self.none, |r| &r.depth);
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("falling"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, data.as_entire_binding()),
                (1, BindingResource::TextureView(map)),
            ]),
        });
        let mut encoder = gpu.encoder("falling");
        {
            let mut pass = begin(&mut encoder, target);
            pass.set_pipeline(&self.pipeline.as_ref().expect("made above").1);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..4, 0..(drops + splashes) as u32);
        }
        Ok(encoder.finish())
    }
}

impl Fog {
    /// The haze of a sky that hides what is far away.
    pub fn haze(sky: &SkyNow) -> Option<Self> {
        (sky.sight > 0.0).then_some(Self {
            color: sky.haze,
            start: sky.sight * 0.02,
            end: sky.sight,
            height: None,
            scattering: 0.0,
            shafts: 0,
        })
    }
}
