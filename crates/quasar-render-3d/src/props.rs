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
use crate::{Mat4, MeshData};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, error};
use std::time::Instant;
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;

const INSTANCE_BYTES: usize = 96;
const ARGS_BYTES: u64 = 20;
const CULL_BYTES: u64 = 6 * 16 + 16 + 16 + 16;
const FRAME_BYTES: u64 = 64 + 5 * 16;
/// Most LOD meshes per kind.
pub const MAX_PROP_LODS: usize = 4;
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
    /// Visibility cell (`None`: always passes the cell test).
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

/// Draws a [`PropSet`]'s instances.
pub struct PropRenderer {
    gpu_cull: bool,
    meshes: Vec<MeshRange>,
    kinds: Vec<Vec<(PropMeshId, f32)>>,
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
    depth: Option<(u32, u32, TextureView)>,
    cpu_slots: Vec<Vec<u32>>,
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

/// Frustum planes (`n·p + d >= 0` inside) of a `[0, 1]`-depth
/// view-projection.
fn planes(m: &Mat4) -> [[f32; 4]; 6] {
    let row = |i: usize| [m.0[0][i], m.0[1][i], m.0[2][i], m.0[3][i]];
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let add = |a: [f32; 4], b: [f32; 4], s: f32| {
        [
            a[0] + s * b[0],
            a[1] + s * b[1],
            a[2] + s * b[2],
            a[3] + s * b[3],
        ]
    };
    [
        add(r3, r0, 1.0),
        add(r3, r0, -1.0),
        add(r3, r1, 1.0),
        add(r3, r1, -1.0),
        r2,
        add(r3, r2, -1.0),
    ]
    .map(|p| {
        let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-20);
        p.map(|v| v / len)
    })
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
            let pipeline = d.create_compute_pipeline(&ComputePipelineDescriptor {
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
            source: ShaderSource::Wgsl(include_str!("props.wgsl").into()),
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
            depth: None,
            cpu_slots: Vec::new(),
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
    pub fn set_instances(&mut self, gpu: &Gpu, instances: &[PropInstance]) -> GraphicsResult<()> {
        let mut per_kind = vec![0u32; self.kinds.len()];
        let mut bytes = Vec::with_capacity(instances.len().max(1) * INSTANCE_BYTES);
        self.placed.clear();
        for inst in instances {
            let kind = inst.kind.0 as usize;
            let lods = self
                .kinds
                .get(kind)
                .ok_or_else(|| error("prop instance of an unknown kind"))?;
            per_kind[kind] += 1;
            let m = &inst.transform.0;
            if !inst.transform.finite() {
                return Err(error("prop transform is not finite"));
            }
            let rows = [0, 1, 2].map(|r| [m[0][r], m[1][r], m[2][r], m[3][r]]);
            // The LOD 0 mesh's sphere, transformed (radius by the largest
            // axis scale).
            let mesh = self.meshes[lods[0].0.0 as usize];
            let c = mesh.centre;
            let centre = rows.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2] + r[3]);
            let scale = (0..3)
                .map(|col| (m[col][0].powi(2) + m[col][1].powi(2) + m[col][2].powi(2)).sqrt())
                .fold(0.0, f32::max);
            // Every LOD shares the LOD 0 bounds; take the largest radius.
            let radius = lods
                .iter()
                .map(|(id, _)| self.meshes[id.0 as usize].radius)
                .fold(0.0, f32::max)
                * scale;
            let sphere = [centre[0], centre[1], centre[2], radius];
            let cell = inst.cell.unwrap_or(u32::MAX);
            for r in rows {
                f32s(&mut bytes, &r);
            }
            f32s(&mut bytes, &inst.color);
            f32s(&mut bytes, &sphere);
            u32s(&mut bytes, &[inst.kind.0, cell, 0, 0]);
            self.placed.push(Placed {
                sphere,
                kind: inst.kind.0,
                cell,
            });
        }
        if bytes.is_empty() {
            bytes.resize(INSTANCE_BYTES, 0);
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
        let pipeline = d.create_render_pipeline(&RenderPipelineDescriptor {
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
        if let Some((w, h, view)) = &self.depth
            && (*w, *h) == (width, height)
        {
            return Ok(view.clone());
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
        self.depth = Some((width, height, view.clone()));
        Ok(view)
    }

    fn cell_mask(&mut self, gpu: &Gpu, cells: Option<&[usize]>) -> Vec<u32> {
        let Some(cells) = cells else {
            return Vec::new();
        };
        let words = cells.iter().max().map_or(1, |m| m / 32 + 1);
        let mut mask = vec![0u32; words];
        for &c in cells {
            mask[c / 32] |= 1 << (c % 32);
        }
        if words > self.cell_words {
            self.cells = gpu.device.create_buffer(&BufferDescriptor {
                label: Some("prop cells"),
                size: words as u64 * 4,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.cell_words = words;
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
        let planes = planes(&view.view_projection);
        let mask = self.cell_mask(gpu, view.visible_cells);
        let mut stats = PropStats {
            instances: self.placed.len(),
            batches: self.batches.len(),
            ..PropStats::default()
        };
        let mut upload = |buffer: &Buffer, bytes: &[u8]| {
            gpu.queue.write_buffer(buffer, 0, bytes);
            stats.upload_bytes += bytes.len();
        };
        // Frame uniform.
        let mut frame = Vec::with_capacity(FRAME_BYTES as usize);
        for col in view.view_projection.0 {
            f32s(&mut frame, &col);
        }
        let l = shading.light_direction;
        let len = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt().max(1e-6);
        f32s(
            &mut frame,
            &[l[0] / len, l[1] / len, l[2] / len, shading.light_intensity],
        );
        let encode = if target.format.is_srgb() { 0.0 } else { 1.0 };
        let c = shading.light_color;
        f32s(&mut frame, &[c[0], c[1], c[2], encode]);
        let a = shading.ambient;
        f32s(&mut frame, &[a[0], a[1], a[2], 0.0]);
        let f = shading.fog_color;
        f32s(&mut frame, &[f[0], f[1], f[2], shading.fog_density]);
        f32s(&mut frame, &[view.eye[0], view.eye[1], view.eye[2], 0.0]);
        upload(&self.frame_uniform, &frame);
        if !mask.is_empty() {
            let mut bytes = Vec::with_capacity(mask.len() * 4);
            u32s(&mut bytes, &mask);
            upload(&self.cells, &bytes);
        }
        let mut encoder = gpu.encoder("props");
        if self.gpu_cull {
            upload(&args, &self.base_args);
            let mut cull = Vec::with_capacity(CULL_BYTES as usize);
            for p in planes {
                f32s(&mut cull, &p);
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
            upload(&self.cull_uniform, &cull);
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
                if !sphere_visible(&planes, p.sphere) {
                    continue;
                }
                if view.visible_cells.is_some()
                    && p.cell != u32::MAX
                    && mask
                        .get(p.cell as usize / 32)
                        .is_none_or(|w| w & (1 << (p.cell % 32)) == 0)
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
                if slots.is_empty() {
                    continue;
                }
                bytes.clear();
                u32s(&mut bytes, slots);
                gpu.queue
                    .write_buffer(&visible, u64::from(batch.offset) * 4, &bytes);
                stats.upload_bytes += bytes.len();
            }
            stats.visible = Some(self.cpu_slots.iter().map(Vec::len).sum());
        }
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

fn sphere_visible(planes: &[[f32; 4]; 6], s: [f32; 4]) -> bool {
    planes
        .iter()
        .all(|p| p[0] * s[0] + p[1] * s[1] + p[2] * s[2] + p[3] >= -s[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frustum_planes_contain_points_in_front_of_the_camera() {
        let proj = Mat4::perspective(1.0, 1.0, 0.1, 100.0).unwrap();
        let view = Mat4::look_at([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]).unwrap();
        let p = planes(&(proj * view));
        assert!(sphere_visible(&p, [0.0, 0.0, -10.0, 0.5]));
        assert!(!sphere_visible(&p, [0.0, 0.0, 10.0, 0.5]));
        assert!(!sphere_visible(&p, [0.0, 0.0, -150.0, 1.0]));
        assert!(!sphere_visible(&p, [50.0, 0.0, -10.0, 1.0]));
        assert!(sphere_visible(&p, [5.0, 0.0, -10.0, 1.0]));
    }
}
