//! Light and darkness for 2D scenes, whatever draws them.
//!
//! [`Lights2D`] works out how bright every pixel is and multiplies a picture
//! with it that is already drawn: with [`Lamp`]s, with the shadows of tiles
//! and boxes, and with daylight that falls into caves ([`LightTiles`]). What
//! is drawn afterwards, such as a score or something that glows, stays
//! bright.
//!
//! In a [`Canvas`](crate::Canvas) that is a custom pass between the two:
//!
//! ```no_run
//! use quasar_render_2d::lights::{Lamp, LightScene, LightSettings, Lights2D};
//! use quasar_render_2d::{Canvas, Rect, Renderer2D, Textures};
//!
//! let mut renderer = Renderer2D::headless()?;
//! let mut lights = None;
//! let mut canvas = Canvas::new(320, 180)?;
//! canvas.rect(Rect::new(0.0, 0.0, 320.0, 180.0), [90, 140, 90, 255]);
//! canvas.custom_pass(0);
//! canvas.text([4.0, 4.0], "SCORE 12", 1.0, [255; 4]);
//! let torch = Lamp { at: [160.0, 90.0, 0.0].into(), range: 60.0, ..Lamp::default() };
//! let settings = LightSettings { daylight: [0.0; 3], ..LightSettings::default() };
//! let image = renderer.render_to_image_with(&canvas, &Textures::default(), &mut |pass| {
//!     let to_clip = pass.local_to_clip();
//!     let scene = LightScene { settings, lamps: &[torch], ..LightScene::default() };
//!     if lights.is_none() {
//!         lights = Some(Lights2D::new(pass.gpu)?);
//!     }
//!     let lights = lights.as_mut().unwrap();
//!     lights.draw(pass.gpu, pass.encoder, pass.target, to_clip, scene)?;
//!     Ok(())
//! })?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use field::{Blocker, ray};
use quasar_frame::{
    Gpu, GraphicsResult, RenderTarget, bind_entries, rgba8_texture, texture_2d, validation_scope,
};
use quasar_math::{Affine2, Affine3A, Frustum, Mat2, Mat4, Vec2, Vec3};
use std::collections::HashMap;
use vulkanic_gal::util::{BufferInitDescriptor, DeviceExt};
use vulkanic_gal::*;

mod field;
pub use field::{LightTiles, Region, TileLight, TileReader};

/// How dark a scene is, and what its light looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightSettings {
    /// The light that is everywhere, as linear RGB.
    pub ambient: [f32; 3],
    /// The light of the sky. With [`LitTiles`] it falls where no tile covers
    /// it and shines a little way in from there; without, it is everywhere.
    pub daylight: [f32; 3],
    /// How many tiles daylight and the light of tiles reach into the dark.
    pub reach: f32,
    /// How far the light of a lamp with sharp shadows gets into what stops
    /// it, in world units, so that walls can be seen.
    pub wall_depth: f32,
    /// Draws light in squares of this size in world units, for pixel art;
    /// 0 for smooth light.
    pub pixel: f32,
    /// The brightest that lights can make a place together. At 1 a picture is
    /// never brighter than it was painted; more lets lamps glare.
    pub brightest: f32,
    /// How many steps of brightness there are from dark to light; 0 for
    /// smooth light.
    pub levels: u32,
}

impl Default for LightSettings {
    fn default() -> Self {
        Self {
            ambient: [0.1; 3],
            daylight: [0.9; 3],
            reach: 16.0,
            wall_depth: 0.5,
            pixel: 0.0,
            brightest: 1.25,
            levels: 0,
        }
    }
}

/// What walls do to a [`Lamp`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LampWalls {
    /// Its light spreads through open tiles, also around corners, and only a
    /// little into solid ones. Without tiles nothing stops it.
    #[default]
    Around,
    /// Solid tiles and [`LightScene::blockers`] throw sharp shadows.
    Shadows,
    /// Nothing stops it.
    Through,
}

/// A light: a torch, a beam, a glowing mushroom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    /// Where it is in the world.
    pub at: Vec3,
    /// Linear RGB, times how bright it is. See [`flicker`].
    pub color: [f32; 3],
    /// How far it reaches, in world units.
    pub range: f32,
    pub walls: LampWalls,
    /// For `Shadows`: how soft their edges are, from 0 to 1.
    pub softness: f32,
    /// For `Shadows` and `Through`: how wide its beam is in degrees. 360
    /// shines every way.
    pub angle: f32,
    /// Where the middle of the beam points, in radians from X toward Y.
    pub toward: f32,
}

impl Default for Lamp {
    fn default() -> Self {
        Self {
            at: Vec3::ZERO,
            color: [1.0, 0.85, 0.6],
            range: 8.0,
            walls: LampWalls::Around,
            softness: 0.1,
            angle: 360.0,
            toward: 0.0,
        }
    }
}

impl Lamp {
    fn shines(&self) -> bool {
        self.range > 1e-3
            && self.at.is_finite()
            && self.color.iter().all(|c| c.is_finite())
            && self.color.iter().any(|c| *c > 0.0)
    }
}

/// How bright a flickering light is `seconds` after the game started, from
/// 0 to 1. `amount` is how much it flickers, from 0 to 1, and `speed` how
/// often in a second. Lights with different `seed`s flicker each in their own
/// way.
pub fn flicker(seconds: f32, amount: f32, speed: f32, seed: u32) -> f32 {
    if amount <= 0.0 {
        return 1.0;
    }
    // Three waves that are never in step look random enough.
    let own = (seed.wrapping_mul(0x9e37_79b9) >> 16) as f32 / 1000.0;
    let t = seconds * speed * std::f32::consts::TAU + own;
    let wave = (t.sin() + (t * 0.61 + own).sin() + (t * 1.73 + own * 2.0).sin()) / 6.0 + 0.5;
    1.0 - amount.min(1.0) * wave
}

/// The tiles of a [`LightScene`].
pub struct LitTiles<'a> {
    pub tiles: &'a mut LightTiles,
    /// The way from the world into tiles, where each is 1 wide and high.
    pub into: Affine3A,
    /// The first row without daylight, also where no tile is.
    pub underground: i32,
}

/// A corner of a [`Glow`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowCorner {
    pub at: Vec3,
    pub uv: [f32; 2],
    /// How brightly it is seen in the dark, from 0 to 1.
    pub bright: f32,
}

/// The shape of something in the picture that can be seen in the dark.
#[derive(Clone, Debug)]
pub struct Glow {
    /// Its alpha is the shape; without one the triangles are.
    pub picture: Option<TextureView>,
    /// Smooths the picture where it is drawn larger.
    pub smooth: bool,
    /// Triangles.
    pub corners: Vec<GlowCorner>,
}

/// All that gives or stops light in one picture.
#[derive(Default)]
pub struct LightScene<'a> {
    pub settings: LightSettings,
    pub lamps: &'a [Lamp],
    /// What throws shadows: boxes, as the way from a square of 1 by 1 around
    /// the origin into the world.
    pub blockers: &'a [Affine2],
    pub tiles: Option<LitTiles<'a>>,
    pub glows: &'a [Glow],
}

fn flat(place: &Affine3A) -> Affine2 {
    Affine2 {
        matrix2: Mat2::from_cols(
            place.matrix3.x_axis.truncate(),
            place.matrix3.y_axis.truncate(),
        ),
        translation: Vec3::from(place.translation).truncate(),
    }
}

/// How many directions there are around a light with sharp shadows.
const RAYS: u32 = 1024;
/// Most lights with sharp shadows in view; more shine through walls.
const MAX_SHADOWS: usize = 64;
const LIGHT_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// A corner of something drawn into the picture of light. What `a` and `b`
/// are is up to the shader.
#[derive(Clone, Copy)]
struct Corner {
    at: Vec3,
    uv: [f32; 2],
    a: [f32; 4],
    b: [f32; 4],
}

impl Corner {
    const FLOATS: usize = 13;
    const ATTRIBUTES: [VertexAttribute; 4] =
        vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4];

    fn write(&self, out: &mut Vec<u8>) {
        let all = self.at.to_array().into_iter();
        for v in all.chain(self.uv).chain(self.a).chain(self.b) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pass {
    Field,
    Lamp,
    Glow,
    Apply(TextureFormat),
}

/// Corners in threes, drawn with one image.
struct Batch {
    pass: Pass,
    image: BindGroup,
    corners: std::ops::Range<u32>,
}

/// A picture of numbers that is made anew when its size changes.
#[derive(Default)]
struct Numbers(Option<Texture>);

impl Numbers {
    /// Fills it with `texels`, row by row.
    fn write(
        &mut self,
        gpu: &Gpu,
        format: TextureFormat,
        size: [u32; 2],
        texels: &[u8],
    ) -> GraphicsResult<TextureView> {
        let fits = |t: &Texture| [t.width(), t.height()] == size;
        let texture = match self.0.take().filter(fits) {
            Some(texture) => texture,
            None => texture_2d(
                &gpu.device,
                "light in tiles",
                size[0],
                size[1],
                format,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            )?,
        };
        gpu.queue.write_texture(
            texture.as_image_copy(),
            texels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(texels.len() as u32 / size[1]),
                rows_per_image: None,
            },
            texture.size(),
        );
        let view = texture.create_view(&Default::default());
        self.0 = Some(texture);
        Ok(view)
    }
}

/// A number with 16 bits, for pictures. It has to be 0 or more.
fn half(v: f32) -> [u8; 2] {
    let bits = v.clamp(0.0, 60_000.0).to_bits();
    let exponent = (bits >> 23) as i32 - 112;
    let small = if exponent <= 0 {
        0
    } else {
        ((exponent as u32) << 10 | (bits >> 13) & 0x3ff) as u16
    };
    small.to_le_bytes()
}

/// Draws [`LightScene`]s into pictures. It keeps what the next one can use
/// again, so there has to be one for each picture that is lit in the same
/// submission.
pub struct Lights2D {
    module: ShaderModule,
    view_layout: BindGroupLayout,
    image_layout: BindGroupLayout,
    layout: PipelineLayout,
    pipelines: HashMap<Pass, RenderPipeline>,
    smooth: Sampler,
    sharp: Sampler,
    white: TextureView,
    map: Option<Texture>,
    field: Numbers,
    shadows: Numbers,
}

impl Lights2D {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let device = &gpu.device;
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        };
        let view_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("2D light view"),
            entries: &[entry(
                0,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            )],
        });
        let image_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("2D light image"),
            entries: &[
                entry(
                    0,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
            ],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("2D light"),
            bind_group_layouts: &[Some(&view_layout), Some(&image_layout)],
            immediate_size: 0,
        });
        let module = validation_scope(gpu, || {
            device.create_shader_module(ShaderModuleDescriptor {
                label: Some("2D light"),
                source: ShaderSource::Wgsl(include_str!("lights/lights.wgsl").into()),
            })
        })?;
        let sampler = |filter| {
            device.create_sampler(&SamplerDescriptor {
                label: Some("2D light"),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        Ok(Self {
            module,
            view_layout,
            image_layout,
            layout,
            pipelines: HashMap::new(),
            smooth: sampler(FilterMode::Linear),
            sharp: sampler(FilterMode::Nearest),
            white: rgba8_texture(gpu, "2D light white", 1, 1, &[255; 4])?.1,
            map: None,
            field: Numbers::default(),
            shadows: Numbers::default(),
        })
    }

    fn pipeline(&mut self, gpu: &Gpu, pass: Pass) {
        if self.pipelines.contains_key(&pass) {
            return;
        }
        let (corner, color) = match pass {
            Pass::Field => ("corner", "field"),
            Pass::Lamp => ("lamp_corner", "lamp"),
            Pass::Glow => ("glow_corner", "glow"),
            Pass::Apply(_) => ("everywhere", "apply"),
        };
        let mix = |src_factor, dst_factor, operation| BlendComponent {
            src_factor,
            dst_factor,
            operation,
        };
        let one = BlendFactor::One;
        let blend = match pass {
            Pass::Field | Pass::Lamp => mix(one, one, BlendOperation::Add),
            Pass::Glow => mix(one, one, BlendOperation::Max),
            Pass::Apply(_) => mix(BlendFactor::Dst, BlendFactor::Zero, BlendOperation::Add),
        };
        let buffers = [Some(VertexBufferLayout {
            array_stride: (Corner::FLOATS * 4) as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &Corner::ATTRIBUTES,
        })];
        let format = match pass {
            Pass::Apply(format) => format,
            _ => LIGHT_FORMAT,
        };
        let pipeline = gpu
            .device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(color),
                layout: Some(&self.layout),
                vertex: VertexState {
                    module: &self.module,
                    entry_point: Some(corner),
                    compilation_options: Default::default(),
                    buffers: match pass {
                        Pass::Apply(_) => &[],
                        _ => &buffers,
                    },
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &self.module,
                    entry_point: Some(color),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend: Some(BlendState {
                            color: blend,
                            alpha: BlendComponent::REPLACE,
                        }),
                        write_mask: ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        self.pipelines.insert(pass, pipeline);
    }

    fn image(&self, gpu: &Gpu, view: &TextureView, smooth: bool) -> BindGroup {
        gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("2D light image"),
            layout: &self.image_layout,
            entries: &bind_entries([
                (0, BindingResource::TextureView(view)),
                (
                    1,
                    BindingResource::Sampler(if smooth { &self.smooth } else { &self.sharp }),
                ),
            ]),
        })
    }

    /// The light in tiles, as something to draw.
    fn tiles(
        &mut self,
        gpu: &Gpu,
        settings: &LightSettings,
        lamps: &[Lamp],
        lit: &mut LitTiles<'_>,
    ) -> GraphicsResult<Option<(TextureView, [Corner; 6])>> {
        let region = lit.tiles.region();
        if region.size().contains(&0) {
            return Ok(None);
        }
        let reach = settings.reach.clamp(0.5, field::MARGIN as f32);
        let glow = lit.tiles.glow(settings.daylight, lit.underground, reach);
        let mut light = glow.to_vec();
        // Along X is as good as any way: tiles are square, nearly always.
        let tiles_a_unit = lit.into.matrix3.x_axis.length();
        for lamp in lamps.iter().filter(|l| l.walls == LampWalls::Around) {
            let at = lit.into.transform_point3(lamp.at);
            let range = (lamp.range * tiles_a_unit).min(field::MAX_TILES as f32);
            lit.tiles
                .spread([at.x, at.y], range, lamp.color, &mut light);
        }
        let texels: Vec<u8> = light
            .iter()
            .flat_map(|c| [half(c[0]), half(c[1]), half(c[2]), half(1.0)])
            .flatten()
            .collect();
        let size = region.size().map(|v| v as u32);
        let view = self.field.write(gpu, LIGHT_FORMAT, size, &texels)?;
        let out = lit.into.inverse();
        let a = [
            region.least[0] as f32,
            region.least[1] as f32,
            settings.pixel.max(0.0) * tiles_a_unit,
            0.0,
        ];
        let corners = [[0, 0], [1, 0], [1, 1], [0, 0], [1, 1], [0, 1]].map(|[x, y]| {
            let uv = [
                [region.least[0], region.most[0]][x] as f32,
                [region.least[1], region.most[1]][y] as f32,
            ];
            Corner {
                at: out.transform_point3(Vec3::new(uv[0], uv[1], 0.0)),
                uv,
                a,
                b: [0.0; 4],
            }
        });
        Ok(Some((view, corners)))
    }

    /// The lights that are drawn one by one, and their shadows.
    fn lamps(
        &mut self,
        gpu: &Gpu,
        to_clip: Mat4,
        scene: &LightScene<'_>,
        lamps: &[Lamp],
        out: &mut Vec<Corner>,
    ) -> GraphicsResult<Option<TextureView>> {
        let boxes: Vec<(Blocker, Vec2, f32)> = scene
            .blockers
            .iter()
            .filter(|b| b.is_finite() && b.matrix2.determinant().abs() > 1e-8)
            .map(|b| {
                let half = (b.matrix2.x_axis.abs() + b.matrix2.y_axis.abs()) / 2.0;
                (b.inverse(), b.translation, half.length())
            })
            .collect();
        let cells = scene.tiles.as_ref().map(|t| (&*t.tiles, flat(&t.into)));
        let view = Frustum::new(to_clip);
        let mut far = Vec::new();
        let mut rows = 0;
        for lamp in lamps {
            if lamp.walls == LampWalls::Around && cells.is_some() {
                continue;
            }
            let at = lamp.at;
            let range = lamp.range;
            if !view.sees_box(at - range, at + range) {
                continue;
            }
            let mut row = -1.0;
            if lamp.walls == LampWalls::Shadows && rows < MAX_SHADOWS {
                row = rows as f32;
                rows += 1;
                let from = at.truncate();
                let near: Vec<Blocker> = boxes
                    .iter()
                    .filter(|(_, middle, half)| middle.distance(from) < range + half)
                    .map(|b| b.0)
                    .collect();
                for i in 0..RAYS {
                    let turn = (i as f32 + 0.5) / RAYS as f32 * std::f32::consts::TAU;
                    let gone = ray(from, Vec2::from_angle(turn), range, cells, &near);
                    let gone = if gone < range {
                        gone + scene.settings.wall_depth.max(0.0)
                    } else {
                        range * 2.0
                    };
                    far.extend(half(gone / range));
                }
            }
            let [r, g, b] = lamp.color;
            let beam = lamp.angle.clamp(0.0, 360.0) / 2.0;
            let beam = if beam >= 180.0 {
                -1.0
            } else {
                beam.to_radians().cos().max(-0.999)
            };
            for [x, y] in [[-1, -1], [1, -1], [1, 1], [-1, -1], [1, 1], [-1, 1]] {
                let way = Vec2::new(x as f32, y as f32) * range;
                out.push(Corner {
                    at: at + way.extend(0.0),
                    uv: way.to_array(),
                    a: [r, g, b, range],
                    b: [row, lamp.softness.clamp(0.0, 1.0), beam, lamp.toward],
                });
            }
        }
        if rows == 0 {
            return Ok(None);
        }
        let size = [RAYS, rows as u32];
        let view = self
            .shadows
            .write(gpu, TextureFormat::R16Float, size, &far)?;
        Ok(Some(view))
    }

    /// Records into `encoder` how the picture in `target` is multiplied with
    /// the light of `scene`. `to_clip` leads from the world to the screen; in
    /// a canvas it is [`CustomPassContext::local_to_clip`]. Returns how many
    /// draws that takes.
    ///
    /// [`CustomPassContext::local_to_clip`]: crate::CustomPassContext::local_to_clip
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        target: &RenderTarget,
        to_clip: Mat4,
        mut scene: LightScene<'_>,
    ) -> GraphicsResult<usize> {
        let settings = scene.settings;
        let lamps = scene.lamps.iter().filter(|l| l.shines());
        let lamps: Vec<Lamp> = lamps
            .map(|l| Lamp {
                color: l.color.map(|c| c.max(0.0)),
                ..*l
            })
            .collect();
        let mut corners = Vec::new();
        let mut batches = Vec::new();
        if let Some(lit) = &mut scene.tiles {
            if let Some((view, square)) = self.tiles(gpu, &settings, &lamps, lit)? {
                batches.push(Batch {
                    pass: Pass::Field,
                    image: self.image(gpu, &view, true),
                    corners: 0..6,
                });
                corners.extend(square);
            } else {
                scene.tiles = None;
            }
        }
        let first = corners.len() as u32;
        let shadows = self.lamps(gpu, to_clip, &scene, &lamps, &mut corners)?;
        if corners.len() as u32 > first {
            let view = shadows.as_ref().unwrap_or(&self.white);
            batches.push(Batch {
                pass: Pass::Lamp,
                image: self.image(gpu, view, false),
                corners: first..corners.len() as u32,
            });
        }
        for glow in scene.glows.iter().filter(|g| !g.corners.is_empty()) {
            let first = corners.len() as u32;
            corners.extend(glow.corners.iter().map(|c| Corner {
                at: c.at,
                uv: c.uv,
                a: [c.bright, 0.0, 0.0, 0.0],
                b: [0.0; 4],
            }));
            let picture = glow.picture.as_ref().unwrap_or(&self.white);
            batches.push(Batch {
                pass: Pass::Glow,
                image: self.image(gpu, picture, glow.smooth),
                corners: first..corners.len() as u32,
            });
        }
        let (width, height) = target.size();
        let fits = |t: &Texture| (t.width(), t.height()) == (width, height);
        let map = match self.map.take().filter(fits) {
            Some(map) => map,
            None => texture_2d(
                &gpu.device,
                "2D light",
                width,
                height,
                LIGHT_FORMAT,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )?,
        };
        let map_view = map.create_view(&Default::default());
        self.map = Some(map);
        let apply = Pass::Apply(target.format);
        validation_scope(gpu, || {
            for pass in batches.iter().map(|b| b.pass).chain([apply]) {
                self.pipeline(gpu, pass);
            }
        })?;
        let mut view = Vec::with_capacity(80);
        let rest = [
            settings.pixel.max(0.0),
            settings.levels as f32,
            settings.brightest.max(0.0),
            0.0,
        ];
        let all = to_clip.to_cols_array();
        for v in all.into_iter().chain(rest) {
            view.extend_from_slice(&v.to_le_bytes());
        }
        let buffer = |label, contents: &[u8], usage| {
            gpu.device.create_buffer_init(&BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let view = buffer("2D light view", &view, BufferUsages::UNIFORM);
        let view = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("2D light view"),
            layout: &self.view_layout,
            entries: &bind_entries([(0, view.as_entire_binding())]),
        });
        // Without a map, the sky is everywhere.
        let sky = if scene.tiles.is_none() {
            settings.daylight
        } else {
            [0.0; 3]
        };
        let [r, g, b] = [0, 1, 2].map(|i| f64::from((settings.ambient[i] + sky[i]).max(0.0)));
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("2D light"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &map_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color { r, g, b, a: 1.0 }),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if !batches.is_empty() {
            let mut bytes = Vec::with_capacity(corners.len() * Corner::FLOATS * 4);
            for corner in &corners {
                corner.write(&mut bytes);
            }
            let corners = buffer("2D light corners", &bytes, BufferUsages::VERTEX);
            pass.set_bind_group(0, &view, &[]);
            pass.set_vertex_buffer(0, corners.slice(..));
            for batch in &batches {
                pass.set_pipeline(&self.pipelines[&batch.pass]);
                pass.set_bind_group(1, &batch.image, &[]);
                pass.draw(batch.corners.clone(), 0..1);
            }
        }
        drop(pass);
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("2D light on the scene"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &target.color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines[&apply]);
        pass.set_bind_group(0, &view, &[]);
        pass.set_bind_group(1, &self.image(gpu, &map_view, false), &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        Ok(batches.len() + 1)
    }

    /// Lets go of what was kept for the next picture.
    pub fn release_targets(&mut self) {
        self.map = None;
        self.field = Numbers::default();
        self.shadows = Numbers::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_hold_what_light_needs() {
        let back = |v: f32| {
            let bits = u32::from(u16::from_le_bytes(half(v)));
            if bits == 0 {
                return 0.0;
            }
            f32::from_bits((((bits >> 10) + 112) << 23) | ((bits & 0x3ff) << 13))
        };
        for v in [0.0, 0.001, 0.25, 0.3333, 1.0, 1.7, 40.0] {
            assert!((back(v) - v).abs() <= v / 1000.0, "{v}: {}", back(v));
        }
        assert_eq!(back(f32::INFINITY), 60_000.0);
        assert_eq!(back(-3.0), 0.0);
    }

    #[test]
    fn a_flicker_stays_between_dark_and_full() {
        assert_eq!(flicker(3.0, 0.0, 8.0, 1), 1.0);
        let all: Vec<f32> = (0..500)
            .map(|i| flicker(i as f32 * 0.01, 0.4, 8.0, 7))
            .collect();
        assert!(all.iter().all(|v| (0.6 - 1e-5..=1.0 + 1e-5).contains(v)));
        assert!(all.iter().any(|v| *v < 0.75) && all.iter().any(|v| *v > 0.85));
        assert_ne!(flicker(1.0, 0.4, 8.0, 1), flicker(1.0, 0.4, 8.0, 2));
    }

    /// A white canvas in units of half a pixel, darkened by `scene`, with a
    /// square drawn afterwards at its top left.
    fn draw(
        scene: &mut dyn FnMut() -> LightScene<'static>,
    ) -> impl Fn(u32, u32) -> [u8; 3] + use<> {
        use crate::{Canvas, Rect, Renderer2D, Textures, Transform2D};
        let mut canvas = Canvas::new(80, 40).unwrap();
        canvas.rect(Rect::new(0.0, 0.0, 80.0, 40.0), [255; 4]);
        canvas.set_transform(Transform2D::scale(0.5, 0.5));
        canvas.custom_pass(0);
        canvas.rect(Rect::new(0.0, 0.0, 8.0, 8.0), [255; 4]);
        let gpu = Gpu::headless().unwrap();
        let mut lights = Lights2D::new(&gpu).unwrap();
        let mut renderer = Renderer2D::from_gpu(gpu).unwrap();
        let mut image = Vec::new();
        // What is kept has to be good for the next picture too.
        for _ in 0..2 {
            let record = &mut |pass: crate::CustomPassContext<'_>| {
                let to_clip = pass.local_to_clip();
                lights.draw(pass.gpu, pass.encoder, pass.target, to_clip, scene())?;
                Ok(())
            };
            image = renderer
                .render_to_image_with(&canvas, &Textures::default(), record)
                .unwrap();
        }
        move |x, y| {
            let i = (y * 80 + x) as usize * 4;
            [image[i], image[i + 1], image[i + 2]]
        }
    }

    const DARK: LightSettings = LightSettings {
        ambient: [0.0; 3],
        daylight: [0.0; 3],
        reach: 6.0,
        wall_depth: 0.0,
        pixel: 0.0,
        brightest: 1.0,
        levels: 0,
    };

    #[test]
    #[ignore = "needs a GPU"]
    fn gpu_lamps_and_shadows_in_a_canvas() {
        let lamp = Lamp {
            at: Vec3::new(80.0, 40.0, 0.0),
            color: [1.0, 0.5, 0.0],
            range: 60.0,
            walls: LampWalls::Shadows,
            softness: 0.0,
            ..Lamp::default()
        };
        let beam = Lamp {
            angle: 90.0,
            toward: std::f32::consts::FRAC_PI_2,
            ..lamp
        };
        let wall = Affine2::from_scale_angle_translation(
            Vec2::new(4.0, 20.0),
            0.0,
            Vec2::new(100.0, 40.0),
        );
        let scene = |lamp: &'static [Lamp], blockers: &'static [Affine2]| LightScene {
            settings: DARK,
            lamps: lamp,
            blockers,
            ..LightScene::default()
        };
        let lamps: &'static [Lamp] = Vec::leak(vec![lamp, beam]);
        let walls: &'static [Affine2] = Vec::leak(vec![wall, Affine2::ZERO]);
        let at = draw(&mut || scene(&lamps[..1], walls));
        assert_eq!(at(1, 1), [255; 3], "drawn after the light");
        assert_eq!(at(1, 38), [0; 3], "out of reach");
        let near = at(40, 20);
        assert!(near[0] > 250 && (126..=128).contains(&near[1]) && near[2] == 0);
        assert_eq!(at(60, 20), [0; 3], "behind the wall");
        assert!(at(20, 20)[0] > 60, "on the other side");
        // Y goes down in a canvas, and so does a quarter turn.
        let at = draw(&mut || scene(&lamps[1..], &[]));
        assert!(at(40, 30)[0] > 100 && at(40, 10) == [0; 3]);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn gpu_daylight_in_tiles_of_a_canvas() {
        // Ten by five tiles of 16 units: rock from the third row on, with a
        // lamp in it, which the sky doesn't reach.
        let into = Affine3A::from_scale(Vec3::new(1.0 / 16.0, 1.0 / 16.0, 1.0));
        let settings = LightSettings {
            daylight: [1.0; 3],
            reach: 1.0,
            ..DARK
        };
        let region = Region {
            least: [0, 0],
            most: [10, 5],
        };
        let at = draw(&mut || {
            let tiles = Box::leak(Box::<LightTiles>::default());
            tiles.read(region, |out| {
                for (x, y) in (2..5).flat_map(|y| (0..10).map(move |x| (x, y))) {
                    let light = [0.0, if (x, y) == (8, 4) { 1.0 } else { 0.0 }, 0.0];
                    out.add(
                        x,
                        y,
                        TileLight {
                            light,
                            covers: true,
                            solid: true,
                        },
                    );
                }
            });
            LightScene {
                settings,
                tiles: Some(LitTiles {
                    tiles,
                    into,
                    underground: i32::MAX,
                }),
                ..LightScene::default()
            }
        });
        assert_eq!(at(40, 4), [255; 3], "the sky");
        assert_eq!(at(4, 36), [0; 3], "deep down");
        let lamp = at(68, 36);
        assert!(lamp[1] > 230 && lamp[0] < 5, "{lamp:?}");
    }
}
