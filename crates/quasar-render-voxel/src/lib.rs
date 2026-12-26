//! wgpu voxel renderer for Quasar's voxel stack.
//!
//! [`VoxelRenderer`] draws `quasar-voxel-mesh` output on a caller-owned
//! VulkanicGAL device and frame:
//!
//! * Geometry lives in three paged, deferred-free arenas
//!   (`quasar-voxel-view::PagedArena`): 12-byte packed quads, 20-byte model
//!   vertices and 16-byte smooth vertices with their indices. Vertex shaders
//!   pull from storage buffers; there are no vertex buffers. Quads are
//!   indexed, so each corner is computed once.
//! * Per-chunk instances reference a per-grid table of camera-relative
//!   transforms (computed in `f64`), so worlds far from the origin render
//!   without jitter and moving grids only update one matrix.
//! * Opaque and cutout draws are culled on the GPU by a compute pass that
//!   writes indirect arguments for `multi_draw_indirect` when the device
//!   supports `INDIRECT_FIRST_INSTANCE`; otherwise (or with
//!   [`CullMode::Cpu`]) the CPU culls and issues direct draws. Draws the CPU
//!   puts in order (translucent chunks, [`VoxelGeometryPass`]) also go out
//!   as multi-draws, one per stretch of neighbours that share their state.
//! * A game can replace the quad format with its own
//!   ([`VoxelRenderer::with_vertex_format`], [`VoxelVertexFormat`]): it
//!   encodes each quad into its own words and supplies the WGSL that decodes
//!   them, and can pass extra data to fragment programs.
//!   A game whose meshing workers already wrote the words uploads them as
//!   they are (`VoxelRenderer::upload_encoded`, `EncodedLayer`).
//! * Optionally (`VoxelRendererConfig::face_groups`) opaque and cutout quads
//!   are uploaded in face-direction groups, and
//!   each pass skips, per chunk, the groups that cannot face its camera
//!   (`VoxelPassOptions::face_groups`).
//! * Translucent chunks draw back to front and re-sort their quads when the
//!   camera crosses a quad plane.
//! * Light per cell can come apart from the geometry
//!   ([`VoxelRenderer::set_chunk_light`]), so that it changes without
//!   meshing again: light on moving grids.
//! * Lighting and shadows use render-3d's shared [`quasar_render_3d::LIGHTING_WGSL`]
//!   module, so voxels and meshes light identically. Voxels can also cast into
//!   render-3d shadow maps through [`VoxelRenderer::prepare_depth`].
//! * [`FarTerrain`] fills the ground beyond the loaded area with heightfield
//!   LOD tiles on their own grid.
mod batch;
mod cell_light;
mod color;
mod colored;
mod depth;
mod encoded;
mod facing;
pub mod far;
mod frame;
mod grids;
pub mod hybrid;
mod in_order;
mod instances;
mod listed;
mod materials;
mod options;
mod overlay;
mod pass;
mod pass_programs;
mod pipelines;
mod retire;
mod sort;
mod spaces;
mod upload;
mod variant_set;
mod view;

pub use batch::QuadIndices;
pub use cell_light::LightReach;
pub use colored::colored_light_format;
pub use encoded::{EncodedLayer, FaceGroup};
pub use far::{FarStats, FarTerrain};
pub use hybrid::{HybridFrame, Stage};
pub use materials::{MaterialDef, MaterialFilter, VoxelMaterials};
pub use options::{
    CullMode, GeometryMemory, GridLook, OverlayBox, UploadStats, VoxelPassOptions, VoxelPrograms,
    VoxelRendererConfig, VoxelShading, VoxelStats, VoxelVertexFormat,
};
pub use pass::{
    BindingKind, DrawStep, LayerVariant, PassFormats, PassSampler, PassTarget, PreparedDraws,
    ProgramBindings, ProgramSource, SharedSource, VoxelGeometryPass, VoxelProgram,
};
pub use pass_programs::{
    BuiltVoxelPipelines, InstalledVoxelPipelines, VoxelBuildFailure, VoxelPipelineBuild,
};
pub use variant_set::VariantSet;

use color::CullCache;
use grids::GridSlot;
use pipelines::{Extras, PassKind};
use quasar_frame::{Gpu, GraphicsResult, StagingBatch, error, validation_scope as checked};
use quasar_math::{DMat4, DVec3, IVec3, Mat4, Vec3};
use quasar_voxel::{FxHashMap, GridId};
use quasar_voxel_view::{DrawList, PagedArena};
use std::collections::HashMap;
use std::sync::Arc;
use upload::{ChunkData, Stream};
use vulkanic_gal::*;

const STREAM_PACKED: u8 = 0;
const STREAM_MODEL: u8 = 1;
const STREAM_SMOOTH: u8 = 2;
const STREAM_CUSTOM: u8 = 3;
/// Bytes per addressable element: a packed quad, a model quad (four
/// 20-byte vertices) and a smooth vertex. Draw ranges index these elements.
/// The custom stream's element is one quad of the game's format.
const ELEMENT_BYTES: [u64; 3] = [12, 80, 16];
const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
/// Format of the normal G-buffer ([`VoxelPassOptions::gbuffer`]).
pub const GBUFFER_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// `Frame` uniform: view-projection plus four `vec4`s.
const FRAME_BYTES: u64 = 128;

/// Identifies uploaded geometry: a chunk (level 0) or LOD node of a grid.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ChunkKey {
    pub grid: GridId,
    pub chunk: IVec3,
    pub level: u32,
}

impl ChunkKey {
    pub fn new(grid: GridId, chunk: IVec3) -> Self {
        Self {
            grid,
            chunk,
            level: 0,
        }
    }
    fn order(&self) -> (GridId, (i32, i32, i32), u32) {
        (
            self.grid,
            (self.chunk.x, self.chunk.y, self.chunk.z),
            self.level,
        )
    }
}
impl Ord for ChunkKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order().cmp(&other.order())
    }
}
impl PartialOrd for ChunkKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Where uploaded chunk-local geometry sits in its grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChunkPlacement {
    /// Grid voxel coordinate of the chunk's local origin.
    pub origin: IVec3,
    /// Voxels per local unit (2^level for LOD nodes).
    pub scale: f32,
}

impl ChunkPlacement {
    pub fn new(origin: IVec3) -> Self {
        Self { origin, scale: 1.0 }
    }
}

/// Camera with an `f64` world position.
#[derive(Clone, Copy, Debug)]
pub struct VoxelCamera {
    pub position: DVec3,
    /// World-to-view (right-handed, `quasar-math` conventions).
    pub view: DMat4,
    /// `[0, 1]` depth projection.
    pub projection: Mat4,
}

impl VoxelCamera {
    /// Camera at `position` looking along `direction` (`up` must not be
    /// parallel). The view is a rotation plus an `f64` translation, so the
    /// camera-relative matrix is exact at any distance from the origin.
    pub fn looking(position: DVec3, direction: Vec3, up: Vec3, projection: Mat4) -> Option<Self> {
        let rotation = quasar_math::look_to(Vec3::ZERO, direction, up)?;
        Some(Self {
            position,
            view: rotation.as_dmat4() * DMat4::from_translation(-position),
            projection,
        })
    }
    /// View-projection for camera-relative world positions.
    pub fn relative_view_projection(&self) -> Mat4 {
        let relative = self.view * DMat4::from_translation(self.position);
        self.projection * relative.as_mat4()
    }
}

/// Distance fog in camera-relative metres. The same type configures mesh fog
/// ([`quasar_render_3d::SurfaceRenderState3D::set_fog`]), so voxels and
/// meshes fade identically.
pub use quasar_render_3d::Fog;

/// Commands to submit in order with the caller's other passes. They also
/// carry the uploads of what changed since the last pass, so don't drop them
/// without submitting them.
pub struct PreparedVoxels {
    pub commands: CommandBuffer,
    pub stats: VoxelStats,
    /// Frame number; pass it to [`VoxelRenderer::retire`] once complete.
    pub submission: u64,
}

/// What [`VoxelRenderer::encode_pass`] recorded into the game's own encoder.
pub struct EncodedVoxels {
    pub stats: VoxelStats,
    /// Like [`PreparedVoxels::submission`].
    pub submission: u64,
}

/// The frustum's planes, the counts and the eye that `cull.wgsl` reads.
const CULL_PLANE_BYTES: u64 = 6 * 16 + 16 + 16;

/// See the crate docs.
pub struct VoxelRenderer {
    config: VoxelRendererConfig,
    gpu_cull: bool,
    /// Whether CPU-ordered draws go out as multi-draws.
    indirect: bool,
    streams: [Stream; 4],
    custom: Option<VoxelVertexFormat>,
    draws: DrawList,
    chunks: FxHashMap<ChunkKey, ChunkData>,
    grid_slots: Vec<Option<GridSlot>>,
    /// The slot of each region of each grid. Every grid has region 0.
    grid_index: HashMap<(GridId, [i32; 3]), u32>,
    /// The slots of each grid, that of region 0 first.
    grid_regions: HashMap<GridId, Vec<u32>>,
    free_grid_slots: Vec<u32>,
    instances: instances::Instances,
    frame: u64,
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    module: ShaderModule,
    /// The module's source, for pack programs appended to it.
    source: Arc<str>,
    program_modules: HashMap<u64, ShaderModule>,
    pipelines: HashMap<(u8, PassKind), RenderPipeline>,
    overlay_layout: BindGroupLayout,
    overlay_pipelines: HashMap<(TextureFormat, Extras), RenderPipeline>,
    cull_layout: BindGroupLayout,
    cull_pipeline: ComputePipeline,
    instance_buffer: Option<Buffer>,
    views: view::Views,
    /// Buffers with the arguments of batched draws.
    args: Vec<batch::Args>,
    /// Commands with uploads were dropped.
    lost: Arc<std::sync::atomic::AtomicBool>,
    cull_records: Option<Buffer>,
    cull_args: Option<Buffer>,
    cull_planes: Buffer,
    /// Per pattern in use: its indices for this many quads.
    quad_indices: HashMap<QuadIndices, (Buffer, u32)>,
    /// Quads of the largest draw uploaded so far.
    most_quads: u32,
    overlay_buffer: Option<Buffer>,
    empty_shadow: TextureView,
    comparison: Sampler,
    materials: VoxelMaterials,
    depths: HashMap<TextureView, Texture>,
    resources_generation: u64,
    retirement: retire::Retirement,
    upload_scratch: Vec<u8>,
    /// With [`VoxelRendererConfig::staged_uploads`].
    staged: Option<StagingBatch>,
    visible_filters: HashMap<GridId, std::collections::HashSet<IVec3>>,
    /// Bumped whenever draw records or visibility filters change.
    draw_version: u64,
    cull_cache: Option<CullCache>,
    /// Chunks with translucent layers (re-sorted per frame).
    translucent_keys: std::collections::BTreeSet<ChunkKey>,
    /// Chunks with a [stale](crate::sort::Translucent::stale) order.
    stale_orders: Vec<ChunkKey>,
    pass_programs: pass_programs::PassPrograms,
    pass_binder: quasar_frame::ProgramBinder,
    /// The draws of the last passes in the game's order.
    listed: Vec<listed::Listed>,
    changes: listed::Changes,
    cell_lights: cell_light::CellLights,
}

/// Bindings >= 100 are compute-only (cull layout), renumbered by 100.
fn entry(binding: u32, ty: BindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding: binding % 100,
        visibility: if binding >= 100 {
            ShaderStages::COMPUTE
        } else {
            ShaderStages::VERTEX_FRAGMENT
        },
        ty,
        count: None,
    }
}
fn storage(binding: u32, read_only: bool) -> BindGroupLayoutEntry {
    entry(
        binding,
        BindingType::Buffer {
            ty: BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}
fn uniform(binding: u32) -> BindGroupLayoutEntry {
    entry(
        binding,
        BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}

impl VoxelRenderer {
    pub fn new(
        gpu: &Gpu,
        materials: VoxelMaterials,
        config: VoxelRendererConfig,
    ) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu, materials, config, None))?
    }

    /// Like [`new`](Self::new), with quads in a game-defined format.
    pub fn with_vertex_format(
        gpu: &Gpu,
        materials: VoxelMaterials,
        config: VoxelRendererConfig,
        format: VoxelVertexFormat,
    ) -> GraphicsResult<Self> {
        if format.words_per_quad == 0 {
            return Err(error(
                "a voxel vertex format needs at least one word per quad",
            ));
        }
        checked(gpu, || Self::create(gpu, materials, config, Some(format)))?
    }

    fn create(
        gpu: &Gpu,
        materials: VoxelMaterials,
        config: VoxelRendererConfig,
        custom: Option<VoxelVertexFormat>,
    ) -> GraphicsResult<Self> {
        if config.page_bytes < 1 << 16
            || config.page_bytes > gpu.device.limits().max_storage_buffer_binding_size
        {
            return Err(error(
                "voxel page size must be 64 KiB..=max storage binding size",
            ));
        }
        const NOT_READ: &str = "const CUSTOM_READS_CELLS: bool = false;\n";
        let custom_wgsl = match &custom {
            Some(f) => {
                let own = f.wgsl.contains("const CUSTOM_READS_CELLS");
                let reads = if own { "" } else { NOT_READ };
                let words = f.words_per_quad;
                format!("const CUSTOM_WORDS: u32 = {words}u;\n{reads}{}", f.wgsl)
            }
            None => "const CUSTOM_WORDS: u32 = 1u;\n\
                const CUSTOM_READS_CELLS: bool = false;\n\
                fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput {\n\
                \x20   return place(instance, vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0));\n}\n"
                .to_string(),
        };
        let source: Arc<str> = format!(
            "diagnostic(off, derivative_uniformity);\n{}\n{}\n{}\n{}",
            quasar_render_3d::LIGHTING_WGSL,
            quasar_voxel_mesh::WGSL_FORMATS,
            include_str!("voxel.wgsl"),
            custom_wgsl
        )
        .into();
        let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("quasar voxels"),
            source: ShaderSource::Wgsl((&*source).into()),
        });
        let layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("voxel draw"),
                entries: &[
                    entry(
                        0,
                        BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: true },
                            view_dimension: TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                    ),
                    entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
                    storage(2, true),
                    storage(3, true),
                    entry(
                        5,
                        BindingType::Texture {
                            sample_type: TextureSampleType::Depth,
                            view_dimension: TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                    ),
                    storage(6, true),
                    storage(7, true),
                    storage(8, true),
                    uniform(9),
                    storage(10, true),
                    storage(11, true),
                    entry(21, BindingType::Sampler(SamplerBindingType::Comparison)),
                ],
            });
        let overlay_layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("voxel overlay"),
                entries: &[storage(0, true)],
            });
        let pipeline_layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("voxel draw"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
        let cull_layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("voxel cull"),
                entries: &[
                    storage(100, true),
                    storage(101, true),
                    uniform(102),
                    storage(103, false),
                ],
            });
        let cull_module = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("voxel cull"),
            source: ShaderSource::Wgsl(include_str!("cull.wgsl").into()),
        });
        let cull_pipeline = gpu.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("voxel cull"),
            layout: Some(
                &gpu.device
                    .create_pipeline_layout(&PipelineLayoutDescriptor {
                        label: Some("voxel cull"),
                        bind_group_layouts: &[Some(&cull_layout)],
                        immediate_size: 0,
                    }),
            ),
            module: &cull_module,
            entry_point: Some("cull"),
            compilation_options: Default::default(),
            cache: None,
        });
        // A 2-layer array view is required by the binding type.
        let empty_shadow = gpu
            .device
            .create_texture(&TextureDescriptor {
                label: Some("voxel empty shadow array"),
                size: Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 2,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..Default::default()
            });
        let comparison = gpu.device.create_sampler(&SamplerDescriptor {
            label: Some("voxel shadow comparison"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::LessEqual),
            ..Default::default()
        });
        let features = gpu.device.features();
        let downlevel = gpu.adapter.get_downlevel_capabilities().flags;
        let indirect = config.cull == CullMode::Auto
            && features.contains(Features::INDIRECT_FIRST_INSTANCE)
            && downlevel.contains(DownlevelFlags::INDIRECT_EXECUTION);
        let gpu_cull = indirect && downlevel.contains(DownlevelFlags::COMPUTE_SHADERS);
        let stream = || Stream {
            arena: PagedArena::new(config.page_bytes),
            buffers: Vec::new(),
        };
        let pass_programs = pass_programs::PassPrograms::new(source.clone(), layout.clone());
        Ok(Self {
            config,
            gpu_cull,
            indirect,
            streams: [stream(), stream(), stream(), stream()],
            custom,
            draws: DrawList::new(),
            chunks: FxHashMap::default(),
            grid_slots: Vec::new(),
            grid_index: HashMap::new(),
            grid_regions: HashMap::new(),
            free_grid_slots: Vec::new(),
            instances: instances::Instances::default(),
            frame: 0,
            layout,
            pipeline_layout,
            module,
            source,
            program_modules: HashMap::new(),
            pipelines: HashMap::new(),
            overlay_layout,
            overlay_pipelines: HashMap::new(),
            cull_layout,
            cull_pipeline,
            instance_buffer: None,
            views: Default::default(),
            args: Vec::new(),
            lost: Default::default(),
            cull_records: None,
            cull_args: None,
            cull_planes: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("voxel cull planes"),
                size: CULL_PLANE_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            quad_indices: HashMap::new(),
            most_quads: 0,
            overlay_buffer: None,
            empty_shadow,
            comparison,
            materials,
            depths: HashMap::new(),
            resources_generation: 1,
            retirement: retire::Retirement::default(),
            upload_scratch: Vec::new(),
            staged: config.staged_uploads.then(|| StagingBatch::new(gpu)),
            visible_filters: HashMap::new(),
            draw_version: 0,
            cull_cache: None,
            translucent_keys: std::collections::BTreeSet::new(),
            stale_orders: Vec::new(),
            pass_binder: quasar_frame::ProgramBinder::new(pass_programs.layouts()),
            pass_programs,
            listed: Vec::new(),
            changes: listed::Changes::default(),
            cell_lights: Default::default(),
        })
    }

    /// Whether opaque/cutout draws use GPU culling + multi-draw indirect.
    pub fn uses_gpu_culling(&self) -> bool {
        self.gpu_cull
    }
    pub fn set_materials(&mut self, materials: VoxelMaterials) {
        self.materials = materials;
        self.resources_generation += 1;
    }
    pub fn materials(&self) -> &VoxelMaterials {
        &self.materials
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
    pub fn contains(&self, key: ChunkKey) -> bool {
        self.chunks.contains_key(&key)
    }

    /// What geometry takes of the GPU's memory.
    pub fn geometry_memory(&self) -> GeometryMemory {
        let arenas = self.streams.iter().map(|s| &s.arena);
        GeometryMemory {
            used: self.geometry_bytes(),
            waiting: arenas.map(PagedArena::pending_bytes).sum(),
            held: self.page_count() as u64 * self.config.page_bytes,
        }
    }
    /// Bytes of geometry currently allocated.
    pub fn geometry_bytes(&self) -> u64 {
        self.streams.iter().map(|s| s.arena.used()).sum()
    }
    /// Pages of [`VoxelRendererConfig::page_bytes`] that hold it.
    pub fn page_count(&self) -> usize {
        self.streams.iter().map(|s| s.arena.page_count()).sum()
    }

    /// Bytes per addressable element of a stream.
    fn element_bytes(&self, stream: u8) -> u64 {
        match stream {
            STREAM_CUSTOM => self
                .custom
                .as_ref()
                .map_or(4, |f| u64::from(f.words_per_quad) * 4),
            s => ELEMENT_BYTES[s as usize],
        }
    }

    /// Streams with a pipeline: the custom stream replaces packed and model.
    fn streams_in_use(&self) -> &'static [u8] {
        if self.custom.is_some() {
            &[STREAM_CUSTOM, STREAM_SMOOTH]
        } else {
            &[STREAM_PACKED, STREAM_MODEL, STREAM_SMOOTH]
        }
    }
}
