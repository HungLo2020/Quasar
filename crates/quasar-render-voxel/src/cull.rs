//! Leaves out the clusters of a pass that its camera can't see, on the GPU
//! (`cull.wgsl`) or on the CPU. Both leave out the same.
use crate::batch::{ARGS_BYTES, Args, Run, Runs};
use crate::frame::f32_bytes;
use crate::rows::{Row, Rows};
use crate::{FaceGroup, STREAM_SMOOTH, VoxelCamera, VoxelRenderer, VoxelStats};
use quasar_frame::{FurthestDepth, Gpu, GraphicsResult, StagingBatch, TextureDesc, bind_entries};
use quasar_math::{DVec3, Frustum, Mat4, Vec3, Vec4};
use quasar_voxel::Face;
use quasar_voxel_view::DrawIndexedIndirect;
use std::ops::Range;
use std::sync::Arc;
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;

/// `Sight` in `cull.wgsl`: the six planes, the eye, the counts, and a matrix
/// and a size for the occluders.
const SIGHT_BYTES: u64 = 6 * 16 + 16 + 16 + 64 + 16;
/// In the counts: `HIDDEN`, `REVERSED` and `SAME` in `cull.wgsl`.
const HIDDEN: u32 = 1;
const REVERSED: u32 = 2;
const SAME: u32 = 4;
/// What a cluster is, above its count.
const KIND: u32 = 29;
const SMOOTH: u32 = 7;
/// In [`Slots::starts`]: the draw's program culls back faces.
const FACING: u32 = 1 << 31;

/// What can hide geometry from a [`VoxelGeometryPass`](crate::VoxelGeometryPass::occluders):
/// a depth picture, and the camera that it was taken with.
#[derive(Clone, Debug)]
pub struct Occluders {
    /// From a [`DepthPyramid`](quasar_frame::DepthPyramid).
    pub depth: FurthestDepth,
    /// The camera at the time, whose picture filled the whole depth texture.
    /// It may see less far than the pass does. Where the depth is at its far end,
    /// nothing was drawn, and nothing is hidden.
    pub camera: VoxelCamera,
}

/// How the clusters of a list of draws are culled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Culls {
    pub on_gpu: bool,
    /// The most draws that a listed one becomes. The last one goes over what
    /// can't be seen between its clusters. Each indirect draw takes some 30 ns
    /// of CPU time, seen or not.
    pub parts: u32,
}

impl Culls {
    /// Draws to make room for. No more than every other cluster starts one.
    fn slots(self, clusters: u32) -> u32 {
        clusters.div_ceil(2).min(self.parts)
    }
}

/// `Cluster` in `cull.wgsl`, with its box in the numbers of its grid slot and
/// its first quad or index in the page.
pub(crate) fn row(stream: u8, group: &FaceGroup, first: u32) -> Row {
    let kind = match group.facing {
        _ if stream == STREAM_SMOOTH => SMOOTH,
        None => 0,
        Some(face) => face.index() as u32 + 1,
    };
    let [min, max] = [group.min, group.max].map(|corner| corner.to_array().map(f32::to_bits));
    let count = group.quads | kind << KIND;
    [min[0], min[1], min[2], first, max[0], max[1], max[2], count]
}

/// The clusters of all chunks. Those of one chunk follow each other.
#[derive(Default)]
pub(crate) struct Clusters {
    rows: Rows,
    /// Ranges of 1, 2, 4 and so on rows that are free.
    free: Vec<Vec<u32>>,
    /// Once something was culled on the GPU.
    buffer: Option<Buffer>,
}

impl Clusters {
    fn size(count: usize) -> usize {
        count.next_power_of_two().trailing_zeros() as usize
    }

    /// Returns where the first is.
    pub fn add(&mut self, clusters: &[Row]) -> u32 {
        if clusters.is_empty() {
            return 0;
        }
        let size = Self::size(clusters.len());
        let free = self.free.get_mut(size).and_then(Vec::pop);
        let first = free.unwrap_or_else(|| self.rows.extend(1 << size));
        for (at, cluster) in (first..).zip(clusters) {
            *self.rows.change(at) = *cluster;
        }
        first
    }

    pub fn remove(&mut self, first: u32, count: usize) {
        if count == 0 {
            return;
        }
        let size = Self::size(count);
        if self.free.len() <= size {
            self.free.resize(size + 1, Vec::new());
        }
        self.free[size].push(first);
    }

    pub fn change(&mut self, at: u32) -> &mut Row {
        self.rows.change(at)
    }

    pub fn all_changed(&mut self) {
        self.rows.all_changed();
    }

    fn of(&self, listed: &DrawIndexedIndirect) -> &[Row] {
        let first = listed.first_index as usize;
        &self.rows.all()[first..first + listed.instance_count as usize]
    }
}

/// What a pass can see, relative to its camera's position.
pub(crate) struct Sight {
    pub frustum: Frustum,
    /// See [`VoxelCamera::eye`].
    pub eye: Vec4,
    /// Whether clusters that face away are left out, where the program culls
    /// back faces.
    pub skips_facing: bool,
    origin: DVec3,
    behind: Option<Behind>,
}

/// The [`Occluders`] of a pass, with what the shader needs of them.
struct Behind {
    /// From here to their picture.
    into: Mat4,
    size: [u32; 2],
    how: u32,
    view: TextureView,
}

/// The draws that are left of a list, and if the GPU culls it, what does that
/// and the arguments that it writes.
type Culled<P> = (Arc<Runs<P>>, Option<(Culling, Args)>);

impl Sight {
    pub fn new(camera: &VoxelCamera, skips_facing: bool) -> Self {
        Self {
            frustum: Frustum::new(camera.relative_view_projection()),
            eye: camera.eye(),
            skips_facing,
            origin: camera.position,
            behind: None,
        }
    }

    /// Leaves out what is hidden behind `occluders`, if the GPU does it.
    pub fn behind(mut self, camera: &VoxelCamera, occluders: &Occluders) -> Self {
        let (depth, from) = (&occluders.depth, &occluders.camera);
        let moved = (camera.position - from.position).as_vec3();
        let into = from.relative_view_projection();
        let is_same = moved == Vec3::ZERO && into == camera.relative_view_projection();
        let flag = |is: bool, flag| if is { flag } else { 0 };
        self.behind = Some(Behind {
            into: into * Mat4::from_translation(moved),
            size: depth.size,
            how: HIDDEN | flag(depth.reversed, REVERSED) | flag(is_same, SAME),
            view: depth.view.clone(),
        });
        self
    }

    fn bytes(&self, draws: u32) -> Vec<u8> {
        let mut bytes = f32_bytes(self.frustum.planes().iter().flat_map(Vec4::to_array));
        bytes.extend(f32_bytes(self.eye.to_array()));
        let behind = self.behind.as_ref();
        let how = behind.map_or(0, |b| b.how);
        let info = [draws, u32::from(self.skips_facing), how, 0];
        bytes.extend(info.map(u32::to_ne_bytes).as_flattened());
        let into = behind.map_or(Mat4::IDENTITY, |b| b.into);
        bytes.extend(f32_bytes(into.to_cols_array()));
        let [width, height] = behind.map_or([1, 1], |b| b.size).map(|s| s as f32);
        bytes.extend(f32_bytes([width, height, 0.0, 0.0]));
        debug_assert_eq!(bytes.len() as u64, SIGHT_BYTES);
        bytes
    }

    fn within(&self, model: &Mat4) -> LocalSight {
        let axes = [0, 1, 2].map(|axis| model.col(axis).truncate());
        let from_eye = self.eye.truncate() - model.col(3).truncate() * self.eye.w;
        LocalSight {
            frustum: self.frustum.within(model),
            eye: Vec3::from_array(axes.map(|axis| axis.dot(from_eye))),
            cell: axes[0].length_squared() * self.eye.w,
        }
    }
}

/// A [`Sight`] in the numbers of a grid slot.
struct LocalSight {
    frustum: Frustum,
    eye: Vec3,
    cell: f32,
}

impl LocalSight {
    #[inline]
    fn sees(&self, cluster: &Row, skips_facing: bool) -> bool {
        let corner =
            |at: usize| Vec3::from_array([0, 1, 2].map(|i| f32::from_bits(cluster[at + i])));
        let (min, max) = (corner(0), corner(4));
        let face = (cluster[7] >> KIND).checked_sub(1);
        let faces = match face.and_then(|face| Face::from_index(face as usize)) {
            Some(face) if skips_facing => {
                let axis = face.axis();
                if face.is_positive() {
                    self.eye[axis] > min[axis] * self.cell
                } else {
                    self.eye[axis] < max[axis] * self.cell
                }
            }
            _ => true,
        };
        faces && self.frustum.sees_box(min, max)
    }
}

/// Where the draws go that the GPU writes for each listed one.
pub(crate) struct Slots {
    /// The first of each, and where the last ones end. No draw becomes more
    /// than every other of its clusters. With [`FACING`].
    starts: Vec<u32>,
    buffer: Buffer,
}

impl Slots {
    pub fn of<P>(&self, run: &Run<P>) -> Range<u32> {
        let at = |draw: usize| self.starts[draw] & !FACING;
        at(run.draws.start)..at(run.draws.end)
    }
}

fn starts<P: Copy>(runs: &Runs<P>, culls: Culls, culls_back: &impl Fn(P) -> bool) -> Vec<u32> {
    let mut starts = Vec::with_capacity(runs.args().len() + 1);
    let mut at = 0;
    for run in &runs.runs {
        // There can be room between them.
        starts.resize(run.draws.start, at);
        let facing = if culls_back(run.program) { FACING } else { 0 };
        for listed in &runs.args()[run.draws.clone()] {
            starts.push(at | facing);
            at += culls.slots(listed.instance_count);
        }
    }
    starts.resize(runs.args().len() + 1, at);
    starts
}

pub(crate) struct Culler {
    layout: BindGroupLayout,
    pipeline: ComputePipeline,
    sight: Buffer,
    /// Bound where a pass has no occluders.
    nothing: TextureView,
}

/// What a pass culls before it draws.
pub(crate) struct Culling {
    group: BindGroup,
    draws: u32,
}

impl Culler {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let read = |binding| entry(binding, BufferBindingType::Storage { read_only: true });
        let write = BufferBindingType::Storage { read_only: false };
        let layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("voxel cull"),
                entries: &[
                    read(0),
                    read(1),
                    read(2),
                    read(3),
                    read(4),
                    entry(5, BufferBindingType::Uniform),
                    entry(6, write),
                    BindGroupLayoutEntry {
                        binding: 7,
                        visibility: ShaderStages::COMPUTE,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: false },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });
        let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("voxel cull"),
            source: ShaderSource::Wgsl(include_str!("cull.wgsl").into()),
        });
        let pipeline_layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("voxel cull"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
        let pipeline = gpu.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("voxel cull"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cull"),
            compilation_options: Default::default(),
            cache: None,
        });
        let sight = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("voxel sight"),
            size: SIGHT_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let nothing = TextureDesc::new("nothing", TextureFormat::R32Float, (1, 1));
        let nothing = nothing.create(&gpu.device)?;
        Ok(Self {
            layout,
            pipeline,
            sight,
            nothing: nothing.create_view(&Default::default()),
        })
    }

    pub fn record(&self, encoder: &mut CommandEncoder, culling: &Culling) {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("voxel cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &culling.group, &[]);
        pass.dispatch_workgroups(culling.draws.div_ceil(64), 1, 1);
    }
}

impl VoxelRenderer {
    /// Culls the clusters of `listed`. `culls_back` says which programs cull back
    /// faces. Goes before the uploads are encoded; what it returns for the GPU
    /// is [recorded](Culler::record) after them.
    pub(crate) fn cull<P: Copy + PartialEq>(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        listed: &mut Arc<Runs<P>>,
        sight: &Sight,
        culls_back: impl Fn(P) -> bool,
        stats: &mut VoxelStats,
    ) -> GraphicsResult<Culled<P>> {
        let Some(culls) = listed.culls else {
            return Ok((listed.clone(), None));
        };
        if culls.on_gpu {
            // Draws that wait have it only if it is as it was.
            if let Some(listed) = Arc::get_mut(listed) {
                self.keep_clusters(gpu, uploads, listed, culls, &culls_back);
            }
            if let Some(culled) = self.cull_on_gpu(gpu, uploads, listed, sight)? {
                return Ok((listed.clone(), Some(culled)));
            }
        }
        let seen = self.cull_on_cpu(listed, sight, culls, culls_back, stats);
        Ok((Arc::new(seen), None))
    }

    /// Gives a list that the GPU culls its buffers, and brings them up to date.
    fn keep_clusters<P: Copy>(
        &self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        runs: &mut Runs<P>,
        culls: Culls,
        culls_back: impl Fn(P) -> bool,
    ) {
        self.keep_args(gpu, uploads, runs);
        if !std::mem::take(&mut runs.moved) && runs.slots.is_some() {
            return;
        }
        let starts = starts(runs, culls, &culls_back);
        let bytes = starts.iter().flat_map(|s| s.to_ne_bytes());
        let mut bytes: Vec<u8> = bytes.collect();
        let old = runs.slots.take().map(|old| old.buffer);
        let buffer = match old.filter(|old| old.size() >= bytes.len() as u64) {
            Some(buffer) => {
                uploads.write(&buffer, 0, &bytes);
                buffer
            }
            None => {
                bytes.resize(bytes.len() + (starts.len() / 8 + 8) * 4, 0);
                gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                    label: Some("voxel cull slots"),
                    contents: &bytes,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                })
            }
        };
        runs.slots = Some(Slots { starts, buffer });
    }

    /// Prepares to cull a [kept](Self::keep_clusters) list on the GPU, before
    /// the uploads are encoded. Returns the arguments of what stays. `None`:
    /// there is nothing to draw, or no buffer for it, and the CPU has to do it.
    fn cull_on_gpu<P>(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        runs: &Runs<P>,
        sight: &Sight,
    ) -> GraphicsResult<Option<(Culling, Args)>> {
        let (Some(slots), Some(listed)) = (&runs.slots, &runs.kept) else {
            return Ok(None);
        };
        let size = u64::from(*slots.starts.last().unwrap_or(&0)) * ARGS_BYTES;
        let limits = gpu.device.limits();
        if size == 0
            || size
                > limits
                    .max_storage_buffer_binding_size
                    .min(limits.max_buffer_size)
        {
            return Ok(None);
        }
        let clusters = &mut self.clusters;
        if Self::grow(
            gpu,
            &mut clusters.buffer,
            "voxel clusters",
            clusters.rows.bytes(),
            BufferUsages::STORAGE,
        )? {
            clusters.rows.all_changed();
        }
        let args = self.take_args(gpu, size, true)?;
        let clusters = &mut self.clusters;
        let (Some(cluster_buffer), Some(instances)) = (&clusters.buffer, &self.instance_buffer)
        else {
            return Ok(None);
        };
        clusters.rows.upload(uploads, cluster_buffer);
        let draws = runs.args().len() as u32;
        uploads.write(&self.culler.sight, 0, &sight.bytes(draws));
        let behind = sight.behind.as_ref().map(|b| &b.view);
        let behind = behind.unwrap_or(&self.culler.nothing);
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("voxel cull"),
            layout: &self.culler.layout,
            entries: &bind_entries([
                (0, cluster_buffer.as_entire_binding()),
                (1, listed.as_entire_binding()),
                (2, slots.buffer.as_entire_binding()),
                (3, instances.as_entire_binding()),
                (4, self.views.now().grids.binding()),
                (5, self.culler.sight.as_entire_binding()),
                (6, args.buffer.as_entire_binding()),
                (7, BindingResource::TextureView(behind)),
            ]),
        });
        Ok(Some((Culling { group, draws }, args)))
    }

    /// What stays of a list of clusters.
    fn cull_on_cpu<P: Copy + PartialEq>(
        &self,
        listed: &Runs<P>,
        sight: &Sight,
        culls: Culls,
        culls_back: impl Fn(P) -> bool,
        stats: &mut VoxelStats,
    ) -> Runs<P> {
        let models = self.grid_matrices(sight.origin);
        let mut seen = Runs::default();
        let mut local: Vec<Option<LocalSight>> = Vec::new();
        local.resize_with(models.len(), || None);
        let mut args = Vec::new();
        for run in &listed.runs {
            let skips_facing = sight.skips_facing && culls_back(run.program);
            args.clear();
            for draw in &listed.args()[run.draws.clone()] {
                if draw.index_count == 0 {
                    continue;
                }
                let grid = self.instance_grid(draw.first_instance) as usize;
                let sight = local[grid].get_or_insert_with(|| sight.within(&models[grid]));
                let first = args.len();
                let mut next = 0;
                for cluster in self.clusters.of(draw) {
                    if !sight.sees(cluster, skips_facing) {
                        stats.clusters_culled += 1;
                        continue;
                    }
                    let (at, count) = (cluster[3], cluster[7] & ((1 << KIND) - 1));
                    let is_smooth = run.stream == STREAM_SMOOTH;
                    let is_last = args.len() - first == culls.slots(draw.instance_count) as usize;
                    if args.len() > first && (at == next || is_last) {
                        let last: &mut DrawIndexedIndirect = args.last_mut().expect("added before");
                        last.index_count += (at + count - next) * 6;
                    } else {
                        args.push(DrawIndexedIndirect {
                            index_count: if is_smooth { count } else { count * 6 },
                            instance_count: 1,
                            first_index: if is_smooth { at } else { 0 },
                            base_vertex: if is_smooth {
                                draw.base_vertex
                            } else {
                                (at * 4) as i32
                            },
                            first_instance: draw.first_instance,
                        });
                    }
                    next = at + count;
                }
            }
            if !args.is_empty() {
                let triangles = args.iter().map(crate::batch::triangles).sum();
                seen.append(run, &args, triangles);
            }
        }
        seen.covers(listed);
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_clusters_are_used_again() {
        let mut all = Clusters::default();
        let three = all.add(&[[1; 8]; 3]);
        let one = all.add(&[[2; 8]]);
        assert_eq!((three, one, all.add(&[])), (0, 4, 0));
        all.remove(three, 3);
        assert_eq!(all.add(&[[3; 8]; 2]), 5, "another size");
        assert_eq!(all.add(&[[4; 8]; 4]), three);
        all.remove(0, 0);
        assert_eq!(all.rows.all().len(), 7);
    }

    /// Both leave out the same clusters of chunks anywhere, and join the same
    /// neighbours.
    #[test]
    #[ignore = "requires Vulkan"]
    fn the_gpu_writes_the_draws_that_the_cpu_does() {
        use crate::*;
        use quasar_math::{DQuat, DVec3, IVec3};
        use quasar_voxel::{GridId, GridTransform, Layer};

        let gpu = Gpu::headless().unwrap();
        let materials = VoxelMaterials::solid_colors(&gpu, &[[255; 4]]).unwrap();
        let wgsl = "fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput \
            { return place(instance, vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0)); }";
        let format = VoxelVertexFormat::new(1, wgsl, |_, words| words.push(0));
        let config = VoxelRendererConfig {
            page_bytes: 1 << 16,
            ..VoxelRendererConfig::default()
        };
        let mut renderer =
            VoxelRenderer::with_vertex_format(&gpu, materials, config, format).unwrap();
        assert!(renderer.gpu_cull);
        let mut some = 7u32;
        let mut random = move |below: u32| {
            some = some.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (some >> 16) % below
        };
        for i in 0..400 {
            let grid = GridId(i % 3);
            let turn = GridTransform {
                position: DVec3::splat((i % 3) as f64 * 40.0),
                rotation: DQuat::from_rotation_y((i % 3) as f64 * 0.7),
            };
            renderer.set_grid(grid, turn, (1 + i % 3) as f64 * 0.5);
            let quads = 1 + random(300);
            let words = vec![0; quads as usize];
            let mut layer =
                EncodedLayer::new(Layer::Opaque, words, quads, Vec3::ZERO, Vec3::splat(16.0));
            layer.split(1 + random(30), |_| {
                let min = Vec3::from_array([0; 3].map(|_| random(12) as f32));
                let max = min + Vec3::from_array([0; 3].map(|_| random(4) as f32));
                (quasar_voxel::Face::from_index(random(9) as usize), min, max)
            });
            let at = IVec3::from_array([0; 3].map(|_| random(12) as i32 - 6));
            let place = ChunkPlacement::new(at * 16);
            let key = ChunkKey::new(grid, IVec3::new(i as i32, 0, 0));
            let layers = [layer.clone(), layer.with_variant(1)];
            renderer.upload_encoded(&gpu, key, place, &layers).unwrap();
        }
        let projection = quasar_math::perspective(1.2, 1.5, 0.1, 90.0).unwrap();
        let mut seen = 0;
        for i in 0..12 {
            let turn = i as f32;
            let camera = VoxelCamera::looking(
                DVec3::new(f64::from(turn), 5.0, -20.0),
                Vec3::new(turn.sin(), 0.2, turn.cos()),
                Vec3::Y,
                projection,
            );
            let sight = Sight::new(&camera.unwrap(), i % 4 > 0);
            let culls = Culls {
                on_gpu: true,
                parts: [1, 3, 100][i % 3],
            };
            let mut runs = Runs::culled(Some(culls));
            for r in renderer.draws.records() {
                runs.push_loose(0, 0u8, r);
            }
            runs.settle();
            assert!(runs.joined > 100 && runs.runs.len() > 3);
            let mut listed = Arc::new(runs);
            let (drawn, stats) = renderer
                .prepare_with(&gpu, |this| {
                    let mut uploads = StagingBatch::new(&gpu);
                    let mut stats = VoxelStats::default();
                    let vp = Mat4::IDENTITY;
                    this.write_frame(
                        &gpu,
                        &mut uploads,
                        sight.origin,
                        vp,
                        None,
                        &VoxelShading::default(),
                    )?;
                    let culled = this.cull(
                        &gpu,
                        &mut uploads,
                        &mut listed,
                        &sight,
                        |_| true,
                        &mut stats,
                    )?;
                    let (culling, args) = culled.1.expect("on the GPU");
                    let mut encoder = gpu.encoder("cull");
                    this.encode_pass_uploads(&mut uploads, &mut encoder);
                    this.culler.record(&mut encoder, &culling);
                    let on_cpu = this.cull_on_cpu(&listed, &sight, culls, |_| true, &mut stats);
                    let read = gpu.device.create_buffer(&BufferDescriptor {
                        label: None,
                        size: args.buffer.size(),
                        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    });
                    encoder.copy_buffer_to_buffer(&args.buffer, 0, &read, 0, read.size());
                    gpu.queue.submit([encoder.finish()]);
                    read.slice(..).map_async(MapMode::Read, |r| r.unwrap());
                    gpu.device.poll(PollType::wait_indefinitely()).unwrap();
                    let bytes = read.slice(..).get_mapped_range().unwrap().to_vec();
                    let words: Vec<u32> = (bytes.as_chunks().0.iter())
                        .map(|word| u32::from_ne_bytes(*word))
                        .collect();
                    // Run by run, without those that draw nothing.
                    let slots = listed.slots.as_ref().unwrap();
                    let mut left = on_cpu.runs.iter();
                    for run in &listed.runs {
                        let slots = slots.of(run);
                        let written =
                            &words.as_chunks::<5>().0[slots.start as usize..slots.end as usize];
                        let written: Vec<_> = written.iter().filter(|a| a[1] > 0).collect();
                        if written.is_empty() {
                            continue;
                        }
                        let run = left.next().unwrap();
                        let expected: Vec<_> = (on_cpu.args()[run.draws.clone()].iter())
                            .map(|a| {
                                [
                                    a.index_count,
                                    a.instance_count,
                                    a.first_index,
                                    a.base_vertex as u32,
                                    a.first_instance,
                                ]
                            })
                            .collect();
                        assert!(written.iter().copied().eq(&expected), "camera {i}");
                    }
                    assert!(left.next().is_none());
                    Ok((on_cpu.args().len(), stats))
                })
                .unwrap();
            assert!(stats.clusters_culled > 1000, "{stats:?}");
            seen += drawn;
        }
        assert!(seen > 1000, "{seen}");
    }
}
