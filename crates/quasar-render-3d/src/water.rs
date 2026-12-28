//! Water with waves, seen from above and from below.
use crate::lit_group::LitGroup;
use crate::sky::{SKY_WGSL, SkyScene};
use crate::*;
use quasar_math::Vec3;
use quasar_outdoors::{RiverPoint, Water, WaterSurface};

/// Water as it is this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterScene<'a> {
    pub water: &'a Water,
    pub surface: &'a WaterSurface,
    pub time: f64,
}

impl Fog {
    /// What one sees through at some depth under water. `light` is how
    /// bright it is above.
    pub fn under_water(water: &Water, depth: f32, light: [f32; 3]) -> Self {
        let clear = water.clear.max(0.1) * 3.0;
        // Darker further down.
        let dim = 0.35 + 0.65 * (-depth / clear).exp();
        Self {
            color: std::array::from_fn(|i| {
                let own = water.deep[i] * 1.6 + water.color[i] * 0.03;
                own * light[i] * dim
            }),
            sunward: None,
            start: 0.0,
            end: clear,
            height: None,
            scattering: 0.0,
            shafts: 0,
        }
    }
}

/// Around the eye: how many corners a ring has, how many rings there are,
/// and how wide the first is.
const SECTORS: u32 = 144;
const RINGS: u32 = 96;
const FIRST: f32 = 0.35;
/// How far it goes. Haze or the camera hides what is beyond.
const FAR: f32 = 20000.0;
/// Seconds until ripples start over. They jump then, but a longer time would
/// be too coarse in the shader.
const TIME_WRAP: f64 = 16384.0;
/// Cells across a river.
const ACROSS: usize = 8;
const VERTEX: u64 = 32;

struct Shape {
    vertices: Buffer,
    indices: Buffer,
    count: u32,
}

fn shape(gpu: &Gpu, vertices: &[[f32; 8]], indices: &[u32]) -> Shape {
    let buffer = |contents: &[u8], usage| {
        gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("water"),
            contents,
            usage,
        })
    };
    let points: Vec<u8> = vertices
        .as_flattened()
        .iter()
        .flat_map(|v| v.to_ne_bytes())
        .collect();
    let list: Vec<u8> = indices.iter().flat_map(|i| i.to_ne_bytes()).collect();
    Shape {
        vertices: buffer(&points, BufferUsages::VERTEX),
        indices: buffer(&list, BufferUsages::INDEX),
        count: indices.len() as u32,
    }
}

/// Rings around the eye, the widest first, so that what is near is drawn
/// over what is far.
fn rings(gpu: &Gpu) -> Shape {
    let mut vertices = Vec::new();
    let grow = (FAR / FIRST).powf(1.0 / (RINGS - 2) as f32);
    for ring in 0..RINGS {
        let r = if ring == 0 {
            0.0
        } else {
            FIRST * grow.powi(ring as i32 - 1)
        };
        for s in 0..SECTORS {
            // Every other ring is turned a little, for better triangles.
            let turn = (s as f32 + 0.5 * (ring % 2) as f32) / SECTORS as f32;
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            vertices.push([cos * r, 0.0, sin * r, 0.0, 1.0, 0.0, 0.0, 0.0]);
        }
    }
    let mut indices = Vec::new();
    for ring in (0..RINGS - 1).rev() {
        for s in 0..SECTORS {
            let next = (s + 1) % SECTORS;
            let (a, b) = (ring * SECTORS + s, ring * SECTORS + next);
            let (c, d) = (a + SECTORS, b + SECTORS);
            if ring % 2 == 0 {
                indices.extend([a, b, c, b, d, c]);
            } else {
                indices.extend([a, d, c, a, b, d]);
            }
        }
    }
    shape(gpu, &vertices, &indices)
}

fn river(gpu: &Gpu, points: &[RiverPoint]) -> Shape {
    let mut vertices = Vec::new();
    for (i, p) in points.iter().enumerate() {
        let side = Vec3::new(-p.along.z, 0.0, p.along.x);
        let (a, b) = (
            points[i.saturating_sub(1)].at,
            points[(i + 1).min(points.len() - 1)].at,
        );
        let steep = (a.y - b.y) / Vec3::new(b.x - a.x, 0.0, b.z - a.z).length().max(1e-3);
        for k in 0..=ACROSS {
            let across = k as f32 / ACROSS as f32 * 2.0 - 1.0;
            let at = p.at + side * across * p.width / 2.0;
            vertices.push([at.x, at.y, at.z, across, p.along.x, p.along.z, steep, 0.0]);
        }
    }
    let row = ACROSS as u32 + 1;
    let mut indices = Vec::new();
    for i in 0..points.len().saturating_sub(1) as u32 {
        for k in 0..ACROSS as u32 {
            let a = i * row + k;
            let (b, c, d) = (a + 1, a + row, a + row + 1);
            indices.extend([a, b, c, b, d, c]);
        }
    }
    shape(gpu, &vertices, &indices)
}

/// Draws water over a finished scene.
///
/// With [`Self::set_behind`] it bends what is seen through it and mirrors
/// what is around it; without, it is laid over the scene and mirrors only
/// the sky.
pub struct WaterRenderer {
    lights: LitGroup,
    layout: BindGroupLayout,
    module: ShaderModule,
    sampler: Sampler,
    pipeline: Option<(TextureFormat, bool, RenderPipeline)>,
    rings: Shape,
    /// Rivers by their points, and whether they were drawn this frame.
    rivers: Vec<(Vec<RiverPoint>, Shape, bool)>,
    behind: Option<Texture>,
    no_color: TextureView,
    no_depth: TextureView,
}

impl WaterRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu))?
    }

    fn create(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let buffer = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("water"),
            entries: &[
                buffer(0),
                buffer(1),
                image_entry(2, TextureViewDimension::D2, false),
                BindGroupLayoutEntry {
                    binding: 3,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                sampler_entry(4, false),
            ],
        });
        let source = format!(
            "{FULL_LIGHTING_WGSL}\n{SKY_WGSL}\n{}",
            include_str!("water.wgsl")
        );
        let one = |label, format| {
            let texture = texture_2d(d, label, 1, 1, format, TextureUsages::TEXTURE_BINDING)?;
            GraphicsResult::Ok(texture.create_view(&Default::default()))
        };
        Ok(Self {
            lights: LitGroup::new(gpu)?,
            layout,
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("water"),
                source: ShaderSource::Wgsl(source.into()),
            }),
            sampler: d.create_sampler(&SamplerDescriptor {
                label: Some("water"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            pipeline: None,
            rings: rings(gpu),
            rivers: Vec::new(),
            behind: None,
            no_color: one("nothing behind", TextureFormat::Rgba8Unorm)?,
            no_depth: one("nothing behind", TextureFormat::Depth32Float)?,
        })
    }

    /// Forgets the shapes of rivers that were not drawn since the last call.
    /// Call it once before the waters of a frame.
    pub fn begin_frame(&mut self) {
        self.rivers.retain_mut(|r| std::mem::take(&mut r.2));
    }

    /// Copies the picture so far, for what is seen through and in the
    /// water. The target's color needs the usage `COPY_SRC`. Returns `None`
    /// and forgets the last copy if it hasn't got it.
    pub fn set_behind(
        &mut self,
        gpu: &Gpu,
        target: Option<&RenderTarget>,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let color = target.map(|t| t.color.texture());
        let Some(color) = color.filter(|c| c.usage().contains(TextureUsages::COPY_SRC)) else {
            self.behind = None;
            return Ok(None);
        };
        let fits = |t: &Texture| t.size() == color.size() && t.format() == color.format();
        if !self.behind.as_ref().is_some_and(fits) {
            self.behind = Some(texture_2d(
                &gpu.device,
                "behind water",
                color.width(),
                color.height(),
                color.format(),
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            )?);
        }
        let copy = self.behind.as_ref().expect("made above");
        let mut encoder = gpu.encoder("behind water");
        encoder.copy_texture_to_texture(color.as_image_copy(), copy.as_image_copy(), copy.size());
        Ok(Some(encoder.finish()))
    }

    fn pipeline(&mut self, gpu: &Gpu, format: TextureFormat, depth: bool) -> GraphicsResult<()> {
        let fits = |p: &(TextureFormat, bool, _)| (p.0, p.1) == (format, depth);
        if self.pipeline.as_ref().is_some_and(fits) {
            return Ok(());
        }
        let d = &gpu.device;
        let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("water"),
            bind_group_layouts: &[Some(self.lights.layout()), Some(&self.layout)],
            immediate_size: 0,
        });
        let attribute = |shader_location, offset| VertexAttribute {
            format: VertexFormat::Float32x4,
            offset,
            shader_location,
        };
        let pipeline = checked(gpu, || {
            gpu.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("water"),
                layout: Some(&layout),
                vertex: VertexState {
                    module: &self.module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(VertexBufferLayout {
                        array_stride: VERTEX,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &[attribute(0, 0), attribute(1, 16)],
                    })],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: depth.then(|| DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &self.module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend: Some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        })?;
        self.pipeline = Some((format, depth, pipeline));
        Ok(())
    }

    /// Draws one water into `target`, over what is there.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        shadows: Option<&ShadowBinding>,
        fog: Option<Fog>,
        sky: &SkyScene,
        scene: &WaterScene<'_>,
    ) -> GraphicsResult<CommandBuffer> {
        self.pipeline(gpu, target.format, target.depth.is_some())?;
        let eye = Vec3::from(camera.position);
        let WaterScene { water, surface, .. } = *scene;
        let (place, points) = (surface.place, &surface.river[..]);
        let is_river = !points.is_empty();
        let (origin, lake) = if is_river {
            match self.rivers.iter_mut().find(|r| r.0 == points) {
                Some(old) => old.2 = true,
                None => {
                    let made = river(gpu, points);
                    self.rivers.push((points.to_vec(), made, true));
                }
            }
            (place, [0.0; 4])
        } else {
            let [x, z] = surface.half;
            (Vec3::new(eye.x, place.y, eye.z), [place.x, place.z, x, z])
        };
        let depth = target.depth.as_ref();
        let known = depth.filter(|d| d.texture().usage().contains(TextureUsages::TEXTURE_BINDING));
        let flag = |b: bool| f32::from(u8::from(b));
        let view = camera.view_projection;
        let rgb = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        let time = scene.time.rem_euclid(TIME_WRAP) as f32;
        let mut data: Vec<f32> = view.to_cols_array().to_vec();
        data.extend(view.inverse().to_cols_array());
        data.extend(rgb(origin.to_array(), flag(is_river)));
        data.extend(lake);
        data.extend(rgb(water.color, water.clear.max(0.01)));
        data.extend(rgb(water.deep, water.foam.clamp(0.0, 1.0)));
        data.extend([
            surface.direction[0],
            surface.direction[1],
            surface.flow,
            time,
        ]);
        data.extend([
            flag(self.behind.is_some()),
            flag(known.is_some()),
            flag(surface.depth(eye) > 0.0),
            0.0,
        ]);
        data.extend(surface.waves.as_flattened());
        let data: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let uniform = |contents: &[u8]| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("water"),
                contents,
                usage: BufferUsages::UNIFORM,
            })
        };
        let (data, sky) = (uniform(&data), uniform(&sky.bytes(false)));
        let behind = self
            .behind
            .as_ref()
            .map(|t| t.create_view(&Default::default()));
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("water"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, data.as_entire_binding()),
                (1, sky.as_entire_binding()),
                (
                    2,
                    BindingResource::TextureView(behind.as_ref().unwrap_or(&self.no_color)),
                ),
                (
                    3,
                    BindingResource::TextureView(known.unwrap_or(&self.no_depth)),
                ),
                (4, BindingResource::Sampler(&self.sampler)),
            ]),
        });
        let lights = self.lights.bind(gpu, camera, lighting, shadows, fog)?;
        let shape = if is_river {
            let made = self.rivers.iter().find(|r| r.0 == points);
            &made.expect("made above").1
        } else {
            &self.rings
        };
        let mut encoder = gpu.encoder("water");
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("water"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    },
                })],
                // Only read, so that the shader can, too.
                depth_stencil_attachment: depth.map(|view| RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline.as_ref().expect("made above").2);
            pass.set_bind_group(0, &lights, &[]);
            pass.set_bind_group(1, &group, &[]);
            pass.set_vertex_buffer(0, shape.vertices.slice(..));
            pass.set_index_buffer(shape.indices.slice(..), IndexFormat::Uint32);
            pass.draw_indexed(0..shape.count, 0, 0..1);
        }
        Ok(encoder.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_frame::OffscreenTarget;
    use quasar_math::Mat4;

    #[test]
    #[ignore = "requires Vulkan"]
    fn rivers_stay_while_they_are_drawn() {
        let gpu = Gpu::headless().unwrap();
        let output = OffscreenTarget::new(&gpu, 16, 16).unwrap();
        let mut renderer = WaterRenderer::new(&gpu).unwrap();
        let rivers = [2.0, 5.0].map(|x| Water {
            points: vec![[x, 0., 0., 1.], [x, 0., 9., 1.]],
            ..Water::default()
        });
        let mut frame = |drawn: &[Water]| {
            renderer.begin_frame();
            for water in drawn {
                // As for water that shows what is behind it.
                renderer.set_behind(&gpu, Some(output.target())).unwrap();
                let surface = WaterSurface::new(water, Vec3::ZERO, [0.; 2], 0.);
                let scene = WaterScene {
                    water,
                    surface: &surface,
                    time: 0.,
                };
                let camera = LitCamera3D {
                    view_projection: Mat4::IDENTITY,
                    position: [0.; 3],
                };
                let (light, sky) = (Lighting::default(), SkyScene::default());
                renderer
                    .draw(
                        &gpu,
                        output.target(),
                        camera,
                        light,
                        None,
                        None,
                        &sky,
                        &scene,
                    )
                    .unwrap();
            }
            let shapes = renderer.rivers.iter().map(|r| r.1.vertices.clone());
            shapes.collect::<Vec<_>>()
        };
        let first = frame(&rivers);
        assert_eq!(first.len(), 2);
        assert_eq!(frame(&rivers), first, "made once");
        // One that changes or goes leaves with the frame after.
        frame(&rivers[..1]);
        assert_eq!(frame(&rivers[..1]), first[..1]);
    }
}
