//! GPU-driven static props: thousands of instances of a few meshes, culled
//! and LOD-selected on the GPU each frame.
//!
//! Meshes share one vertex and one index buffer. Each prop *kind* has up to
//! four LOD meshes with the distance each draws to. Instances (transform,
//! colour, kind and an optional visibility cell) upload once and stay on the
//! GPU. Every frame a compute pass tests each instance's bounding sphere
//! against the frustum and the visible-cell mask (from portal visibility,
//! for example rooms and doorways), picks its LOD by distance and appends it to
//! that (kind, LOD) batch; one indirect draw per batch then draws the
//! survivors. CPU work per frame is a few small uploads, whatever the
//! instance count.
//!
//! Without `INDIRECT_FIRST_INSTANCE` and compute support (or with
//! [`PropCull::Cpu`]) the CPU runs the same tests and issues direct draws,
//! drawing the same image.
use crate::{ColorSpace, MeshData};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, error};
use quasar_math::{Frustum, Mat4, Vec3};
use std::time::Instant;
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;

const INSTANCE_BYTES: usize = 96;
const ARGS_BYTES: u64 = 20;
const CULL_BYTES: u64 = 6 * 16 + 16 + 16 + 16;
const FRAME_BYTES: u64 = 64 + 5 * 16;
/// Most LOD meshes per kind.
pub const MAX_PROP_LODS: usize = 4;
/// Visibility cells are numbered below this.
pub const MAX_PROP_CELLS: u32 = 1 << 24;
const DEPTH: TextureFormat = TextureFormat::Depth32Float;

/// A mesh added to a [`PropSet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropMeshId(pub u32);

/// A prop kind added to a [`PropSet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropKindId(pub u32);

/// Meshes and kinds, built before the renderer.
#[derive(Clone, Debug, Default)]
pub struct PropSet {
    meshes: Vec<MeshData>,
    kinds: Vec<Vec<(PropMeshId, f32)>>,
}

impl PropSet {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn add_mesh(&mut self, mesh: MeshData) -> PropMeshId {
        self.meshes.push(mesh);
        PropMeshId(self.meshes.len() as u32 - 1)
    }
    /// A kind drawn with `lods[i].0` up to distance `lods[i].1` (increasing),
    /// and not at all beyond the last distance.
    pub fn add_kind(&mut self, lods: &[(PropMeshId, f32)]) -> PropKindId {
        self.kinds.push(lods.to_vec());
        PropKindId(self.kinds.len() as u32 - 1)
    }
}

/// One placed prop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PropInstance {
    /// Affine model transform.
    pub transform: Mat4,
    /// Linear RGBA.
    pub color: [f32; 4],
    pub kind: PropKindId,
    /// Visibility cell (`None`: always passes the cell test), below
    /// [`MAX_PROP_CELLS`].
    pub cell: Option<u32>,
}

/// How props are culled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PropCull {
    /// On the GPU when supported, else on the CPU.
    #[default]
    Auto,
    /// Always on the CPU with direct draws.
    Cpu,
}

/// The camera and visibility for one frame.
#[derive(Clone, Copy, Debug)]
pub struct PropView<'a> {
    pub view_projection: Mat4,
    pub eye: [f32; 3],
    /// Cells seen this frame; `None` skips the cell test.
    pub visible_cells: Option<&'a [usize]>,
    /// Multiplies distances for LOD choice (1 = as configured).
    pub lod_scale: f32,
}

/// Lighting for the prop pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PropShading {
    /// Direction toward the light.
    pub light_direction: [f32; 3],
    pub light_color: [f32; 3],
    pub light_intensity: f32,
    pub ambient: [f32; 3],
    pub fog_color: [f32; 3],
    /// Exponential fog density per unit (0 = none).
    pub fog_density: f32,
    /// What the target holds, as in [`Lighting::output_color_space`](crate::Lighting::output_color_space):
    /// [`ColorSpace::Srgb`] for one that is shown as it is and whose format
    /// doesn't encode colors itself.
    pub output_color_space: ColorSpace,
}

impl Default for PropShading {
    fn default() -> Self {
        Self {
            light_direction: [0.4, 0.8, 0.3],
            light_color: [1.0; 3],
            light_intensity: 0.8,
            ambient: [0.25; 3],
            fog_color: [0.0; 3],
            fog_density: 0.0,
            output_color_space: ColorSpace::Linear,
        }
    }
}

/// Clears for the prop pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PropPassOptions {
    pub clear_color: Option<[f32; 4]>,
    pub clear_depth: bool,
}

/// Counts from one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PropStats {
    pub instances: usize,
    /// Instances drawn (CPU path; on the GPU path see
    /// [`PropRenderer::read_visible`]).
    pub visible: Option<usize>,
    pub batches: usize,
    /// Indirect or direct draw calls issued.
    pub draws: usize,
    /// CPU time spent preparing the frame.
    pub cpu_nanos: u64,
    /// Bytes uploaded this frame.
    pub upload_bytes: usize,
}

/// A frame's commands.
pub struct PreparedProps {
    pub commands: CommandBuffer,
    pub stats: PropStats,
}

#[derive(Clone, Copy)]
struct MeshRange {
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
    centre: [f32; 3],
    radius: f32,
}

#[derive(Clone, Copy)]
struct Batch {
    mesh: MeshRange,
    offset: u32,
}

struct Placed {
    sphere: [f32; 4],
    kind: u32,
    cell: u32,
}

/// Cameras that take turns, each with its own size of picture.
const MOST_DEPTHS: usize = 4;

/// Draws a [`PropSet`]'s instances.
pub struct PropRenderer {
    gpu_cull: bool,
    meshes: Vec<MeshRange>,
    kinds: Vec<Vec<(PropMeshId, f32)>>,
    /// Around all LOD meshes of each kind: center and radius.
    kind_spheres: Vec<(Vec3, f32)>,
    kind_batches: Vec<u32>,
    batches: Vec<Batch>,
    vertices: Buffer,
    indices: Buffer,
    instances: Option<Buffer>,
    placed: Vec<Placed>,
    visible: Option<Buffer>,
    args: Option<Buffer>,
    base_args: Vec<u8>,
    kinds_buffer: Buffer,
    cells: Buffer,
    cell_words: usize,
    cull_uniform: Buffer,
    frame_uniform: Buffer,
    cull_pipeline: Option<ComputePipeline>,
    cull_layout: Option<BindGroupLayout>,
    draw_layout: BindGroupLayout,
    draw_module: ShaderModule,
    pipelines: Vec<(TextureFormat, RenderPipeline)>,
    /// Of the last sizes of targets without their own, the latest at the end.
    depths: Vec<(u32, u32, TextureView)>,
    cpu_slots: Vec<Vec<u32>>,
    belt: util::StagingBelt,
}

fn f32s(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}
fn u32s(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

impl PropRenderer {
    pub fn new(gpu: &Gpu, set: &PropSet, cull: PropCull) -> GraphicsResult<Self> {
        if set.meshes.is_empty() || set.kinds.is_empty() {
            return Err(error("a prop set needs at least one mesh and one kind"));
        }
        let mut vertex_bytes = Vec::new();
        let mut index_bytes = Vec::new();
        let mut meshes = Vec::new();
        let (mut vertex_count, mut index_count) = (0u32, 0u32);
        for mesh in &set.meshes {
            let (lo, hi) = mesh
                .bounds()
                .ok_or_else(|| error("prop meshes need vertices"))?;
            let centre = [0, 1, 2].map(|i| (lo[i] + hi[i]) * 0.5);
            let radius = mesh
                .vertices
                .iter()
                .map(|v| {
                    let d = [0, 1, 2].map(|i| v.position[i] - centre[i]);
                    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
                })
                .fold(0.0, f32::max);
            meshes.push(MeshRange {
                first_index: index_count,
                index_count: mesh.indices.len() as u32,
                base_vertex: vertex_count as i32,
                centre,
                radius,
            });
            for v in &mesh.vertices {
                f32s(&mut vertex_bytes, &v.position);
                f32s(&mut vertex_bytes, &v.normal);
                f32s(&mut vertex_bytes, &v.uv);
            }
            u32s(&mut index_bytes, &mesh.indices);
            vertex_count += mesh.vertices.len() as u32;
            index_count += mesh.indices.len() as u32;
        }
        let mut kind_spheres = Vec::new();
        let mut kind_batches = Vec::new();
        let mut kind_bytes = Vec::new();
        let mut batch_count = 0u32;
        for lods in &set.kinds {
            if lods.is_empty() || lods.len() > MAX_PROP_LODS {
                return Err(error("a prop kind needs 1..=4 LOD meshes"));
            }
            if lods.iter().any(|(m, _)| m.0 as usize >= meshes.len()) {
                return Err(error("prop kind uses an unknown mesh"));
            }
            let spheres = || {
                lods.iter().map(|(mesh, _)| {
                    let mesh = &meshes[mesh.0 as usize];
                    (Vec3::from(mesh.centre), mesh.radius)
                })
            };
            let low = spheres().map(|(c, r)| c - r).reduce(Vec3::min);
            let high = spheres().map(|(c, r)| c + r).reduce(Vec3::max);
            let center = (low.unwrap_or_default() + high.unwrap_or_default()) * 0.5;
            let radius = spheres().map(|(c, r)| c.distance(center) + r);
            kind_spheres.push((center, radius.fold(0.0, f32::max)));
            kind_batches.push(batch_count);
            u32s(&mut kind_bytes, &[lods.len() as u32, batch_count, 0, 0]);
            let mut distance = [0f32; 4];
            for (i, (_, d)) in lods.iter().enumerate() {
                distance[i] = *d;
            }
            f32s(&mut kind_bytes, &distance);
            batch_count += lods.len() as u32;
        }
        let features = gpu.device.features();
        let downlevel = gpu.adapter.get_downlevel_capabilities().flags;
        let gpu_cull = cull == PropCull::Auto
            && features.contains(Features::INDIRECT_FIRST_INSTANCE)
            && downlevel.contains(DownlevelFlags::INDIRECT_EXECUTION)
            && downlevel.contains(DownlevelFlags::COMPUTE_SHADERS);
        let d = &gpu.device;
        let init = |label: &str, contents: &[u8], usage: BufferUsages| {
            d.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let uniform = |label: &str, size: u64| {
            d.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let storage = |binding: u32, read_only: bool, stage: ShaderStages| BindGroupLayoutEntry {
            binding,
            visibility: stage,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform_entry = |binding: u32, stage: ShaderStages| BindGroupLayoutEntry {
            binding,
            visibility: stage,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let (cull_pipeline, cull_layout) = if gpu_cull {
            let c = ShaderStages::COMPUTE;
            let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("prop cull"),
                entries: &[
                    storage(0, true, c),
                    storage(1, true, c),
                    storage(2, true, c),
                    storage(3, false, c),
                    storage(4, false, c),
                    uniform_entry(5, c),
                ],
            });
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("prop cull"),
                source: ShaderSource::Wgsl(include_str!("props_cull.wgsl").into()),
            });
            let pipeline = gpu.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("prop cull"),
                layout: Some(&d.create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("prop cull"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                })),
                module: &module,
                entry_point: Some("cull"),
                compilation_options: Default::default(),
                cache: None,
            });
            (Some(pipeline), Some(layout))
        } else {
            (None, None)
        };
        let vs = ShaderStages::VERTEX;
        let draw_layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("props"),
            entries: &[
                uniform_entry(0, ShaderStages::VERTEX_FRAGMENT),
                storage(1, true, vs),
                storage(2, true, vs),
            ],
        });
        let draw_module = d.create_shader_module(ShaderModuleDescriptor {
            label: Some("props"),
            source: ShaderSource::Wgsl(
                concat!(include_str!("srgb.wgsl"), include_str!("props.wgsl")).into(),
            ),
        });
        Ok(Self {
            gpu_cull,
            vertices: init("prop vertices", &vertex_bytes, BufferUsages::VERTEX),
            indices: init("prop indices", &index_bytes, BufferUsages::INDEX),
            kinds_buffer: init("prop kinds", &kind_bytes, BufferUsages::STORAGE),
            cells: init(
                "prop cells",
                &[0; 4],
                BufferUsages::STORAGE | BufferUsages::COPY_DST,
            ),
            cell_words: 1,
            cull_uniform: uniform("prop cull", CULL_BYTES),
            frame_uniform: uniform("prop frame", FRAME_BYTES),
            meshes,
            kinds: set.kinds.clone(),
            kind_spheres,
            kind_batches,
            batches: Vec::new(),
            instances: None,
            placed: Vec::new(),
            visible: None,
            args: None,
            base_args: Vec::new(),
            cull_pipeline,
            cull_layout,
            draw_layout,
            draw_module,
            pipelines: Vec::new(),
            depths: Vec::new(),
            cpu_slots: Vec::new(),
            belt: util::StagingBelt::new(gpu.device.clone(), 16 * 1024),
        })
    }

    /// Whether culling runs on the GPU.
    pub fn uses_gpu_culling(&self) -> bool {
        self.gpu_cull
    }

    pub fn instance_count(&self) -> usize {
        self.placed.len()
    }

    /// Replaces every instance (uploaded once, kept until the next call).
    /// After an error, the ones from before stay.
    pub fn set_instances(&mut self, gpu: &Gpu, instances: &[PropInstance]) -> GraphicsResult<()> {
        let mut per_kind = vec![0u32; self.kinds.len()];
        let mut bytes = Vec::with_capacity(instances.len().max(1) * INSTANCE_BYTES);
        let mut placed = Vec::with_capacity(instances.len());
        let mut cells = 0;
        for inst in instances {
            let kind = inst.kind.0 as usize;
            let (center, radius) = *self
                .kind_spheres
                .get(kind)
                .ok_or_else(|| error("prop instance of an unknown kind"))?;
            per_kind[kind] += 1;
            let m = &inst.transform.to_cols_array_2d();
            if !inst.transform.is_finite() {
                return Err(error("prop transform is not finite"));
            }
            let rows = [0, 1, 2].map(|r| [m[0][r], m[1][r], m[2][r], m[3][r]]);
            let centre = inst.transform.transform_point3(center);
            let scale = (0..3)
                .map(|col| (m[col][0].powi(2) + m[col][1].powi(2) + m[col][2].powi(2)).sqrt())
                .fold(0.0, f32::max);
            let sphere = [centre.x, centre.y, centre.z, radius * scale];
            if inst.cell.is_some_and(|cell| cell >= MAX_PROP_CELLS) {
                return Err(error("a prop's cell has too high a number"));
            }
            cells = cells.max(inst.cell.map_or(0, |cell| cell + 1));
            let cell = inst.cell.unwrap_or(u32::MAX);
            for r in rows {
                f32s(&mut bytes, &r);
            }
            f32s(&mut bytes, &inst.color);
            f32s(&mut bytes, &sphere);
            u32s(&mut bytes, &[inst.kind.0, cell, 0, 0]);
            placed.push(Placed {
                sphere,
                kind: inst.kind.0,
                cell,
            });
        }
        if bytes.is_empty() {
            bytes.resize(INSTANCE_BYTES, 0);
        }
        self.placed = placed;
        // A bit for every cell that a prop is in.
        let words = cells.div_ceil(32).max(1) as usize;
        if words != self.cell_words {
            self.cells = gpu.device.create_buffer(&BufferDescriptor {
                label: Some("prop cells"),
                size: words as u64 * 4,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.cell_words = words;
        }
        // Batches: one per (kind, LOD), each with room for every instance of
        // its kind.
        self.batches.clear();
        self.base_args.clear();
        let mut offset = 0u32;
        for (kind, lods) in self.kinds.iter().enumerate() {
            for (mesh, _) in lods {
                let mesh = self.meshes[mesh.0 as usize];
                self.batches.push(Batch { mesh, offset });
                u32s(
                    &mut self.base_args,
                    &[
                        mesh.index_count,
                        0,
                        mesh.first_index,
                        mesh.base_vertex as u32,
                        offset,
                    ],
                );
                offset += per_kind[kind];
            }
        }
        let d = &gpu.device;
        self.instances = Some(d.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("prop instances"),
            contents: &bytes,
            usage: BufferUsages::STORAGE,
        }));
        self.visible = Some(d.create_buffer(&BufferDescriptor {
            label: Some("prop visible slots"),
            size: u64::from(offset.max(1)) * 4,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
        self.args = Some(d.create_buffer(&BufferDescriptor {
            label: Some("prop indirect args"),
            size: self.base_args.len().max(20) as u64,
            usage: BufferUsages::STORAGE
                | BufferUsages::INDIRECT
                | BufferUsages::COPY_DST
                | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        }));
        self.cpu_slots = vec![Vec::new(); self.batches.len()];
        Ok(())
    }

    fn pipeline(&mut self, gpu: &Gpu, format: TextureFormat) -> RenderPipeline {
        if let Some((_, p)) = self.pipelines.iter().find(|(f, _)| *f == format) {
            return p.clone();
        }
        let d = &gpu.device;
        let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("props"),
            bind_group_layouts: &[Some(&self.draw_layout)],
            immediate_size: 0,
        });
        let pipeline = gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("props"),
            layout: Some(&layout),
            vertex: VertexState {
                module: &self.draw_module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(VertexBufferLayout {
                    array_stride: 32,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2],
                })],
            },
            primitive: PrimitiveState {
                cull_mode: Some(Face::Back),
                ..PrimitiveState::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &self.draw_module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        self.pipelines.push((format, pipeline.clone()));
        pipeline
    }

    fn depth_view(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<TextureView> {
        let fits = |(w, h, _): &(u32, u32, TextureView)| (*w, *h) == (width, height);
        if let Some(at) = self.depths.iter().position(fits) {
            let depth = self.depths.remove(at);
            self.depths.push(depth);
            return Ok(self.depths[self.depths.len() - 1].2.clone());
        }
        let texture = quasar_frame::texture_2d(
            &gpu.device,
            "prop depth",
            width,
            height,
            DEPTH,
            TextureUsages::RENDER_ATTACHMENT,
        )?;
        let view = texture.create_view(&Default::default());
        if self.depths.len() == MOST_DEPTHS {
            self.depths.remove(0);
        }
        self.depths.push((width, height, view.clone()));
        Ok(view)
    }

    /// A bit for each cell that is seen.
    fn cell_mask(&self, seen: &[usize]) -> Vec<u32> {
        let mut mask = vec![0u32; self.cell_words];
        for &cell in seen {
            // No prop is in a cell beyond the mask.
            if let Some(word) = mask.get_mut(cell / 32) {
                *word |= 1 << (cell % 32);
            }
        }
        mask
    }

    /// Records the frame's cull and draw work into one command buffer.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view: &PropView<'_>,
        shading: &PropShading,
        options: &PropPassOptions,
    ) -> GraphicsResult<PreparedProps> {
        let started = Instant::now();
        let (Some(instances), Some(visible), Some(args)) = (
            self.instances.clone(),
            self.visible.clone(),
            self.args.clone(),
        ) else {
            return Err(error("set_instances before preparing props"));
        };
        let frustum = Frustum::new(view.view_projection);
        let mask = view.visible_cells.map(|seen| self.cell_mask(seen));
        let mut encoder = gpu.encoder("props");
        let mut stats = PropStats {
            instances: self.placed.len(),
            batches: self.batches.len(),
            ..PropStats::default()
        };
        // Through the encoder, so that several views of one frame each keep
        // their own.
        let belt = &mut self.belt;
        let mut upload = |encoder: &mut CommandEncoder, buffer: &Buffer, at: u64, bytes: &[u8]| {
            if let Some(size) = BufferSize::new(bytes.len() as u64) {
                belt.write_buffer(encoder, buffer, at, size)
                    .copy_from_slice(bytes);
            }
            stats.upload_bytes += bytes.len();
        };
        // Frame uniform.
        let mut frame = Vec::with_capacity(FRAME_BYTES as usize);
        for col in view.view_projection.to_cols_array_2d() {
            f32s(&mut frame, &col);
        }
        let l = shading.light_direction;
        let len = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt().max(1e-6);
        f32s(
            &mut frame,
            &[l[0] / len, l[1] / len, l[2] / len, shading.light_intensity],
        );
        let encode = f32::from(shading.output_color_space == ColorSpace::Srgb);
        let c = shading.light_color;
        f32s(&mut frame, &[c[0], c[1], c[2], encode]);
        let a = shading.ambient;
        f32s(&mut frame, &[a[0], a[1], a[2], 0.0]);
        let f = shading.fog_color;
        f32s(&mut frame, &[f[0], f[1], f[2], shading.fog_density]);
        f32s(&mut frame, &[view.eye[0], view.eye[1], view.eye[2], 0.0]);
        upload(&mut encoder, &self.frame_uniform, 0, &frame);
        if self.gpu_cull {
            upload(&mut encoder, &args, 0, &self.base_args);
            if let Some(mask) = &mask {
                let mut bytes = Vec::with_capacity(mask.len() * 4);
                u32s(&mut bytes, mask);
                upload(&mut encoder, &self.cells, 0, &bytes);
            }
            let mut cull = Vec::with_capacity(CULL_BYTES as usize);
            for p in frustum.planes() {
                f32s(&mut cull, &p.to_array());
            }
            f32s(&mut cull, &[view.eye[0], view.eye[1], view.eye[2], 0.0]);
            u32s(
                &mut cull,
                &[
                    self.placed.len() as u32,
                    u32::from(view.visible_cells.is_some()),
                    0,
                    0,
                ],
            );
            f32s(&mut cull, &[view.lod_scale, 0.0, 0.0, 0.0]);
            upload(&mut encoder, &self.cull_uniform, 0, &cull);
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("prop cull"),
                layout: self.cull_layout.as_ref().expect("cull layout"),
                entries: &[
                    entry(0, &instances),
                    entry(1, &self.kinds_buffer),
                    entry(2, &self.cells),
                    entry(3, &args),
                    entry(4, &visible),
                    entry(5, &self.cull_uniform),
                ],
            });
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("prop cull"),
                timestamp_writes: None,
            });
            pass.set_pipeline(self.cull_pipeline.as_ref().expect("cull pipeline"));
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups((self.placed.len() as u32).div_ceil(64).max(1), 1, 1);
        } else {
            for slots in &mut self.cpu_slots {
                slots.clear();
            }
            for (i, p) in self.placed.iter().enumerate() {
                if !frustum.sees_sphere(Vec3::from_slice(&p.sphere), p.sphere[3]) {
                    continue;
                }
                if let Some(mask) = &mask
                    && p.cell != u32::MAX
                    && mask[p.cell as usize / 32] & (1 << (p.cell % 32)) == 0
                {
                    continue;
                }
                let lods = &self.kinds[p.kind as usize];
                let dx = [0, 1, 2].map(|k| p.sphere[k] - view.eye[k]);
                let dist = (dx[0] * dx[0] + dx[1] * dx[1] + dx[2] * dx[2]).sqrt() * view.lod_scale;
                if let Some(lod) = lods.iter().position(|(_, max)| dist <= *max) {
                    let batch = self.kind_batches[p.kind as usize] as usize + lod;
                    self.cpu_slots[batch].push(i as u32);
                }
            }
            let mut bytes = Vec::new();
            for (batch, slots) in self.batches.iter().zip(&self.cpu_slots) {
                bytes.clear();
                u32s(&mut bytes, slots);
                upload(&mut encoder, &visible, u64::from(batch.offset) * 4, &bytes);
            }
            stats.visible = Some(self.cpu_slots.iter().map(Vec::len).sum());
        }
        self.belt.finish_and_recall_on_submit(&encoder);
        let pipeline = self.pipeline(gpu, target.format);
        let depth = match &target.depth {
            Some(view) => view.clone(),
            None => self.depth_view(gpu, target.width, target.height)?,
        };
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("props"),
            layout: &self.draw_layout,
            entries: &[
                entry(0, &self.frame_uniform),
                entry(1, &instances),
                entry(2, &visible),
            ],
        });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("props"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: match options.clear_color {
                            Some([r, g, b, a]) => LoadOp::Clear(Color {
                                r: r.into(),
                                g: g.into(),
                                b: b.into(),
                                a: a.into(),
                            }),
                            None => LoadOp::Load,
                        },
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(Operations {
                        load: if options.clear_depth {
                            LoadOp::Clear(1.0)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
            for (b, batch) in self.batches.iter().enumerate() {
                if self.gpu_cull {
                    pass.draw_indexed_indirect(&args, b as u64 * ARGS_BYTES);
                    stats.draws += 1;
                } else {
                    let n = self.cpu_slots[b].len() as u32;
                    if n == 0 {
                        continue;
                    }
                    let m = batch.mesh;
                    pass.draw_indexed(
                        m.first_index..m.first_index + m.index_count,
                        m.base_vertex,
                        batch.offset..batch.offset + n,
                    );
                    stats.draws += 1;
                }
            }
        }
        stats.cpu_nanos = quasar_frame::nanos(started.elapsed());
        Ok(PreparedProps {
            commands: encoder.finish(),
            stats,
        })
    }

    /// Instances drawn by the last GPU-culled frame, read back from the
    /// indirect arguments (waits for the GPU; for tests and tools). `None`
    /// on the CPU path, whose [`PropStats::visible`] already has it.
    pub fn read_visible(&self, gpu: &Gpu) -> GraphicsResult<Option<usize>> {
        if !self.gpu_cull {
            return Ok(None);
        }
        let Some(args) = &self.args else {
            return Ok(Some(0));
        };
        let size = self.base_args.len().max(20) as u64;
        let staging = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("prop args readback"),
            size,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.encoder("prop args readback");
        encoder.copy_buffer_to_buffer(args, 0, &staging, 0, size);
        gpu.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        slice.map_async(MapMode::Read, |_| {});
        gpu.wait()?;
        let data = slice.get_mapped_range().map_err(error)?;
        let total = data
            .chunks(ARGS_BYTES as usize)
            .take(self.batches.len())
            .map(|a| u32::from_le_bytes([a[4], a[5], a[6], a[7]]) as usize)
            .sum();
        drop(data);
        staging.unmap();
        Ok(Some(total))
    }
}

fn entry(binding: u32, buffer: &Buffer) -> BindGroupEntry<'_> {
    BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}
