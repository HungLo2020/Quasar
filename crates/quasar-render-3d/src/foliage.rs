//! Draws the plants of a `quasar-terrain` landscape (feature `terrain`).
use crate::foliage_shapes::{PlantMesh, WHITE};
use crate::lit_group::LitGroup;
use crate::picture_array::{Pixels, picture_array};
use crate::{FULL_LIGHTING_WGSL, Fog, Lighting, LitCamera3D, ShadowBinding, checked};
use quasar_frame::{DepthArea, Gpu, GraphicsResult, RenderTarget, bind_entries};
use quasar_math::{Frustum, Mat4, Vec3};
use quasar_terrain::{MAX_PLANTS, Plant};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;

/// The bytes of a point of a mesh, and of a plant.
const POINT: u64 = 56;
const PLANT: u64 = 28;

/// A kind of plant as the renderer needs it.
#[derive(Clone, Debug, Default)]
pub struct PlantLook {
    /// Near, and from afar. If the second is empty, the first is always
    /// drawn.
    pub meshes: [PlantMesh; 2],
    /// What the colors are multiplied with.
    pub color: [f32; 3],
    /// How much wind moves it.
    pub wind: f32,
    pub distance: f32,
    pub shadows: bool,
}

impl PlantLook {
    /// The part of [`Self::distance`] up to which its first mesh is drawn.
    pub const FINE: f32 = 0.22;
}

/// How much there is of a kind this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlantAmount {
    /// From 0 to 1; plants grow or go one by one.
    pub amount: f32,
    /// The same of the ground they grow on, which comes in patches.
    pub ground: f32,
    /// The part that is drawn.
    pub density: f32,
}

impl Default for PlantAmount {
    fn default() -> Self {
        Self {
            amount: 1.0,
            ground: 1.0,
            density: 1.0,
        }
    }
}

/// Plants of one kind that are close to each other.
#[derive(Clone, Debug)]
pub struct PlantGroup {
    pub kind: usize,
    pub plants: Arc<Vec<Plant>>,
    /// The box their feet are in.
    pub min: Vec3,
    pub max: Vec3,
}

/// The plants of a frame.
#[derive(Clone, Copy, Debug)]
pub struct FoliageScene<'a> {
    pub groups: &'a [PlantGroup],
    /// By kind.
    pub amounts: &'a [PlantAmount],
    /// What is added to where they are.
    pub place: Vec3,
    /// What is multiplied with how far each kind is seen.
    pub distance: f32,
    /// Where the wind blows to in x and z, and how fast.
    pub wind: [f32; 2],
    pub seconds: f32,
}

/// Counts from one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FoliageStats {
    /// Those in groups in view, with the ones too far away to be seen.
    pub plants: usize,
    pub triangles: usize,
    pub draws: usize,
    /// Bytes of plants that were new.
    pub uploaded: usize,
}

struct Uploaded {
    buffer: Buffer,
    /// Keeps its address its own.
    _plants: Arc<Vec<Plant>>,
    /// The size of the largest plant.
    largest: f32,
    frame: u64,
}

struct Kind {
    /// Where its meshes are in the shared buffer.
    indices: [Range<u32>; 2],
    /// Sideways, down and up, of one of size 1.
    reach: [f32; 3],
    /// Color, wind.
    look: [f32; 4],
    distance: f32,
    shadows: bool,
}

struct Group {
    kind: usize,
    key: usize,
    count: u32,
    min: Vec3,
    max: Vec3,
}

/// Draws the plants of one terrain.
pub struct FoliageRenderer {
    lights: LitGroup,
    layout: BindGroupLayout,
    module: ShaderModule,
    solid: Option<(TextureFormat, RenderPipeline)>,
    depth: Option<RenderPipeline>,
    sampler: Sampler,
    pictures: TextureView,
    mesh: Option<[Buffer; 2]>,
    kinds: Vec<Kind>,
    uploads: HashMap<usize, Uploaded>,
    groups: Vec<Group>,
    amounts: Vec<PlantAmount>,
    frame: u64,
    uploaded: usize,
    place: Vec3,
    distance: f32,
    wind: [f32; 2],
    seconds: f32,
}

fn to_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

fn plants_bytes(plants: &[Plant]) -> Vec<u8> {
    let mut out = Vec::with_capacity(plants.len() * PLANT as usize);
    let small = |v: f32| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_ne_bytes();
    for p in plants {
        out.extend(to_bytes(&p.at.extend(p.size).to_array()));
        out.extend(p.turn.to_array().into_iter().flat_map(small));
        let from = if p.id.added { -1.0 } else { p.from };
        out.extend([from, p.own].into_iter().flat_map(small));
    }
    out
}

impl FoliageRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu))?
    }

    fn create(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let entry = |binding, visibility, ty| BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("foliage"),
            entries: &[
                entry(
                    0,
                    ShaderStages::VERTEX_FRAGMENT,
                    BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    ShaderStages::FRAGMENT,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                ),
                entry(
                    2,
                    ShaderStages::FRAGMENT,
                    BindingType::Sampler(SamplerBindingType::Filtering),
                ),
            ],
        });
        let source = format!(
            "{FULL_LIGHTING_WGSL}\n{}{}",
            include_str!("patchy.wgsl"),
            include_str!("foliage.wgsl")
        );
        Ok(Self {
            lights: LitGroup::new(gpu)?,
            layout,
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("foliage"),
                source: ShaderSource::Wgsl(source.into()),
            }),
            solid: None,
            depth: None,
            sampler: d.create_sampler(&SamplerDescriptor {
                label: Some("foliage"),
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                ..Default::default()
            }),
            pictures: picture_array(gpu, &[WHITE], true)?,
            mesh: None,
            kinds: Vec::new(),
            uploads: HashMap::new(),
            groups: Vec::new(),
            amounts: Vec::new(),
            frame: 0,
            uploaded: 0,
            place: Vec3::ZERO,
            distance: 1.0,
            wind: [0.0; 2],
            seconds: 0.0,
        })
    }

    /// The kinds of plants, and the pictures that parts of them name.
    pub fn set_kinds(
        &mut self,
        gpu: &Gpu,
        kinds: &[PlantLook],
        pictures: &[Pixels<'_>],
    ) -> GraphicsResult<()> {
        let pictures = if pictures.is_empty() {
            &[WHITE]
        } else {
            pictures
        };
        self.pictures = picture_array(gpu, pictures, true)?;
        self.kinds.clear();
        let (mut points, mut indices) = (Vec::new(), Vec::<u8>::new());
        for (k, look) in kinds.iter().enumerate().take(MAX_PLANTS) {
            let ranges = look.meshes.each_ref().map(|mesh| {
                let first = (points.len() as u64 / POINT) as u32;
                let start = indices.len() as u32 / 4;
                mesh.write(k as u32, &mut points);
                indices.extend(
                    mesh.indices()
                        .iter()
                        .flat_map(|i| (first + i).to_ne_bytes()),
                );
                start..indices.len() as u32 / 4
            });
            let [near, far] = ranges;
            let far = if far.is_empty() { near.clone() } else { far };
            let [r, g, b] = look.color;
            self.kinds.push(Kind {
                indices: [near, far],
                reach: look.meshes[0].reach(),
                look: [r, g, b, look.wind],
                distance: look.distance,
                shadows: look.shadows,
            });
        }
        let buffer = |contents: &[u8], usage| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("plant shapes"),
                contents,
                usage,
            })
        };
        self.mesh = (!indices.is_empty()).then(|| {
            [
                buffer(&points, BufferUsages::VERTEX),
                buffer(&indices, BufferUsages::INDEX),
            ]
        });
        Ok(())
    }

    /// Takes in what there is this frame. Everything after it in the frame
    /// draws that.
    pub fn update(&mut self, gpu: &Gpu, scene: &FoliageScene<'_>) {
        self.frame += 1;
        self.uploaded = 0;
        (self.place, self.distance) = (scene.place, scene.distance);
        (self.wind, self.seconds) = (scene.wind, scene.seconds);
        self.amounts.clear();
        self.amounts.extend_from_slice(scene.amounts);
        self.groups.clear();
        for group in scene.groups {
            let Some(kind) = self.kinds.get(group.kind) else {
                continue;
            };
            if group.plants.is_empty() || kind.indices[0].is_empty() {
                continue;
            }
            let key = Arc::as_ptr(&group.plants) as usize;
            let uploaded = &mut self.uploaded;
            let there = self.uploads.entry(key).or_insert_with(|| {
                let bytes = plants_bytes(&group.plants);
                *uploaded += bytes.len();
                Uploaded {
                    buffer: gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                        label: Some("plants"),
                        contents: &bytes,
                        usage: BufferUsages::VERTEX,
                    }),
                    _plants: group.plants.clone(),
                    largest: group.plants.iter().map(|p| p.size).fold(0.0, f32::max),
                    frame: 0,
                }
            });
            there.frame = self.frame;
            let [side, low, high] = kind.reach.map(|r| r * there.largest);
            // Plants lean in the wind, and fallen ones lie on their side.
            let around = side.max(high).max(-low);
            let above = around.max(high);
            self.groups.push(Group {
                kind: group.kind,
                key,
                count: group.plants.len() as u32,
                min: group.min + Vec3::new(-around, low - side, -around),
                max: group.max + Vec3::new(around, above, around),
            });
        }
        self.uploads.retain(|_, u| u.frame == self.frame);
    }

    /// Whether anything of it casts shadows.
    pub fn casts_shadows(&self) -> bool {
        self.kinds.iter().any(|k| k.shadows)
    }

    fn seen(&self, view: Mat4, eye: Vec3, shadows: bool) -> Vec<(&Group, Range<u32>)> {
        let eye = eye - self.place;
        let seen = Frustum::new(view * Mat4::from_translation(self.place));
        let mut out: Vec<(f32, &Group, Range<u32>)> = Vec::new();
        for group in &self.groups {
            let kind = &self.kinds[group.kind];
            let far = kind.distance * self.distance;
            let away = eye.distance(eye.clamp(group.min, group.max));
            let amount = self.amounts.get(group.kind).copied().unwrap_or_default();
            let gone = amount.density <= 0.0;
            if gone || away >= far || (shadows && !kind.shadows) {
                continue;
            }
            if !seen.sees_box(group.min, group.max) {
                continue;
            }
            let fine = away < far * PlantLook::FINE;
            out.push((away, group, kind.indices[usize::from(!fine)].clone()));
        }
        // What is near hides what is behind it.
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|(_, g, i)| (g, i)).collect()
    }

    fn group(&self, gpu: &Gpu, view: Mat4, eye: Vec3) -> BindGroup {
        let mut frame: Vec<f32> = view.to_cols_array().to_vec();
        frame.extend(self.place.extend(self.seconds).to_array());
        frame.extend((eye - self.place).extend(0.0).to_array());
        frame.extend([self.wind[0], self.wind[1], 0.0, 0.0]);
        for (k, kind) in self.kinds.iter().enumerate() {
            let there = self.amounts.get(k).copied().unwrap_or_default();
            frame.extend(kind.look);
            let far = (kind.distance * self.distance).max(1e-3);
            frame.extend([there.amount, there.ground, far, there.density]);
        }
        frame.resize(28 + MAX_PLANTS * 8, 0.0);
        let frame = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("foliage frame"),
            contents: &to_bytes(&frame),
            usage: BufferUsages::UNIFORM,
        });
        gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("foliage"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, frame.as_entire_binding()),
                (1, BindingResource::TextureView(&self.pictures)),
                (2, BindingResource::Sampler(&self.sampler)),
            ]),
        })
    }

    fn pipeline(&self, gpu: &Gpu, format: Option<TextureFormat>) -> RenderPipeline {
        let d = &gpu.device;
        let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("foliage"),
            bind_group_layouts: &[Some(self.lights.layout()), Some(&self.layout)],
            immediate_size: 0,
        });
        let targets = [format.map(|format| ColorTargetState {
            format,
            blend: None,
            write_mask: ColorWrites::ALL,
        })];
        let points = vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x3, 4 => Uint32
        ];
        let plants = vertex_attr_array![5 => Float32x4, 6 => Snorm16x4, 7 => Snorm16x2];
        gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("foliage"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &self.module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(VertexBufferLayout {
                        array_stride: POINT,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &points,
                    }),
                    Some(VertexBufferLayout {
                        array_stride: PLANT,
                        step_mode: VertexStepMode::Instance,
                        attributes: &plants,
                    }),
                ],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &self.module,
                entry_point: Some(if format.is_some() { "fs" } else { "fs_depth" }),
                compilation_options: Default::default(),
                targets: if format.is_some() { &targets } else { &[] },
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Draws them into `target`, over what is there.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        shadows: Option<&ShadowBinding>,
        fog: Option<Fog>,
    ) -> GraphicsResult<Option<(CommandBuffer, FoliageStats)>> {
        if self.solid.as_ref().is_none_or(|(f, _)| *f != target.format) {
            self.solid = Some((target.format, self.pipeline(gpu, Some(target.format))));
        }
        let (view, eye) = (camera.view_projection, camera.position.into());
        let seen = self.seen(view, eye, false);
        if seen.is_empty() {
            return Ok(None);
        }
        let lights = self.lights.bind(gpu, camera, lighting, shadows, fog)?;
        let color = RenderPassColorAttachment {
            view: &target.color,
            resolve_target: None,
            depth_slice: None,
            ops: Operations {
                load: LoadOp::Load,
                store: StoreOp::Store,
            },
        };
        let (_, pipeline) = self.solid.as_ref().expect("made above");
        let groups = [&lights, &self.group(gpu, view, eye)];
        let depth = target.depth.as_ref().map(DepthArea::from);
        let commands = self.pass(gpu, &[Some(color)], depth.as_ref(), pipeline, groups, &seen);
        let mut stats = FoliageStats {
            draws: seen.len(),
            uploaded: self.uploaded,
            ..FoliageStats::default()
        };
        for (group, indices) in &seen {
            stats.plants += group.count as usize;
            stats.triangles += group.count as usize * indices.len() / 3;
        }
        Ok(Some((commands, stats)))
    }

    /// Whether [`draw_depth`](Self::draw_depth) draws anything with this
    /// `view_projection` and `eye`.
    pub fn casts_into(&self, view_projection: Mat4, eye: Vec3) -> bool {
        !self.seen(view_projection, eye, true).is_empty()
    }

    /// Draws only the depth of the kinds that cast shadows, as seen by a
    /// light. `eye` is where the scene is seen from.
    pub fn draw_depth(
        &mut self,
        gpu: &Gpu,
        depth: impl Into<DepthArea>,
        view_projection: Mat4,
        eye: Vec3,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        if self.depth.is_none() {
            self.depth = Some(self.pipeline(gpu, None));
        }
        let seen = self.seen(view_projection, eye, true);
        if seen.is_empty() {
            return Ok(None);
        }
        let camera = LitCamera3D {
            view_projection,
            position: eye.to_array(),
        };
        let nothing = Lighting {
            ambient: [0.0; 3],
            lights: &[],
            ..Lighting::default()
        };
        let lights = self.lights.bind(gpu, camera, nothing, None, None)?;
        let pipeline = self.depth.as_ref().expect("made above");
        let groups = [&lights, &self.group(gpu, view_projection, eye)];
        Ok(Some(self.pass(
            gpu,
            &[],
            Some(&depth.into()),
            pipeline,
            groups,
            &seen,
        )))
    }

    fn pass(
        &self,
        gpu: &Gpu,
        colors: &[Option<RenderPassColorAttachment<'_>>],
        depth: Option<&DepthArea>,
        pipeline: &RenderPipeline,
        groups: [&BindGroup; 2],
        seen: &[(&Group, Range<u32>)],
    ) -> CommandBuffer {
        let mut encoder = gpu.encoder("foliage");
        if let Some([points, indices]) = &self.mesh {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("foliage"),
                color_attachments: colors,
                depth_stencil_attachment: depth.map(|to| RenderPassDepthStencilAttachment {
                    view: &to.view,
                    depth_ops: Some(Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if let Some(depth) = depth {
                depth.limit(&mut pass);
            }
            pass.set_pipeline(pipeline);
            for (i, group) in groups.into_iter().enumerate() {
                pass.set_bind_group(i as u32, group, &[]);
            }
            pass.set_vertex_buffer(0, points.slice(..));
            pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
            for (group, range) in seen {
                pass.set_vertex_buffer(1, self.uploads[&group.key].buffer.slice(..));
                pass.draw_indexed(range.clone(), 0, 0..group.count);
            }
        }
        encoder.finish()
    }
}
