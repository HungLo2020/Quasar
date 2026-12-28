//! Temporal anti-aliasing: a picture that gets better over several frames.
//!
//! Each frame is drawn a fraction of a pixel off ([`Temporal::view`]), and
//! [`Temporal::prepare`] adds it to what the last frames showed of the same
//! places. After a few frames each pixel has seen what is in all of it, so
//! leaves and wires thinner than a pixel stop to shimmer.
//!
//! The scene may be smaller than the output. The frames then add up to the
//! output's pixels, which costs much less than to draw them all each time.
//!
//! What the camera does follows from the depth. Things that move by
//! themselves are told apart with [`Moved`]. What was hidden, or outside of
//! the last picture, starts again.
use super::*;
use crate::screen_reflections::lens;
use quasar_math::{Mat4, Vec2};

/// The most that the last frames count for against the new one.
const MOST: f32 = 14.0;
/// Offsets for each pixel that the output has to one of the scene.
const OFFSETS: f32 = 16.0;
const THING_BYTES: u64 = 256;
const FRAME_BYTES: u64 = 128;
const MOTION: TextureFormat = TextureFormat::Rgba16Float;

/// Something that moved by itself since the last frame.
#[derive(Clone, Copy)]
pub struct Moved<'a> {
    pub shape: MovedShape<'a>,
    /// Its own space to the world.
    pub model: Mat4,
    /// The same in the last frame.
    pub before: Mat4,
}

/// What a [`Moved`] thing looks like.
#[derive(Clone, Copy)]
pub enum MovedShape<'a> {
    Mesh {
        mesh: &'a Mesh,
        /// Its last pose, if that was another
        /// ([`SkinnedCrowd::before`]).
        posed: Option<&'a Mesh>,
    },
    /// All that is seen in this box, in its own space. Quick for things that
    /// other renderers draw, such as a ship of blocks.
    Box { min: [f32; 3], max: [f32; 3] },
}

/// One frame for [`Temporal::prepare`].
#[derive(Clone, Copy)]
pub struct TemporalFrame<'a> {
    /// The scene, drawn with [`Temporal::view`], with a depth to read.
    pub scene: &'a RenderTarget,
    /// World to clip space, without the offset.
    pub view_projection: Mat4,
    /// What moved by itself. Of several in one place, the last counts.
    pub moved: &'a [Moved<'a>],
    /// Whether the scene holds light, where the sun is many times as bright as
    /// white paper, and not colors as a screen shows them.
    pub light: bool,
    /// Where the result goes.
    pub output: &'a RenderTarget,
}

struct Kept {
    size: (u32, u32),
    /// The last result and the one before, with how far away
    /// it is.
    pictures: [[TextureView; 2]; 2],
    /// Which one is the last.
    now: usize,
    /// What it shows, once there is one.
    view_projection: Option<Mat4>,
}

struct Motion {
    texture: Texture,
    view: TextureView,
}

/// Adds frames up. See the module docs.
pub struct Temporal {
    layout: BindGroupLayout,
    resolve: RenderPipeline,
    show_layout: PipelineLayout,
    shader: ShaderModule,
    show: HashMap<TextureFormat, RenderPipeline>,
    sampler: Sampler,
    nothing: TextureView,
    movers: Option<Movers>,
    motion: Option<Motion>,
    kept: Option<Kept>,
    frame: u32,
}

/// What draws [`Moved`] things. Made once there are any.
struct Movers {
    things: BindGroupLayout,
    vertices: BindGroupLayout,
    mesh: RenderPipeline,
    boxes: RenderPipeline,
    numbers: Option<Buffer>,
}

/// A number from 0 to 1 that is far from the ones before it.
fn halton(mut index: u32, base: u32) -> f32 {
    let (mut result, mut part) = (0.0, 1.0);
    while index > 0 {
        part /= base as f32;
        result += part * (index % base) as f32;
        index /= base;
    }
    result
}

fn uniform(
    binding: u32,
    dynamic: bool,
    size: u64,
    visibility: ShaderStages,
) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: BufferSize::new(size),
        },
        count: None,
    }
}

pub(crate) fn pipeline(
    gpu: &Gpu,
    layout: &PipelineLayout,
    module: &ShaderModule,
    [vertex, fragment]: [&str; 2],
    formats: &[TextureFormat],
) -> RenderPipeline {
    let targets: Vec<_> = formats.iter().map(|f| Some((*f).into())).collect();
    gpu.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(layout),
        vertex: VertexState {
            module,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn pipeline_layout(gpu: &Gpu, groups: &[&BindGroupLayout]) -> PipelineLayout {
    let groups: Vec<_> = groups.iter().map(|g| Some(*g)).collect();
    gpu.device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("temporal"),
            bind_group_layouts: &groups,
            immediate_size: 0,
        })
}

pub(crate) fn draws_into(view: &TextureView) -> Option<RenderPassColorAttachment<'_>> {
    Some(RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations {
            load: LoadOp::Clear(Color::TRANSPARENT),
            store: StoreOp::Store,
        },
    })
}

impl Movers {
    fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let things = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("moved things"),
            entries: &[
                uniform(0, true, THING_BYTES, ShaderStages::VERTEX_FRAGMENT),
                image_entry(1, TextureViewDimension::D2, true),
            ],
        });
        let vertices = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("moved vertices"),
            entries: &[0, 1].map(|i| storage_entry(i, ShaderStages::VERTEX)),
        });
        let [mesh, boxes] = checked(gpu, || {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("moved things"),
                source: ShaderSource::Wgsl(include_str!("motion.wgsl").into()),
            });
            let of_meshes = pipeline_layout(gpu, &[&things, &vertices]);
            let of_boxes = pipeline_layout(gpu, &[&things]);
            [
                pipeline(gpu, &of_meshes, &module, ["mesh", "mesh_moved"], &[MOTION]),
                pipeline(gpu, &of_boxes, &module, ["box", "box_moved"], &[MOTION]),
            ]
        })?;
        Ok(Self {
            things,
            vertices,
            mesh,
            boxes,
            numbers: None,
        })
    }

    /// Draws `moved` into `motion`, over `scene`.
    fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        frame: &TemporalFrame<'_>,
        moved: &[&Moved<'_>],
        [last, offset]: [Mat4; 2],
        motion: &TextureView,
    ) {
        let (width, height) = frame.scene.size();
        let now = frame.view_projection.as_dmat4();
        let last = last.as_dmat4();
        let mut data = Vec::with_capacity(moved.len() * THING_BYTES as usize);
        for thing in moved {
            let now = now * thing.model.as_dmat4();
            let before = last * thing.before.as_dmat4();
            for matrix in [now, before, now.inverse()] {
                data.extend(bytes(matrix.as_mat4().to_cols_array()));
            }
            let [x, y, ..] = offset.w_axis.to_array();
            data.extend(bytes([x, y, width as f32, height as f32]));
            let (min, max, first) = match thing.shape {
                MovedShape::Mesh { mesh, posed } => {
                    let first = [mesh.vertex_base, posed.unwrap_or(mesh).vertex_base];
                    ([0.0; 3], [0.0; 3], first)
                }
                MovedShape::Box { min, max } => (min, max, [0; 2]),
            };
            data.extend(bytes([min[0], min[1], min[2], 0.0]));
            data.extend(bytes([max[0], max[1], max[2], 0.0]));
            let words = [first[0], first[1], 0, 0];
            data.extend(words.iter().flat_map(|w| w.to_ne_bytes()));
        }
        let size = data.len() as u64;
        let numbers = match self.numbers.take().filter(|b| b.size() >= size) {
            Some(numbers) => numbers,
            None => gpu.device.create_buffer(&BufferDescriptor {
                label: Some("moved things"),
                size: size.next_power_of_two(),
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        let upload = quasar_frame::staging_buffer(gpu, encoder, &data);
        encoder.copy_buffer_to_buffer(&upload, 0, &numbers, 0, size);
        let depth = frame.scene.depth.as_ref().expect("checked before");
        let things = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("moved things"),
            layout: &self.things,
            entries: &bind_entries([
                (
                    0,
                    BindingResource::Buffer(BufferBinding {
                        buffer: &numbers,
                        offset: 0,
                        size: BufferSize::new(THING_BYTES),
                    }),
                ),
                (1, BindingResource::TextureView(depth)),
            ]),
        });
        self.numbers = Some(numbers);
        let mut last: Option<([&Buffer; 2], BindGroup)> = None;
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("moved things"),
            color_attachments: &[draws_into(motion)],
            ..Default::default()
        });
        for (i, thing) in moved.iter().enumerate() {
            let at = i as u32 * THING_BYTES as u32;
            match thing.shape {
                MovedShape::Mesh { mesh, posed } => {
                    let posed = posed.unwrap_or(mesh);
                    let (Some(now), Some(before), Some(indices)) =
                        (&mesh.vertices, &posed.vertices, &mesh.indices)
                    else {
                        continue;
                    };
                    let same = last.take().filter(|(of, _)| *of == [now, before]);
                    let (_, group) = last.insert(same.unwrap_or_else(|| {
                        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                            label: Some("moved vertices"),
                            layout: &self.vertices,
                            entries: &bind_entries([
                                (0, now.as_entire_binding()),
                                (1, before.as_entire_binding()),
                            ]),
                        });
                        ([now, before], group)
                    }));
                    pass.set_pipeline(&self.mesh);
                    pass.set_bind_group(0, &things, &[at]);
                    pass.set_bind_group(1, &*group, &[]);
                    pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.count, 0, 0..1);
                }
                MovedShape::Box { .. } => {
                    pass.set_pipeline(&self.boxes);
                    pass.set_bind_group(0, &things, &[at]);
                    pass.draw(0..36, 0..1);
                }
            }
        }
    }
}

impl Temporal {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let image = |binding| image_entry(binding, TextureViewDimension::D2, false);
        let raw = |binding| BindGroupLayoutEntry {
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: false },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            ..image(binding)
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("temporal"),
            entries: &[
                raw(0),
                image_entry(1, TextureViewDimension::D2, true),
                raw(2),
                image(3),
                raw(4),
                sampler_entry(5, false),
                uniform(6, false, FRAME_BYTES, ShaderStages::FRAGMENT),
            ],
        });
        let layouts = pipeline_layout(gpu, &[&layout]);
        let (shader, resolve) = checked(gpu, || {
            let shader = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("temporal"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("fullscreen.wgsl"),
                        include_str!("temporal.wgsl")
                    )
                    .into(),
                ),
            });
            let formats = [SCENE_FORMAT, TextureFormat::Rg16Float];
            let resolve = pipeline(gpu, &layouts, &shader, ["fullscreen", "resolve"], &formats);
            (shader, resolve)
        })?;
        let nothing = texture_2d(d, "no motion", 1, 1, MOTION, TextureUsages::TEXTURE_BINDING)?;
        Ok(Self {
            layout,
            resolve,
            show_layout: layouts,
            shader,
            show: HashMap::new(),
            sampler: d.create_sampler(&SamplerDescriptor {
                label: Some("temporal"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            nothing: nothing.create_view(&Default::default()),
            movers: None,
            motion: None,
            kept: None,
            frame: 0,
        })
    }

    /// How many frames it takes until a picture in which nothing moves is as
    /// good as it gets.
    pub fn frames_to_settle(scene: (u32, u32), output: (u32, u32)) -> u32 {
        Self::offsets(scene, output) + 16
    }

    fn offsets(scene: (u32, u32), output: (u32, u32)) -> u32 {
        let larger = f64::from(output.0) * f64::from(output.1)
            / (f64::from(scene.0) * f64::from(scene.1)).max(1.0);
        (OFFSETS * (larger as f32).clamp(1.0, 4.0)).ceil() as u32
    }

    /// The offset of the next frame, in pixels of the scene.
    fn offset(&self, scene: (u32, u32), output: (u32, u32)) -> Vec2 {
        let i = self.frame % Self::offsets(scene, output) + 1;
        Vec2::new(halton(i, 2), halton(i, 3)) - 0.5
    }

    fn moving(&self, scene: (u32, u32), output: (u32, u32)) -> Mat4 {
        let offset = self.offset(scene, output);
        let (x, y) = (scene.0.max(1) as f32, scene.1.max(1) as f32);
        let by = [2.0 * offset.x / x, -2.0 * offset.y / y, 0.0];
        Mat4::from_translation(by.into())
    }

    /// What to draw the next frame with: `view_projection`, a fraction of a
    /// pixel off. `scene` is the size it is drawn in, `output` that of the
    /// result.
    pub fn view(&self, view_projection: Mat4, scene: (u32, u32), output: (u32, u32)) -> Mat4 {
        self.moving(scene, output) * view_projection
    }

    /// Adds a frame to the last ones and draws the result.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        frame: &TemporalFrame<'_>,
    ) -> GraphicsResult<CommandBuffer> {
        let (scene, size) = (frame.scene.size(), frame.output.size());
        let Some(depth) = &frame.scene.depth else {
            return Err(error("temporal anti-aliasing needs a depth"));
        };
        if !frame.view_projection.is_finite() {
            return Err(error("the view of a frame must be finite"));
        }
        if self.kept.as_ref().is_none_or(|k| k.size != size) {
            self.kept = Some(Kept::new(gpu, size)?);
        }
        let last = self.kept.as_ref().and_then(|k| k.view_projection);
        let (offset, by) = (self.moving(scene, size), self.offset(scene, size));
        checked(gpu, || {
            let mut encoder = gpu.encoder("temporal");
            // Without a last frame there is nothing that motion leads to.
            let (mut boxes, meshes): (Vec<_>, Vec<_>) = (frame.moved.iter())
                .filter(|m| last.is_some() && m.model.is_finite() && m.before.is_finite())
                .partition(|m| matches!(m.shape, MovedShape::Box { .. }));
            boxes.extend(meshes);
            let moved = !boxes.is_empty();
            if let Some(last) = last.filter(|_| moved) {
                let movers = match &mut self.movers {
                    Some(movers) => movers,
                    None => self.movers.insert(Movers::new(gpu)?),
                };
                let fits = |m: &Motion| (m.texture.width(), m.texture.height()) == scene;
                let motion = match self.motion.take().filter(fits) {
                    Some(motion) => motion,
                    None => {
                        let usage =
                            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
                        let (w, h) = scene;
                        let texture = texture_2d(&gpu.device, "motion", w, h, MOTION, usage)?;
                        Motion {
                            view: texture.create_view(&Default::default()),
                            texture,
                        }
                    }
                };
                movers.record(
                    gpu,
                    &mut encoder,
                    frame,
                    &boxes,
                    [last, offset],
                    &motion.view,
                );
                self.motion = Some(motion);
            }

            let kept = self.kept.as_mut().expect("just made");
            let to_before = match last {
                Some(last) if last != frame.view_projection => {
                    (last.as_dmat4() * frame.view_projection.as_dmat4().inverse()).as_mat4()
                }
                _ => Mat4::IDENTITY,
            };
            let usable = last.is_some() && to_before.is_finite();
            let [x, y] = lens(&frame.view_projection).unwrap_or_default();
            let mut numbers = to_before.to_cols_array().to_vec();
            numbers.extend([scene.0, scene.1, size.0, size.1].map(|v| v as f32));
            numbers.extend([by.x, by.y, x, y]);
            let offsets = Self::offsets(scene, size);
            numbers.extend([f32::from(usable), MOST, f32::from(moved), offsets as f32]);
            numbers.extend([f32::from(frame.light), 0.0, 0.0, 0.0]);
            let numbers = buffer(gpu, "temporal", &bytes(numbers), BufferUsages::UNIFORM);
            let (from, to) = (&kept.pictures[kept.now], &kept.pictures[1 - kept.now]);
            let motion = self.motion.as_ref().filter(|_| moved);
            let motion = motion.map_or(&self.nothing, |m| &m.view);
            let group = |scene: &TextureView, last: &TextureView| {
                gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("temporal"),
                    layout: &self.layout,
                    entries: &bind_entries([
                        (0, BindingResource::TextureView(scene)),
                        (1, BindingResource::TextureView(depth)),
                        (2, BindingResource::TextureView(motion)),
                        (3, BindingResource::TextureView(last)),
                        (4, BindingResource::TextureView(&from[1])),
                        (5, BindingResource::Sampler(&self.sampler)),
                        (6, numbers.as_entire_binding()),
                    ]),
                })
            };
            let resolve = group(&frame.scene.color, &from[0]);
            let show = group(&to[0], &from[0]);
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("temporal"),
                color_attachments: &[draws_into(&to[0]), draws_into(&to[1])],
                ..Default::default()
            });
            pass.set_pipeline(&self.resolve);
            pass.set_bind_group(0, &resolve, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            let format = frame.output.format;
            let shows = self.show.entry(format).or_insert_with(|| {
                let entries = ["fullscreen", "show"];
                pipeline(gpu, &self.show_layout, &self.shader, entries, &[format])
            });
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("temporal: show"),
                color_attachments: &[draws_into(&frame.output.color)],
                ..Default::default()
            });
            pass.set_pipeline(shows);
            pass.set_bind_group(0, &show, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            kept.now = 1 - kept.now;
            kept.view_projection = Some(frame.view_projection);
            self.frame = self.frame.wrapping_add(1);
            Ok(encoder.finish())
        })?
    }

    /// Forgets the last frames. A camera that jumps elsewhere doesn't need
    /// it: what it sees then was not in the last picture.
    pub fn forget(&mut self) {
        self.kept = None;
    }
}

impl Kept {
    fn new(gpu: &Gpu, size: (u32, u32)) -> GraphicsResult<Self> {
        let picture = |format| -> GraphicsResult<TextureView> {
            let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
            let texture = texture_2d(&gpu.device, "temporal", size.0, size.1, format, usage)?;
            Ok(texture.create_view(&Default::default()))
        };
        let both = || Ok([picture(SCENE_FORMAT)?, picture(TextureFormat::Rg16Float)?]);
        Ok(Self {
            size,
            pictures: [both()?, both()?],
            now: 0,
            view_projection: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_cover_the_pixel_evenly() {
        let all: Vec<Vec2> = (1..=8)
            .map(|i| Vec2::new(halton(i, 2), halton(i, 3)) - 0.5)
            .collect();
        let mean = all.iter().sum::<Vec2>() / 16.0;
        assert!(mean.abs().max_element() < 0.08, "{mean}");
        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let here = all.iter().filter(|o| o.x * sx >= 0.0 && o.y * sy >= 0.0);
            assert!(here.count() >= 2, "{sx} {sy}");
        }
        // More of them for a larger output.
        assert_eq!(Temporal::offsets((100, 100), (100, 100)), 16);
        assert_eq!(Temporal::offsets((50, 50), (100, 100)), 64);
    }
}
