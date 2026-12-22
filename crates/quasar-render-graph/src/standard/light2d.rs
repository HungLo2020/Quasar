//! The part `lights 2d`: darkness and light in 2D scenes with
//! [`Lighting2d`].
//!
//! It draws how bright every pixel is into a picture of its own: the ambient
//! light, the light in the tiles of the map ([`field`]), lights without a map
//! or with sharp shadows, and the shapes of what glows. In [`Step::Post`],
//! before the looks, the scene is multiplied with it. Without a
//! [`Lighting2d`] it does nothing at all.
use super::facing::Facing;
use super::objects::{Image, Pictures};
use super::particles::ParticleFrame;
use super::{
    LIGHTS_2D_ORDER, StandardFrame, StandardPart, StandardParts, Step, StepContext, TileMapFrame,
    TileMapItem,
};
use crate::runtime::Extracted;
use field::{Blocker, Cells, Region, ray};
use quasar_components::{
    BlocksLight, DrawnTransforms, GlobalTransform, InLevel, Light2d, LightWalls, Lighting2d,
    MotionSystems, Sprite, ViewedLevel,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, bind_entries, texture_2d, validation_scope};
use quasar_math::{Affine2, Affine3A, Mat2, Mat4, Vec2, Vec3};
use quasar_runtime::{App, Extract, FrameTime};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use vulkanic_gal::util::{BufferInitDescriptor, DeviceExt};
use vulkanic_gal::*;

mod field;

/// The lights of a 2D scene (in the extracted snapshot). It is there only
/// when the scene has [`Lighting2d`].
#[derive(Clone, Debug, PartialEq)]
pub struct Light2dFrame {
    pub settings: Lighting2d,
    /// Each with how bright it is right now, and where it is.
    pub lights: Vec<(Light2d, f32, Affine3A)>,
    /// What throws shadows: boxes, as the way from a square of 1 by 1 around
    /// the origin into the world.
    pub blockers: Vec<Affine2>,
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

/// Draws the light of 2D scenes.
pub(super) fn install(app: &mut App, parts: &StandardParts, root: &Path) {
    app.add_systems(Extract, extract_lights_2d.after(MotionSystems));
    let root = root.to_owned();
    parts.add(LIGHTS_2D_ORDER, "lights 2d", move |gpu| {
        Ok(Box::new(Lights2d::new(gpu, root.clone())?))
    });
}

/// `Extract`: copies the 2D lights into a [`Light2dFrame`].
pub fn extract_lights_2d(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    time: Option<Res<FrameTime>>,
    viewed: Option<Res<ViewedLevel>>,
    settings: Query<(Entity, &Lighting2d, Option<&InLevel>)>,
    lights: Query<(Entity, &Light2d, &GlobalTransform, &InLevel)>,
    blockers: Query<(
        Entity,
        &BlocksLight,
        &GlobalTransform,
        Option<&Sprite>,
        &InLevel,
    )>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    // One without a place is for all levels that have none of their own.
    let settings = settings.iter().filter(|(.., level)| viewed.shows(*level));
    let first = settings.min_by_key(|(e, _, level)| (level.is_none(), *e));
    let Some((_, settings, _)) = first else {
        return;
    };
    let seconds = time.map_or(0.0, |t| t.elapsed.as_secs_f32());
    let at = |e: Entity, g: &GlobalTransform| drawn.as_ref().map_or(*g, |d| d.get(e, g)).0;
    let lights = lights
        .iter()
        .filter(|(.., level)| viewed.shows(Some(level)));
    let mut lights: Vec<_> = lights.collect();
    lights.sort_unstable_by_key(|(e, ..)| *e);
    out.insert(Light2dFrame {
        settings: *settings,
        lights: lights
            .into_iter()
            .map(|(e, light, g, _)| {
                let bright = light.brightness(seconds, e.to_bits() as u32);
                (*light, bright, at(e, g))
            })
            .filter(|(light, bright, at)| {
                *bright > 0.0 && bright.is_finite() && light.range > 1e-3 && at.is_finite()
            })
            .collect(),
        blockers: blockers
            .iter()
            .filter(|(.., level)| viewed.shows(Some(level)))
            .map(|(e, blocks, g, sprite, _)| {
                let size = match (blocks.size, sprite) {
                    ([0.0, 0.0], Some(sprite)) => sprite.size,
                    (size, _) => size,
                };
                flat(&at(e, g)) * Affine2::from_scale(Vec2::from_array(size))
            })
            .filter(|b| b.is_finite() && b.matrix2.determinant().abs() > 1e-8)
            .collect(),
    });
}

/// How many directions there are around a light with sharp shadows.
const RAYS: u32 = 1024;
/// Most lights with sharp shadows in view; more shine through walls.
const MAX_SHADOWS: usize = 64;
/// Most tiles that are lit, along each side.
const MAX_TILES: i32 = 384;
/// Tiles around the view whose light can shine into it.
const MARGIN: i32 = 24;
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

/// Draws a [`Light2dFrame`].
pub(super) struct Lights2d {
    module: ShaderModule,
    view_layout: BindGroupLayout,
    image_layout: BindGroupLayout,
    layout: PipelineLayout,
    pipelines: HashMap<Pass, RenderPipeline>,
    smooth: Sampler,
    sharp: Sampler,
    white: Image,
    pictures: Pictures,
    map: Option<Texture>,
    tiles: Numbers,
    shadows: Numbers,
    cells: Cells,
    /// Daylight and the light of tiles, and what it was worked out for.
    glow: Vec<[f32; 4]>,
    glow_of: Option<([f32; 3], i32, f32)>,
}

impl Lights2d {
    pub fn new(gpu: &Gpu, root: PathBuf) -> GraphicsResult<Self> {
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
                source: ShaderSource::Wgsl(include_str!("light2d/light2d.wgsl").into()),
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
            white: Image::new(gpu, "2D light white", (1, 1), &[255; 4])?,
            pictures: Pictures::new(root),
            map: None,
            tiles: Numbers::default(),
            shadows: Numbers::default(),
            cells: Cells::default(),
            glow: Vec::new(),
            glow_of: None,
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

    /// The light in the tiles of `item`, as something to draw.
    fn tiles(
        &mut self,
        ctx: &StepContext<'_>,
        frame: &Light2dFrame,
        item: &TileMapItem,
        into: Affine3A,
    ) -> GraphicsResult<Option<(TextureView, [Corner; 6])>> {
        let settings = &frame.settings;
        let Some(region) = region(ctx.view.view_projection, into) else {
            return Ok(None);
        };
        let changed = self.cells.update(&item.grid, region);
        // The deepest row that daylight falls on.
        let under = into.transform_point3(Vec3::new(0.0, settings.underground, 0.0));
        let deepest = under.y.ceil().clamp(-1e9, 1e9) as i32;
        let reach = settings.reach.clamp(0.5, MARGIN as f32);
        let glow_of = Some((settings.daylight, deepest, reach));
        if changed || self.glow_of != glow_of {
            self.cells
                .glow(settings.daylight, deepest, reach, &mut self.glow);
            self.glow_of = glow_of;
        }
        let mut light = self.glow.clone();
        // Along X is as good as any way: tiles are square, nearly always.
        let tiles_a_unit = into.matrix3.x_axis.length();
        for (lamp, bright, at) in &frame.lights {
            if lamp.walls != LightWalls::Around {
                continue;
            }
            let at = into.transform_point3(at.translation.into());
            let color = lamp.color.map(|c| c.max(0.0) * bright);
            let range = (lamp.range * tiles_a_unit).min(MAX_TILES as f32);
            self.cells.spread([at.x, at.y], range, color, &mut light);
        }
        let texels: Vec<u8> = light
            .iter()
            .flat_map(|c| [half(c[0]), half(c[1]), half(c[2]), half(1.0)])
            .flatten()
            .collect();
        let size = region.size().map(|v| v as u32);
        let view = self.tiles.write(ctx.gpu, LIGHT_FORMAT, size, &texels)?;
        let out = into.inverse();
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
        ctx: &StepContext<'_>,
        frame: &Light2dFrame,
        tiles: Option<Affine3A>,
        out: &mut Vec<Corner>,
    ) -> GraphicsResult<Option<TextureView>> {
        let boxes: Vec<(Blocker, Vec2, f32)> = frame
            .blockers
            .iter()
            .map(|b| {
                let half = (b.matrix2.x_axis.abs() + b.matrix2.y_axis.abs()) / 2.0;
                (b.inverse(), b.translation, half.length())
            })
            .collect();
        let cells = tiles.map(|into| (&self.cells, flat(&into)));
        let mut far = Vec::new();
        let mut rows = 0;
        for (lamp, bright, place) in &frame.lights {
            if lamp.walls == LightWalls::Around && tiles.is_some() {
                continue;
            }
            let at = Vec3::from(place.translation);
            let range = lamp.range;
            if !seen(ctx.view.view_projection, at, range) {
                continue;
            }
            let mut row = -1.0;
            if lamp.walls == LightWalls::Shadows && rows < MAX_SHADOWS {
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
                        gone + frame.settings.wall_depth.max(0.0)
                    } else {
                        range * 2.0
                    };
                    far.extend(half(gone / range));
                }
            }
            let [r, g, b] = lamp.color.map(|c| c.max(0.0) * bright);
            let beam = lamp.angle.clamp(0.0, 360.0) / 2.0;
            let beam = if beam >= 180.0 {
                -1.0
            } else {
                beam.to_radians().cos().max(-0.999)
            };
            let toward = place.transform_vector3(Vec3::X);
            let toward = toward.y.atan2(toward.x);
            for [x, y] in [[-1, -1], [1, -1], [1, 1], [-1, -1], [1, 1], [-1, 1]] {
                let way = Vec2::new(x as f32, y as f32) * range;
                out.push(Corner {
                    at: at + way.extend(0.0),
                    uv: way.to_array(),
                    a: [r, g, b, range],
                    b: [row, lamp.softness.clamp(0.0, 1.0), beam, toward],
                });
            }
        }
        if rows == 0 {
            return Ok(None);
        }
        let size = [RAYS, rows as u32];
        let view = self
            .shadows
            .write(ctx.gpu, TextureFormat::R16Float, size, &far)?;
        Ok(Some(view))
    }

    /// The shapes of what can be seen in the dark.
    fn glowing(
        &mut self,
        ctx: &StepContext<'_>,
        corners: &mut Vec<Corner>,
        batches: &mut Vec<Batch>,
    ) {
        type Shape = (Vec<quasar_render_3d::Vertex>, Vec<u32>);
        let mut add = |image, (vertices, indices): Shape, bright: &dyn Fn(usize) -> f32| {
            let first = corners.len() as u32;
            corners.extend(indices.iter().map(|&i| {
                let v = &vertices[i as usize];
                Corner {
                    at: v.position.into(),
                    uv: v.uv,
                    a: [bright(i as usize), 0.0, 0.0, 0.0],
                    b: [0.0; 4],
                }
            }));
            batches.push(Batch {
                pass: Pass::Glow,
                image,
                corners: first..corners.len() as u32,
            });
        };
        let sprites = ctx.snapshot.get::<StandardFrame>();
        for item in sprites.map_or(&[][..], |f| &f.sprites) {
            let sprite = &item.sprite;
            let bright = sprite.glow.clamp(0.0, 1.0) * sprite.tint[3];
            if bright <= 0.0 || !Mat4::from_cols_array_2d(&item.world).is_finite() {
                continue;
            }
            if !item.picture.is_empty() {
                self.pictures.need(ctx.gpu, &item.picture, sprite.smooth);
            }
            let picture = self.pictures.get(&item.picture, sprite.smooth);
            let picture = picture.unwrap_or(&self.white);
            let image = self.image(ctx.gpu, &picture.view, sprite.smooth);
            let shape = super::sprites::squares(std::iter::once(item), picture.size);
            add(image, shape, &|_| bright);
        }
        let Some(particles) = ctx.snapshot.get::<ParticleFrame>() else {
            return;
        };
        let facing = Facing::new(ctx.view.view_projection);
        for item in particles.0.iter().filter(|p| p.effect.glow) {
            let picture = &item.effect.image;
            if !picture.is_empty() {
                self.pictures.need(ctx.gpu, picture, true);
            }
            let picture = self.pictures.get(picture, true).unwrap_or(&self.white);
            let image = self.image(ctx.gpu, &picture.view, true);
            let (vertices, colors, indices) =
                super::particles::squares(item, &facing, ctx.view.eye, ctx.view.forward);
            add(image, (vertices, indices), &|i| colors[i][3].min(1.0));
        }
    }

    fn light(&mut self, frame: &Light2dFrame, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let gpu = ctx.gpu;
        let settings = &frame.settings;
        let mut corners = Vec::new();
        let mut batches = Vec::new();
        let empty = TileMapFrame::default();
        let maps = ctx.snapshot.get().unwrap_or(&empty);
        let mut into = None;
        if let Some((item, way)) = map_of(maps)
            && let Some((view, square)) = self.tiles(ctx, frame, item, way)?
        {
            into = Some(way);
            batches.push(Batch {
                pass: Pass::Field,
                image: self.image(gpu, &view, true),
                corners: 0..6,
            });
            corners.extend(square);
        }
        let first = corners.len() as u32;
        let shadows = self.lamps(ctx, frame, into, &mut corners)?;
        if corners.len() as u32 > first {
            let view = shadows.as_ref().unwrap_or(&self.white.view);
            batches.push(Batch {
                pass: Pass::Lamp,
                image: self.image(gpu, view, false),
                corners: first..corners.len() as u32,
            });
        }
        self.glowing(ctx, &mut corners, &mut batches);
        let (width, height) = ctx.target.size();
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
        let apply = Pass::Apply(ctx.target.format);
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
        let all = ctx.view.view_projection.to_cols_array();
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
        let sky = if into.is_none() {
            settings.daylight
        } else {
            [0.0; 3]
        };
        let [r, g, b] = [0, 1, 2].map(|i| f64::from((settings.ambient[i] + sky[i]).max(0.0)));
        let mut encoder = gpu.encoder("2D light");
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
                view: &ctx.target.color,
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
        ctx.submit(encoder.finish());
        ctx.count(batches.len() as u64 + 1, 0);
        Ok(())
    }
}

/// The map that stops light, and the way from the world into its tiles: the
/// first one with solid tiles, or the first one.
fn map_of(maps: &TileMapFrame) -> Option<(&TileMapItem, Affine3A)> {
    let solid = |item: &&TileMapItem| item.grid.has_solid();
    let item = maps.0.iter().find(solid).or(maps.0.first())?;
    let [wide, high] = item.grid.tile_size();
    let tile = item.map.tile_size;
    let scale = Vec3::new(tile, -tile * high as f32 / wide as f32, 1.0);
    let place = Mat4::from_cols_array_2d(&item.world) * Mat4::from_scale(scale);
    let into = Affine3A::from_mat4(place.inverse());
    (place.is_finite() && into.is_finite()).then_some((item, into))
}

/// The tiles that can be seen or whose light can.
fn region(to_clip: Mat4, into: Affine3A) -> Option<Region> {
    let back = Mat4::from(into) * to_clip.inverse();
    let mut least = Vec2::INFINITY;
    let mut most = Vec2::NEG_INFINITY;
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        // Where the line of sight meets the plane of the map.
        let near = back.project_point3(Vec3::new(x, y, 0.0));
        let far = back.project_point3(Vec3::new(x, y, 1.0));
        let part = near.z / (near.z - far.z);
        let at = near + (far - near) * part;
        if !at.is_finite() || !(0.0..=1.0).contains(&part) {
            return None;
        }
        least = least.min(at.truncate());
        most = most.max(at.truncate());
    }
    // In steps, so that not every move of the camera changes it.
    let step = 8.0;
    let ends = [0, 1].map(|i| {
        let from = (least[i] / step).floor() * step;
        let to = (most[i] / step).ceil() * step;
        let from = (from.clamp(-1e9, 1e9) as i32).saturating_sub(MARGIN);
        let to = (to.clamp(-1e9, 1e9) as i32).saturating_add(MARGIN);
        let extra = (to - from - MAX_TILES).max(0) / 2;
        [from + extra, to - extra]
    });
    Some(Region {
        least: ends.map(|e| e[0]),
        most: ends.map(|e| e[1]),
    })
}

/// Whether a light can shine on something in view.
fn seen(to_clip: Mat4, at: Vec3, range: f32) -> bool {
    let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
        .map(|(x, y)| to_clip * (at + Vec3::new(x, y, 0.0) * range).extend(1.0));
    (0..2).all(|i| corners.iter().any(|c| c[i] > -c.w) && corners.iter().any(|c| c[i] < c.w))
}

impl StandardPart for Lights2d {
    fn name(&self) -> &str {
        "lights 2d"
    }

    fn problems(&self) -> &[String] {
        &self.pictures.problems
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::Post
            && let Some(frame) = ctx.snapshot.get::<Light2dFrame>()
        {
            self.light(frame, ctx)?;
        }
        Ok(())
    }

    fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.pictures.clear();
        self.map = None;
        self.tiles = Numbers::default();
        self.shadows = Numbers::default();
        self.cells = Cells::default();
        self.glow_of = None;
        Ok(())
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
    fn the_region_is_what_the_camera_sees_and_a_margin() {
        let view = Mat4::from_translation(Vec3::new(-100.0, 50.0, -10.0));
        let projection = quasar_render_3d::Mat4::orthographic(-20.0, 20.0, -10.0, 10.0, 0.0, 100.0);
        let to_clip = projection.unwrap().to_glam() * view;
        // Tiles of 2 units, Y down.
        let into = Affine3A::from_scale(Vec3::new(0.5, -0.5, 1.0));
        let region = region(to_clip, into).unwrap();
        assert_eq!(region.least, [40 - MARGIN, 16 - MARGIN]);
        assert_eq!(region.most, [64 + MARGIN, 32 + MARGIN]);
        assert!(seen(to_clip, Vec3::new(125.0, -50.0, 0.0), 6.0));
        assert!(!seen(to_clip, Vec3::new(125.0, -50.0, 0.0), 4.0));
    }
}
