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
mod colored;
mod encoded;
pub mod far;
pub mod hybrid;
mod materials;
mod pass;

pub use batch::QuadIndices;
pub use cell_light::LightReach;
pub use colored::colored_light_format;
pub use encoded::{EncodedLayer, FaceGroup};
pub use far::{FarStats, FarTerrain};
pub use hybrid::{HybridCommands, HybridFrame, Stage};
pub use materials::{MaterialDef, MaterialFilter, VoxelMaterials};
pub use pass::{
    DrawStep, LayerVariant, PassTarget, ProgramSource, SharedSource, VoxelGeometryPass,
    VoxelProgram,
};

use batch::{ARGS_BYTES, Recorder, Runs, draw_args};
use quasar_frame::{
    Gpu, GraphicsResult, RenderTarget, bind_entries, error, texture_2d, validation_scope as checked,
};
use quasar_math::{DMat4, DVec3, Frustum, IVec3, Mat4, Vec3, Vec4};
use quasar_render_3d::{
    ColorSpace, Light, Lighting, LightingOptions, LitCamera3D, ShadingModel, ShadowBinding,
    ToonSettings,
};
use quasar_voxel::{Face as VoxelFace, FxHashMap, GridId, GridTransform, Layer};
use quasar_voxel_mesh::{
    MeshBuffers, ModelVertex, PackedQuad, PackedSmoothVertex, PlaneSorter, Quad, SortKey,
};
use quasar_voxel_view::{DrawKey, DrawList, DrawRecord, PageAllocation, PagedArena};
use std::collections::{BTreeMap, HashMap};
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

/// How opaque/cutout draws are culled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CullMode {
    /// GPU culling with multi-draw indirect when supported, else CPU.
    #[default]
    Auto,
    /// Always CPU frustum culling and direct draws, one call each.
    Cpu,
}

/// Renderer limits.
#[derive(Clone, Copy, Debug)]
pub struct VoxelRendererConfig {
    /// Bytes per geometry page (one buffer each; a chunk must fit one page).
    pub page_bytes: u64,
    pub max_lights: usize,
    pub cull: CullMode,
    /// Upload opaque and cutout quads in face-direction groups (see
    /// [`VoxelPassOptions::face_groups`]): up to seven draw records per
    /// layer and stream instead of one, so passes can skip the groups that
    /// cannot face the camera. Pays off when vertex work dominates (many
    /// quads per chunk); costs more draws (the GPU-culled path issues one
    /// indirect draw per record). Default `false`.
    /// [`VoxelRenderer::upload_encoded`] always keeps the game's groups.
    pub face_groups: bool,
}

impl Default for VoxelRendererConfig {
    fn default() -> Self {
        Self {
            page_bytes: 32 << 20,
            max_lights: 64,
            cull: CullMode::Auto,
            face_groups: false,
        }
    }
}

/// A game-defined vertex format for quads (see the crate docs).
///
/// With one set, every quad (packed or model) goes into one custom stream:
/// `encode` writes exactly `words_per_quad` words per quad, and `wgsl`
/// defines how the vertex shader reads them:
///
/// ```wgsl
/// fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput
/// ```
///
/// The quad's words start at `geometry[quad * CUSTOM_WORDS]`; `corner` is
/// `0..4` in the quad's own order (triangles `0 1 2` and `0 2 3`). Build the
/// output with `place(instance, local_position, normal)`, then fill `uv`,
/// `material0`/`material1`, `ao`, `light` and `tint`. Extra data for a
/// fragment program ([`VoxelPrograms`]) goes in `custom` (interpolated) and
/// `custom_flat` (flat); both default to zero. Light per cell
/// ([`VoxelRenderer::set_chunk_light`]) goes into `light` afterwards, unless
/// the WGSL has `const CUSTOM_READS_CELLS: bool = true;` and the function
/// calls `cell_light` itself. Smooth (surface-net)
/// geometry keeps its built-in format.
#[derive(Clone)]
pub struct VoxelVertexFormat {
    /// 32-bit words written per quad (at least 1).
    pub words_per_quad: u32,
    /// WGSL defining `custom_vertex`; may add helper functions.
    pub wgsl: String,
    /// Appends `words_per_quad` words for one quad.
    #[allow(clippy::type_complexity)]
    pub encode: std::sync::Arc<dyn Fn(&Quad, &mut Vec<u32>) + Send + Sync>,
}

impl VoxelVertexFormat {
    pub fn new(
        words_per_quad: u32,
        wgsl: impl Into<String>,
        encode: impl Fn(&Quad, &mut Vec<u32>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            words_per_quad,
            wgsl: wgsl.into(),
            encode: std::sync::Arc::new(encode),
        }
    }
}

impl std::fmt::Debug for VoxelVertexFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxelVertexFormat")
            .field("words_per_quad", &self.words_per_quad)
            .finish_non_exhaustive()
    }
}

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

/// Voxel shading controls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoxelShading {
    /// Darkening at fully occluded vertices (0..=1).
    pub ao_strength: f32,
    /// Multiply by baked voxel light (block and sky levels in meshes).
    pub voxel_light: bool,
    /// Sky light multiplier (time of day).
    pub sky_brightness: f32,
    /// Brightness at light level 0.
    pub min_light: f32,
    /// Response to scene lights (unlit ignores them; ambient comes from `Lighting`).
    pub model: ShadingModel,
    pub specular: [f32; 3],
    pub shininess: f32,
    /// Distance, height and scattering fog (shared with meshes).
    pub fog: Option<Fog>,
    /// Bands for [`ShadingModel::Toon`].
    pub toon: ToonSettings,
}

impl Default for VoxelShading {
    fn default() -> Self {
        Self {
            ao_strength: 0.45,
            voxel_light: false,
            sky_brightness: 1.0,
            min_light: 0.06,
            model: ShadingModel::Diffuse,
            specular: [0.0; 3],
            shininess: 16.0,
            fog: None,
            toon: ToonSettings::default(),
        }
    }
}

/// How one grid looks, where that differs from the [`VoxelShading`] of the
/// pass it is drawn in ([`VoxelRenderer::set_grid_look`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLook {
    /// See [`VoxelShading::ao_strength`].
    pub ao_strength: f32,
    /// See [`VoxelShading::sky_brightness`].
    pub sky_brightness: f32,
    /// See [`VoxelShading::min_light`].
    pub min_light: f32,
    /// Whether it is in [`VoxelRenderer::prepare_depth`].
    pub casts_shadows: bool,
    /// Whether the pass's shadows fall on it.
    pub receives_shadows: bool,
}

impl Default for GridLook {
    /// That of [`VoxelShading::default`], with shadows.
    fn default() -> Self {
        let VoxelShading {
            ao_strength,
            sky_brightness,
            min_light,
            ..
        } = VoxelShading::default();
        Self {
            ao_strength,
            sky_brightness,
            min_light,
            casts_shadows: true,
            receives_shadows: true,
        }
    }
}

impl GridLook {
    /// `GridData::look` in voxel.wgsl; all zero without one.
    fn packed(look: Option<Self>) -> [f32; 4] {
        look.map_or([0.0; 4], |l| {
            let kind = if l.receives_shadows { 1.0 } else { 2.0 };
            [l.ao_strength, l.sky_brightness, l.min_light, kind]
        })
    }
}

/// An outline box (voxel space of `grid`), e.g. the picked block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayBox {
    pub grid: GridId,
    pub min: DVec3,
    pub max: DVec3,
    /// Linear RGBA.
    pub color: [f32; 4],
}

/// Pass controls.
#[derive(Clone, Debug)]
pub struct VoxelPassOptions {
    pub clear_color: Option<[f32; 4]>,
    pub clear_depth: bool,
    pub opaque: bool,
    pub cutout: bool,
    pub translucent: bool,
    /// With `translucent`: only the translucent geometry of these chunks,
    /// in this order (skipping what is out of view), instead of all of it
    /// far to near. For a game that sorts chunks together with see-through
    /// things of its own, drawing a few at a time: see
    /// [`VoxelRenderer::translucent_chunks`].
    pub translucent_order: Option<Vec<ChunkKey>>,
    pub overlays: Vec<OverlayBox>,
    /// A normal G-buffer ([`GBUFFER_FORMAT`], frame-sized) written beside
    /// colour by opaque and cutout geometry: the world-space normal in
    /// `rgb` and 1 in `a`. Cleared to zero when colour is cleared;
    /// translucent geometry and overlays leave it unchanged.
    pub gbuffer: Option<TextureView>,
    /// A shader pack's programs for the voxel layers, writing its own
    /// G-buffers (see [`VoxelPrograms`]). Not together with `gbuffer`.
    pub programs: Option<VoxelPrograms>,
    /// Skip face-direction groups that cannot face the camera (default
    /// `true`): per chunk, a group of `+X` faces is drawn only while the
    /// camera is beyond the group's lowest `x`, and so on; quads facing any
    /// other way are always drawn. Applies to layers whose back faces are
    /// culled anyway (opaque; not the double-sided cutout layer), so it
    /// never changes a pixel, only skips vertex work earlier.
    pub face_groups: bool,
}

/// A shader pack's fragment programs for the voxel layers and the
/// attachments they write (from `quasar-render-graph`'s
/// `DataPipeline::geometry_program` for `terrain_solid`, `terrain_cutout`
/// and `terrain_translucent`).
///
/// # Program contract
///
/// A program is WGSL appended to the voxel shader. It defines
///
/// ```wgsl
/// @fragment
/// fn fs_program(in: VertexOutput, @builtin(front_facing) front: bool) -> MyOutput
/// ```
///
/// where `MyOutput` has the colour at `@location(0)` and one
/// `@location(i)` per entry of [`outputs`](Self::outputs) in order (layers
/// without a program leave the extra attachments unchanged). It receives
/// the renderer's interpolated vertex (`VertexOutput`): `uv` (material
/// texture coordinates), `normal` (world space), `position` (camera
/// relative), `material0`/`material1` and `blend` (material record
/// indices and blend weight), `ao` (ambient occlusion, 0..1), `light`
/// (block and sky light, 0..1), `tint`, `local` (voxel-space position)
/// and `smooth_surface` (1 for smooth meshes). It may call the renderer's
/// own functions: `shade(in, front)` (the built-in lit colour),
/// `surface_light(in, normal)` (the red, green, blue and sky light on this
/// spot, 0..1, before any brightness curve),
/// `sample_material(material, uv)`, `triplanar(material, local, normal)`
/// and `emission(...)`, and read `frame` (view-projection, shading, fog)
/// and `materials`.
///
/// Light is the same thing in every chunk, whether it was baked into the
/// geometry or [set for its cells](VoxelRenderer::set_chunk_light).
/// `surface_light` is the one to use: it is right for the spot being drawn
/// on merged faces too, has the color of block light, and counts the light
/// and shade of other grids there, such as ships
/// ([`VoxelRenderer::set_light_reaches`]). `in.light` is what the grid itself
/// has at the vertices. The `LAYER` override is 0 (solid), 1 (cutout) or 2
/// (translucent, alpha blended).
#[derive(Clone, Debug, Default)]
pub struct VoxelPrograms {
    /// WGSL for the solid, cutout and translucent layers; `None` keeps the
    /// built-in shading for that layer.
    pub layers: [Option<String>; 3],
    /// Attachments after the colour, in `@location` order from 1 (at most
    /// 7). Cleared to zero when colour is cleared.
    pub outputs: Vec<(TextureView, TextureFormat)>,
}

impl Default for VoxelPassOptions {
    fn default() -> Self {
        Self {
            clear_color: Some([0.0, 0.0, 0.0, 1.0]),
            clear_depth: true,
            opaque: true,
            cutout: true,
            translucent: true,
            translucent_order: None,
            overlays: Vec::new(),
            gbuffer: None,
            programs: None,
            face_groups: true,
        }
    }
}

impl VoxelPassOptions {
    /// Keep existing colour and depth (draw after other passes).
    pub fn load() -> Self {
        Self {
            clear_color: None,
            clear_depth: false,
            ..Self::default()
        }
    }
}

/// Counts from one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoxelStats {
    /// Draw records submitted (before GPU culling).
    pub records: usize,
    /// Records rejected on the CPU.
    pub cpu_culled: usize,
    pub triangles: usize,
    /// Multi-draw calls, of the GPU-culled path and of
    /// [`batched_draws`](Self::batched_draws).
    pub indirect_batches: usize,
    /// Draws issued with a call of their own.
    pub direct_draws: usize,
    /// Draws the CPU ordered that share multi-draw calls with their
    /// neighbours. Those passes draw this many plus
    /// [`direct_draws`](Self::direct_draws).
    pub batched_draws: usize,
    /// Draws taken over from the last pass with the same label, order or
    /// sequence, programs and chunks
    /// ([`VoxelGeometryPass::sequence`]): they cost next to no CPU time.
    pub reused_draws: usize,
    pub resorted_chunks: usize,
    /// Records skipped by a [`VoxelRenderer::set_visible_chunks`] filter.
    pub occlusion_culled: usize,
    /// Face-direction groups skipped on the CPU because none of their
    /// faces can face the camera ([`VoxelPassOptions::face_groups`]); the
    /// GPU-culled path skips them in its cull pass instead.
    pub facing_culled: usize,
}

/// Commands to submit in order with the caller's other passes. They also
/// carry the uploads of what changed since the last pass, so don't drop them
/// without submitting them.
pub struct PreparedVoxels {
    pub commands: CommandBuffer,
    pub stats: VoxelStats,
    /// Frame number; pass it to [`VoxelRenderer::retire`] once complete.
    pub submission: u64,
}

/// Geometry counts from one upload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UploadStats {
    pub packed_quads: usize,
    pub model_quads: usize,
    pub smooth_triangles: usize,
    /// Quads in the game's [`VoxelVertexFormat`].
    pub custom_quads: usize,
    pub bytes: usize,
}

struct Stream {
    arena: PagedArena,
    buffers: Vec<Buffer>,
}

struct Translucent {
    stream: u8,
    variant: u8,
    /// Sort data per quad (empty when the order is fixed).
    keys: Vec<SortKey>,
    /// The quads' words in upload order (one element each).
    words: Vec<u32>,
    sorter: PlaneSorter,
    order: Vec<u32>,
    allocation: PageAllocation,
    /// Order set by the game ([`VoxelRenderer::set_translucent_order`]):
    /// not re-sorted.
    fixed: bool,
    /// `order` has yet to go to the GPU.
    stale: bool,
}

struct ChunkData {
    placement: ChunkPlacement,
    /// The placement's origin, counted from the middle of its region.
    corner: Vec3,
    instance: u32,
    allocations: Vec<(u8, PageAllocation)>,
    /// Copies of the chunk's records in the draw list, so that passes in
    /// the game's order find them with one lookup.
    /// Sorted by [`listed_order`].
    records: Vec<DrawRecord>,
    /// The runs of `records` with one layer and variant.
    classes: Vec<Class>,
    translucent: Vec<Translucent>,
}

/// The records of one layer and variant in [`ChunkData::records`].
#[derive(Clone, Copy)]
struct Class {
    code: u32,
    first: u32,
    count: u32,
}

/// A layer and variant as one number, in the order of both.
fn class_code(layer: Layer, variant: u8) -> u32 {
    let layer = match layer {
        Layer::Opaque => 0,
        Layer::Cutout => 1,
        Layer::Translucent => 2,
        Layer::Custom(own) => 3 + u32::from(own),
    };
    layer << 8 | u32::from(variant)
}

/// The order of a chunk's records: a layer's variants stay together, and
/// quads that face any way come after those that face one.
fn listed_order(r: &DrawRecord) -> (Layer, u8, u8, usize) {
    let k = &r.key;
    let facing = encoded::group_index(k.facing);
    (k.layer, k.variant, k.stream, facing)
}

/// Formats of the attachments after the colour.
type Extras = [Option<TextureFormat>; 7];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum PassKind {
    Color {
        format: TextureFormat,
        layer: u8,
        gbuffer: bool,
        /// A pack program (hash of its source) for this layer.
        program: Option<u64>,
        extras: Extras,
    },
    Depth,
}

/// Voxels along a region's edge. Geometry is stored in numbers counted from
/// its region's middle, so that `f32` stays exact any distance from a grid's
/// first voxel. A power of two, so that repeating textures go on across the
/// border, and so large that most worlds have one region.
const REGION: i32 = 1 << 14;

/// The region a voxel is in.
fn region_of(voxel: IVec3) -> IVec3 {
    let index = |v: i32| (i64::from(v) + i64::from(REGION / 2)).div_euclid(i64::from(REGION));
    IVec3::from_array(voxel.to_array().map(|v| index(v) as i32))
}

/// The voxel a region's numbers count from.
fn region_base(region: IVec3) -> DVec3 {
    region.as_dvec3() * f64::from(REGION)
}

/// One region of a placed grid.
#[derive(Clone, Copy)]
struct GridSlot {
    grid: GridId,
    region: IVec3,
    transform: GridTransform,
    cell: f64,
    look: Option<GridLook>,
    chunks: u32,
}

impl GridSlot {
    /// From the region's numbers to the world, relative to `camera`.
    fn camera_relative(&self, camera: DVec3) -> Mat4 {
        let GridTransform { position, rotation } = self.transform;
        let base = rotation * (region_base(self.region) * self.cell);
        GridTransform::new(position + base, rotation).camera_relative(self.cell, camera)
    }
}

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
    instances: Vec<[u32; 8]>,
    free_instances: Vec<u32>,
    instances_dirty: bool,
    frame: u64,
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    module: ShaderModule,
    /// The module's source, for pack programs appended to it.
    source: String,
    program_modules: HashMap<u64, ShaderModule>,
    pipelines: HashMap<(u8, PassKind), RenderPipeline>,
    overlay_layout: BindGroupLayout,
    overlay_pipelines: HashMap<(TextureFormat, Extras), RenderPipeline>,
    cull_layout: BindGroupLayout,
    cull_pipeline: ComputePipeline,
    instance_buffer: Option<Buffer>,
    grid_buffer: Option<Buffer>,
    lights_buffer: Option<Buffer>,
    shadow_buffer: Option<Buffer>,
    frame_buffer: Buffer,
    cull_records: Option<Buffer>,
    cull_args: Option<Buffer>,
    cull_planes: Buffer,
    /// Arguments of the batched draws of the pass being recorded.
    run_args: Option<Buffer>,
    /// Per pattern in use: its indices for this many quads.
    quad_indices: HashMap<QuadIndices, (Buffer, u32)>,
    /// Quads of the largest draw uploaded so far.
    most_quads: u32,
    overlay_buffer: Option<Buffer>,
    empty_shadow: TextureView,
    comparison: Sampler,
    materials: VoxelMaterials,
    groups: HashMap<(u8, u32, Option<TextureView>), BindGroup>,
    depths: HashMap<TextureView, Texture>,
    resources_generation: u64,
    groups_generation: u64,
    completions: std::collections::VecDeque<(u64, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    upload_scratch: Vec<u8>,
    visible_filters: HashMap<GridId, std::collections::HashSet<IVec3>>,
    /// Bumped whenever draw records or visibility filters change.
    draw_version: u64,
    cull_cache: Option<CullCache>,
    cull_group: Option<(u64, BindGroup)>,
    /// Chunks with translucent layers (re-sorted per frame).
    translucent_keys: std::collections::BTreeSet<ChunkKey>,
    /// Chunks with a [stale](Translucent::stale) order, and those whose order
    /// the pass being prepared uploads.
    stale_orders: Vec<ChunkKey>,
    sent_orders: Vec<ChunkKey>,
    pass_modules: HashMap<u64, pass::ProgramModules>,
    pass_pipelines: HashMap<pass::ProgramPipelineKey, RenderPipeline>,
    /// The draws of the last passes in the game's order.
    listed: Vec<pass::Listed>,
    cell_lights: cell_light::CellLights,
}

/// Draw inputs of all layers, reused while geometry and filters are unchanged.
#[derive(Default)]
struct CullCache {
    version: u64,
    /// Per layer.
    records: [usize; 3],
    occlusion_culled: [usize; 3],
    /// (layer, stream, page, byte offset, count, triangles)
    indirect: Vec<(u8, u8, u32, u64, u32, usize)>,
    /// Records culled on the CPU each frame: (layer, record).
    cpu: Vec<(u8, DrawRecord)>,
    cull_count: u32,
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

fn f32_bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
}

/// Whether any face of a face-direction group can face a camera at the
/// origin of camera-relative space (`model`: the record's grid to camera
/// relative). Records facing any way always can.
fn faces_origin(model: &Mat4, r: &DrawRecord) -> bool {
    let Some(face) = r.key.facing else {
        return true;
    };
    let axis = model.col(face.axis()).truncate();
    let (normal, corner) = if face.is_positive() {
        (axis, r.min)
    } else {
        (-axis, r.max)
    };
    normal.dot(-model.transform_point3(corner)) > 0.0
}

/// Face-group code in a GPU cull record: 0 for any direction, else the
/// face index plus one.
fn facing_code(facing: Option<VoxelFace>) -> u32 {
    facing.map_or(0, |f| f.index() as u32 + 1)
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
        let source = format!(
            "diagnostic(off, derivative_uniformity);\n{}\n{}\n{}\n{}",
            quasar_render_3d::LIGHTING_WGSL,
            quasar_voxel_mesh::WGSL_FORMATS,
            include_str!("voxel.wgsl"),
            custom_wgsl
        );
        let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("quasar voxels"),
            source: ShaderSource::Wgsl(source.clone().into()),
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
        let cull_pipeline = gpu
            .device
            .create_compute_pipeline(&ComputePipelineDescriptor {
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
            instances: Vec::new(),
            free_instances: Vec::new(),
            instances_dirty: true,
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
            grid_buffer: None,
            lights_buffer: None,
            shadow_buffer: None,
            frame_buffer: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("voxel frame"),
                size: FRAME_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            cull_records: None,
            cull_args: None,
            cull_planes: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("voxel cull planes"),
                size: 112,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            run_args: None,
            quad_indices: HashMap::new(),
            most_quads: 0,
            overlay_buffer: None,
            empty_shadow,
            comparison,
            materials,
            groups: HashMap::new(),
            depths: HashMap::new(),
            resources_generation: 1,
            groups_generation: 0,
            completions: std::collections::VecDeque::new(),
            upload_scratch: Vec::new(),
            visible_filters: HashMap::new(),
            draw_version: 0,
            cull_cache: None,
            cull_group: None,
            translucent_keys: std::collections::BTreeSet::new(),
            stale_orders: Vec::new(),
            sent_orders: Vec::new(),
            pass_modules: HashMap::new(),
            pass_pipelines: HashMap::new(),
            listed: Vec::new(),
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
    /// Places (or moves) a grid. This costs the same however many there are.
    pub fn set_grid(&mut self, grid: GridId, transform: GridTransform, cell_size: f64) {
        if !self.grid_regions.contains_key(&grid) {
            self.add_slot(GridSlot {
                grid,
                region: IVec3::ZERO,
                transform,
                cell: cell_size,
                look: None,
                chunks: 0,
            });
            return;
        }
        self.each_region(grid, |slot| {
            (slot.transform, slot.cell) = (transform, cell_size);
        });
    }

    /// Gives a placed grid its own look, or that of the pass again with
    /// `None`. So grids that look different still share a renderer.
    pub fn set_grid_look(&mut self, grid: GridId, look: Option<GridLook>) {
        self.each_region(grid, |slot| slot.look = look);
    }

    fn each_region(&mut self, grid: GridId, mut change: impl FnMut(&mut GridSlot)) {
        for &at in self.grid_regions.get(&grid).into_iter().flatten() {
            if let Some(slot) = &mut self.grid_slots[at as usize] {
                change(slot);
            }
        }
    }

    fn add_slot(&mut self, slot: GridSlot) -> u32 {
        let name = (slot.grid, slot.region.to_array());
        let at = self.free_grid_slots.pop().unwrap_or_else(|| {
            self.grid_slots.push(None);
            (self.grid_slots.len() - 1) as u32
        });
        self.grid_slots[at as usize] = Some(slot);
        self.grid_index.insert(name, at);
        self.grid_regions.entry(slot.grid).or_default().push(at);
        at
    }

    /// The slot for geometry of `grid` in `region`, if the grid is placed.
    fn slot_for(&mut self, grid: GridId, region: IVec3) -> Option<u32> {
        if let Some(&slot) = self.grid_index.get(&(grid, region.to_array())) {
            return Some(slot);
        }
        let first = *self.grid_index.get(&(grid, [0; 3]))?;
        let first = self.grid_slots[first as usize]?;
        Some(self.add_slot(GridSlot {
            region,
            chunks: 0,
            ..first
        }))
    }

    /// Removes a grid and all its geometry.
    pub fn remove_grid(&mut self, grid: GridId) {
        let mut keys: Vec<ChunkKey> = self
            .chunks
            .keys()
            .filter(|k| k.grid == grid)
            .copied()
            .collect();
        // The order decides which instance slots are reused first.
        keys.sort_unstable();
        for key in keys {
            self.remove(key);
        }
        self.clear_grid_light(grid);
        for at in self.grid_regions.remove(&grid).into_iter().flatten() {
            if let Some(slot) = self.grid_slots[at as usize].take() {
                self.grid_index.remove(&(grid, slot.region.to_array()));
                self.free_grid_slots.push(at);
            }
        }
        self.visible_filters.remove(&grid);
    }
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
    pub fn contains(&self, key: ChunkKey) -> bool {
        self.chunks.contains_key(&key)
    }
    /// The chunks with translucent geometry and the box around it, in its
    /// grid's voxel space, in a stable order.
    pub fn translucent_chunks(&self) -> impl Iterator<Item = (ChunkKey, [DVec3; 2])> {
        self.translucent_keys.iter().filter_map(|key| {
            let data = self.chunks.get(key)?;
            let base = region_base(region_of(data.placement.origin));
            let boxes = data
                .records
                .iter()
                .filter(|r| r.key.layer == Layer::Translucent)
                .map(|r| [r.min, r.max]);
            let around = boxes.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])?;
            Some((*key, around.map(|corner| base + corner.as_dvec3())))
        })
    }
    /// Restricts colour passes for `grid` to `chunks` (for example the
    /// result of a `quasar_voxel_view::VisibilityGraph` traversal), or draws
    /// every chunk again with `None`. Only [`prepare`](Self::prepare) looks at
    /// it: shadow passes, the game's own [`prepare_pass`](Self::prepare_pass)
    /// and chunks listed in [`VoxelPassOptions::translucent_order`] are drawn
    /// without the filter.
    pub fn set_visible_chunks(&mut self, grid: GridId, chunks: Option<&[IVec3]>) {
        match chunks {
            Some(chunks) => {
                let set = self.visible_filters.entry(grid).or_default();
                if set.len() == chunks.len() && chunks.iter().all(|c| set.contains(c)) {
                    return;
                }
                set.clear();
                set.extend(chunks.iter().copied());
            }
            None => {
                if self.visible_filters.remove(&grid).is_none() {
                    return;
                }
            }
        }
        self.draw_version += 1;
    }

    /// Bytes of geometry currently allocated.
    pub fn geometry_bytes(&self) -> u64 {
        self.streams.iter().map(|s| s.arena.used()).sum()
    }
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

    fn encode_custom(format: &VoxelVertexFormat, quad: &Quad, words: &mut Vec<u32>) {
        let start = words.len();
        (format.encode)(quad, words);
        assert_eq!(
            words.len() - start,
            format.words_per_quad as usize,
            "VoxelVertexFormat::encode wrote the wrong number of words"
        );
    }

    fn allocate(&mut self, gpu: &Gpu, stream: u8, bytes: &[u8]) -> GraphicsResult<PageAllocation> {
        let element = self.element_bytes(stream);
        let s = &mut self.streams[stream as usize];
        let (allocation, new_page) = s
            .arena
            // Ranges are addressed by element index, so they must start on an
            // element boundary (12, 80 and 16 bytes are all 4-byte multiples,
            // as buffer writes require).
            .allocate(bytes.len() as u64, element)
            .ok_or_else(|| error("voxel geometry larger than a page"))?;
        if new_page {
            let mut usage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
            if stream == STREAM_SMOOTH {
                usage |= BufferUsages::INDEX;
            }
            s.buffers.push(gpu.device.create_buffer(&BufferDescriptor {
                label: Some("voxel geometry page"),
                size: self.config.page_bytes,
                usage,
                mapped_at_creation: false,
            }));
        }
        gpu.queue.write_buffer(
            &s.buffers[allocation.page as usize],
            allocation.range.offset,
            bytes,
        );
        Ok(allocation)
    }

    fn bounds(points: impl Iterator<Item = Vec3>) -> (Vec3, Vec3) {
        points.fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), p| (lo.min(p), hi.max(p)),
        )
    }

    /// Starts (replacing) a chunk: frees its old geometry and takes an
    /// instance slot for its placement.
    fn begin_chunk(
        &mut self,
        key: ChunkKey,
        placement: ChunkPlacement,
    ) -> GraphicsResult<ChunkData> {
        if !(placement.scale > 0.0 && placement.scale.is_finite()) {
            return Err(error("chunk placement scale must be positive"));
        }
        self.remove_geometry(key);
        let region = region_of(placement.origin);
        let Some(grid_slot) = self.slot_for(key.grid, region) else {
            return Err(error(
                "voxel upload for an unknown grid; call set_grid first",
            ));
        };
        if let Some(slot) = &mut self.grid_slots[grid_slot as usize] {
            slot.chunks += 1;
        }
        let instance = match self.free_instances.pop() {
            Some(slot) => slot,
            None => {
                self.instances.push([0; 8]);
                (self.instances.len() - 1) as u32
            }
        };
        let corner = (placement.origin.as_dvec3() - region_base(region)).as_vec3();
        let [light, light_edge] = self.cell_lights.instance(key);
        let origin = corner;
        self.instances[instance as usize] = [
            origin.x.to_bits(),
            origin.y.to_bits(),
            origin.z.to_bits(),
            placement.scale.to_bits(),
            grid_slot,
            0,
            light,
            light_edge,
        ];
        self.instances_dirty = true;
        Ok(ChunkData {
            placement,
            corner,
            instance,
            allocations: Vec::new(),
            records: Vec::new(),
            classes: Vec::new(),
            translucent: Vec::new(),
        })
    }

    fn finish_chunk(&mut self, key: ChunkKey, mut data: ChunkData) {
        self.draw_version += 1;
        data.records.sort_unstable_by_key(listed_order);
        for (first, r) in (0..).zip(&data.records) {
            let code = class_code(r.key.layer, r.key.variant);
            match data.classes.last_mut() {
                Some(class) if class.code == code => class.count += 1,
                _ => data.classes.push(Class {
                    code,
                    first,
                    count: 1,
                }),
            }
        }
        if !data.translucent.is_empty() {
            self.translucent_keys.insert(key);
        }
        self.chunks.insert(key, data);
    }

    /// Records one draw per non-empty group of an allocation whose
    /// elements are laid out group after group. Bounds are chunk-local;
    /// records hold them in grid voxel units.
    #[allow(clippy::too_many_arguments)]
    fn insert_groups(
        &mut self,
        key: ChunkKey,
        (layer, variant): (Layer, u8),
        stream: u8,
        allocation: &PageAllocation,
        groups: impl IntoIterator<Item = (Option<VoxelFace>, u32, Vec3, Vec3)>,
        data: &mut ChunkData,
    ) {
        let origin = data.corner;
        let scale = data.placement.scale;
        let mut first = (allocation.range.offset / self.element_bytes(stream)) as u32;
        for (facing, count, min, max) in groups {
            if count == 0 {
                continue;
            }
            let k = DrawKey {
                grid: key.grid,
                chunk: key.chunk,
                level: key.level,
                layer,
                variant,
                stream,
                facing,
            };
            let record = DrawRecord {
                key: k,
                page: allocation.page,
                first,
                count,
                base_vertex: 0,
                min: origin + min * scale,
                max: origin + max * scale,
                instance: data.instance,
            };
            self.draws.insert(record);
            data.records.push(record);
            self.most_quads = self.most_quads.max(count);
            first += count;
        }
    }

    /// Copies one encoded custom-format layer into the custom stream.
    fn insert_encoded(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        encoded: &EncodedLayer,
        data: &mut ChunkData,
        bytes: &mut Vec<u8>,
        stats: &mut UploadStats,
    ) -> GraphicsResult<()> {
        let per = self
            .custom
            .as_ref()
            .map_or(1, |f| f.words_per_quad as usize);
        if data.records.iter().any(|DrawRecord { key: k, .. }| {
            k.stream == STREAM_CUSTOM && k.layer == encoded.layer && k.variant == encoded.variant
        }) {
            return Err(error(format!(
                "two encoded {:?} layers of variant {} in one chunk",
                encoded.layer, encoded.variant
            )));
        }
        let quads = encoded.quad_count() as usize;
        if encoded.words.len() != quads * per {
            return Err(error(format!(
                "encoded {:?} layer: {} words for {quads} quads of {per} words",
                encoded.layer,
                encoded.words.len()
            )));
        }
        let mut seen = [false; encoded::GROUPS];
        for group in &encoded.groups {
            let index = encoded::group_index(group.facing);
            if group.quads > 0 && std::mem::replace(&mut seen[index], true) {
                return Err(error(format!(
                    "encoded {:?} layer: two groups facing {:?}",
                    encoded.layer, group.facing
                )));
            }
        }
        let translucent = encoded.layer == Layer::Translucent;
        if translucent && !encoded.sort_keys.is_empty() && encoded.sort_keys.len() != quads {
            return Err(error(
                "encoded translucent layer: give one sort key per quad, or none",
            ));
        }
        if quads == 0 {
            return Ok(());
        }
        bytes.clear();
        bytes.extend(encoded.words.iter().flat_map(|w| w.to_ne_bytes()));
        let allocation = self.allocate(gpu, STREAM_CUSTOM, bytes)?;
        if translucent {
            // One range: the order inside it is the draw order.
            let (min, max) = encoded.groups.iter().filter(|g| g.quads > 0).fold(
                (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                |(lo, hi), g| (lo.min(g.min), hi.max(g.max)),
            );
            self.insert_groups(
                key,
                (encoded.layer, encoded.variant),
                STREAM_CUSTOM,
                &allocation,
                [(None, quads as u32, min, max)],
                data,
            );
            let fixed = encoded.sort_keys.is_empty();
            data.translucent.push(Translucent {
                stream: STREAM_CUSTOM,
                variant: encoded.variant,
                keys: encoded.sort_keys.clone(),
                words: encoded.words.clone(),
                sorter: PlaneSorter::default(),
                order: if fixed {
                    (0..quads as u32).collect()
                } else {
                    Vec::new()
                },
                allocation,
                fixed,
                stale: false,
            });
        } else {
            self.insert_groups(
                key,
                (encoded.layer, encoded.variant),
                STREAM_CUSTOM,
                &allocation,
                encoded
                    .groups
                    .iter()
                    .map(|g| (g.facing, g.quads, g.min, g.max)),
                data,
            );
        }
        data.allocations.push((STREAM_CUSTOM, allocation));
        stats.custom_quads += quads;
        stats.bytes += bytes.len();
        Ok(())
    }

    /// Uploads (replacing) a chunk's geometry. With
    /// [`VoxelRendererConfig::face_groups`] opaque and cutout quads are
    /// grouped by face direction ([`Quad::facing`]) so passes can skip the
    /// groups that cannot face the camera; translucent layers keep their
    /// sort data for re-sorting. With a [`VoxelVertexFormat`] the quads are
    /// encoded here, on the calling thread: a game that encodes on its
    /// meshing workers uses [`Self::upload_encoded`]. Returns what was
    /// uploaded.
    pub fn upload(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        placement: ChunkPlacement,
        mesh: &MeshBuffers,
    ) -> GraphicsResult<UploadStats> {
        let mut data = self.begin_chunk(key, placement)?;
        let mut stats = UploadStats::default();
        // The staging bytes are reused.
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        let result = self.upload_layers(gpu, key, mesh, &mut data, &mut bytes, &mut stats);
        self.upload_scratch = bytes;
        self.finish_chunk(key, data);
        result.map(|()| stats)
    }

    fn upload_layers(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        mesh: &MeshBuffers,
        data: &mut ChunkData,
        bytes: &mut Vec<u8>,
        stats: &mut UploadStats,
    ) -> GraphicsResult<()> {
        for (layer, buffers) in &mesh.layers {
            let translucent = *layer == Layer::Translucent;
            if let Some(format) = self.custom.clone() {
                if !buffers.quads.is_empty() {
                    let mut encoded = format.encode_layer(*layer, &buffers.quads);
                    if !self.config.face_groups {
                        encoded.merge_groups();
                    }
                    self.insert_encoded(gpu, key, &encoded, data, bytes, stats)?;
                }
            } else if !buffers.quads.is_empty() {
                let buckets =
                    encoded::face_buckets(&buffers.quads, !translucent && self.config.face_groups);
                // Packed quads (opaque and cutout quads that fit the compact
                // format), group by group; the rest are model quads.
                bytes.clear();
                let mut packed: Vec<(Option<VoxelFace>, u32, Vec3, Vec3)> = Vec::new();
                let mut model: [Vec<&Quad>; encoded::GROUPS] = Default::default();
                for (index, bucket) in buckets.iter().enumerate() {
                    let mut count = 0;
                    let mut bounds = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                    for quad in bucket {
                        match (!translucent).then(|| PackedQuad::encode(quad)) {
                            Some(Ok(p)) => {
                                bytes.extend(p.0.iter().flat_map(|w| w.to_ne_bytes()));
                                count += 1;
                                bounds = Self::bounds_with(bounds, quad);
                            }
                            _ => model[index].push(quad),
                        }
                    }
                    packed.push((encoded::group_facing(index), count, bounds.0, bounds.1));
                }
                let packed_count: u32 = packed.iter().map(|g| g.1).sum();
                if packed_count > 0 {
                    let allocation = self.allocate(gpu, STREAM_PACKED, bytes)?;
                    self.insert_groups(key, (*layer, 0), STREAM_PACKED, &allocation, packed, data);
                    data.allocations.push((STREAM_PACKED, allocation));
                    stats.packed_quads += packed_count as usize;
                    stats.bytes += bytes.len();
                }
                let model_count: usize = model.iter().map(Vec::len).sum();
                if model_count > 0 {
                    let mut words: Vec<u32> = Vec::with_capacity(model_count * 20);
                    let mut groups = Vec::new();
                    for (index, bucket) in model.iter().enumerate() {
                        let mut bounds =
                            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                        for quad in bucket {
                            words.extend(ModelVertex::quad(quad).iter().flat_map(|v| v.0));
                            bounds = Self::bounds_with(bounds, quad);
                        }
                        groups.push((
                            encoded::group_facing(index),
                            bucket.len() as u32,
                            bounds.0,
                            bounds.1,
                        ));
                    }
                    bytes.clear();
                    bytes.extend(words.iter().flat_map(|w| w.to_ne_bytes()));
                    let allocation = self.allocate(gpu, STREAM_MODEL, bytes)?;
                    self.insert_groups(key, (*layer, 0), STREAM_MODEL, &allocation, groups, data);
                    data.allocations.push((STREAM_MODEL, allocation));
                    stats.model_quads += model_count;
                    stats.bytes += bytes.len();
                    if translucent {
                        data.translucent.push(Translucent {
                            stream: STREAM_MODEL,
                            variant: 0,
                            keys: model[6].iter().map(|q| SortKey::of(q)).collect(),
                            words,
                            sorter: PlaneSorter::default(),
                            order: Vec::new(),
                            allocation,
                            fixed: false,
                            stale: false,
                        });
                    }
                }
            }
            if !buffers.indices.is_empty() {
                bytes.clear();
                bytes.extend(
                    buffers
                        .vertices
                        .iter()
                        .flat_map(|v| PackedSmoothVertex::encode(v).0)
                        .flat_map(u32::to_ne_bytes),
                );
                let vertex_bytes = bytes.len() as u64;
                bytes.extend(buffers.indices.iter().flat_map(|i| i.to_ne_bytes()));
                let allocation = self.allocate(gpu, STREAM_SMOOTH, bytes)?;
                let to_grid = |p: Vec3| data.corner + p * data.placement.scale;
                let (min, max) = Self::bounds(buffers.vertices.iter().map(|v| to_grid(v.position)));
                let k = DrawKey {
                    grid: key.grid,
                    chunk: key.chunk,
                    level: key.level,
                    layer: *layer,
                    variant: 0,
                    stream: STREAM_SMOOTH,
                    facing: None,
                };
                let record = DrawRecord {
                    key: k,
                    page: allocation.page,
                    first: ((allocation.range.offset + vertex_bytes) / 4) as u32,
                    count: buffers.indices.len() as u32,
                    base_vertex: (allocation.range.offset / 16) as i32,
                    min,
                    max,
                    instance: data.instance,
                };
                self.draws.insert(record);
                data.records.push(record);
                data.allocations.push((STREAM_SMOOTH, allocation));
                stats.smooth_triangles += buffers.indices.len() / 3;
                stats.bytes += bytes.len();
            }
        }
        Ok(())
    }

    /// Uploads (replacing) a chunk whose quads the game already encoded in
    /// this renderer's [`VoxelVertexFormat`] (on its meshing workers, by
    /// hand or with [`VoxelVertexFormat::encode_layer`]): the render thread
    /// only copies the words. A layer can come in several
    /// [variants](EncodedLayer::variant). Each layer's [`FaceGroup`]s become separate
    /// draws, skipped when they cannot face the camera; translucent layers
    /// sort by their [`SortKey`]s. Needs a renderer made with
    /// [`Self::with_vertex_format`].
    pub fn upload_encoded(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        placement: ChunkPlacement,
        layers: &[EncodedLayer],
    ) -> GraphicsResult<UploadStats> {
        if self.custom.is_none() {
            return Err(error(
                "upload_encoded needs a renderer with a VoxelVertexFormat (with_vertex_format)",
            ));
        }
        let mut data = self.begin_chunk(key, placement)?;
        let mut stats = UploadStats::default();
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        let mut result = Ok(());
        for layer in layers {
            result = self.insert_encoded(gpu, key, layer, &mut data, &mut bytes, &mut stats);
            if result.is_err() {
                break;
            }
        }
        self.upload_scratch = bytes;
        self.finish_chunk(key, data);
        result.map(|()| stats)
    }

    fn bounds_with((lo, hi): (Vec3, Vec3), quad: &Quad) -> (Vec3, Vec3) {
        quad.positions
            .iter()
            .fold((lo, hi), |(lo, hi), p| (lo.min(*p), hi.max(*p)))
    }

    /// Removes a chunk's geometry and [light](Self::set_chunk_light); its
    /// memory is reused after the current frame is retired.
    pub fn remove(&mut self, key: ChunkKey) -> bool {
        self.clear_chunk_light(key);
        self.remove_geometry(key)
    }

    fn remove_geometry(&mut self, key: ChunkKey) -> bool {
        let Some(data) = self.chunks.remove(&key) else {
            return false;
        };
        self.translucent_keys.remove(&key);
        self.draw_version += 1;
        for record in &data.records {
            self.draws.remove(&record.key);
        }
        for (stream, allocation) in data.allocations {
            self.streams[stream as usize]
                .arena
                .free_after(allocation, self.frame);
        }
        self.free_instances.push(data.instance);
        let at = self.instance_grid(data.instance) as usize;
        if let Some(slot) = &mut self.grid_slots[at] {
            slot.chunks -= 1;
            // An outline may be the only thing left in a region; it finds
            // its numbers in region 0 then.
            if slot.chunks == 0 && slot.region != IVec3::ZERO {
                self.grid_index.remove(&(slot.grid, slot.region.to_array()));
                if let Some(regions) = self.grid_regions.get_mut(&slot.grid) {
                    regions.retain(|r| *r as usize != at);
                }
                self.grid_slots[at] = None;
                self.free_grid_slots.push(at as u32);
            }
        }
        true
    }

    /// Releases memory freed up to and including frame `completed`.
    pub fn retire(&mut self, completed: u64) -> usize {
        self.cell_lights.retire(completed);
        self.streams
            .iter_mut()
            .map(|s| s.arena.retire(completed))
            .sum()
    }

    /// Records that the commands of `submission` (a [`PreparedVoxels`]
    /// number) were submitted; [`Self::retire_completed`] releases its frees
    /// once the GPU finishes them. The live-loop alternative to [`Self::retire`].
    pub fn submitted(&mut self, gpu: &Gpu, submission: u64) {
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = done.clone();
        gpu.queue
            .on_submitted_work_done(move || flag.store(true, std::sync::atomic::Ordering::Release));
        self.completions.push_back((submission, done));
    }

    /// Polls the device and retires every submission reported complete
    /// through [`Self::submitted`]. Never blocks.
    pub fn retire_completed(&mut self, gpu: &Gpu) -> usize {
        let _ = gpu.device.poll(PollType::Poll);
        let mut completed = None;
        while let Some((submission, done)) = self.completions.front() {
            if !done.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            completed = Some(*submission);
            self.completions.pop_front();
        }
        completed.map_or(0, |c| self.retire(c))
    }

    /// Waits for the GPU and retires every frame (headless tools, tests).
    pub fn wait_and_retire(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        gpu.wait()?;
        self.completions.clear();
        self.retire(u64::MAX);
        Ok(())
    }

    fn pipeline(&mut self, gpu: &Gpu, stream: u8, kind: PassKind) -> GraphicsResult<()> {
        if self.pipelines.contains_key(&(stream, kind)) {
            return Ok(());
        }
        let entry_point = match stream {
            STREAM_PACKED => "vs_packed",
            STREAM_MODEL => "vs_model",
            STREAM_CUSTOM => "vs_custom",
            _ => "vs_smooth",
        };
        let layer_constant = [(
            "LAYER",
            match kind {
                PassKind::Color { layer, .. } => f64::from(layer),
                PassKind::Depth => 0.0,
            },
        )];
        let mut fragment_entry = "fs_main";
        let mut fragment_module = &self.module;
        let (fragment_targets, depth_write, cull, bias) = match kind {
            PassKind::Color {
                format,
                layer,
                gbuffer,
                program,
                extras,
            } => (
                Some({
                    let mut targets = vec![Some(ColorTargetState {
                        format,
                        blend: (layer == 2).then_some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })];
                    if let Some(program) = program {
                        fragment_entry = "fs_program";
                        fragment_module = &self.program_modules[&program];
                    }
                    // Pack attachments: written by the layer's program,
                    // left unchanged by built-in shading.
                    for format in extras.iter().flatten() {
                        targets.push(Some(ColorTargetState {
                            format: *format,
                            blend: None,
                            write_mask: if program.is_some() {
                                ColorWrites::ALL
                            } else {
                                ColorWrites::empty()
                            },
                        }));
                    }
                    if gbuffer {
                        // Translucent surfaces keep the normal behind them.
                        if layer != 2 {
                            fragment_entry = "fs_gbuffer";
                        }
                        targets.push(Some(ColorTargetState {
                            format: GBUFFER_FORMAT,
                            blend: None,
                            write_mask: if layer == 2 {
                                ColorWrites::empty()
                            } else {
                                ColorWrites::ALL
                            },
                        }));
                    }
                    targets
                }),
                layer != 2,
                // Cutout foliage is double-sided; solid and glass cubes cull back faces.
                if layer == 1 { None } else { Some(Face::Back) },
                DepthBiasState::default(),
            ),
            PassKind::Depth => (
                None,
                true,
                None,
                DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            ),
        };
        let pipeline = checked(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("voxel pipeline"),
                    layout: Some(&self.pipeline_layout),
                    vertex: VertexState {
                        module: &self.module,
                        entry_point: Some(entry_point),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState {
                        cull_mode: cull,
                        front_face: FrontFace::Ccw,
                        ..Default::default()
                    },
                    depth_stencil: Some(DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth_write),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias,
                    }),
                    multisample: Default::default(),
                    fragment: fragment_targets.as_ref().map(|targets| FragmentState {
                        module: fragment_module,
                        entry_point: Some(fragment_entry),
                        compilation_options: PipelineCompilationOptions {
                            constants: &layer_constant,
                            ..Default::default()
                        },
                        targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        self.pipelines.insert((stream, kind), pipeline);
        Ok(())
    }

    /// Compiles a pack program appended to the voxel shader (once per
    /// source).
    fn program_module(&mut self, gpu: &Gpu, program: &str) -> GraphicsResult<u64> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        program.hash(&mut hasher);
        let key = hasher.finish();
        if !self.program_modules.contains_key(&key) {
            let source = format!("{}\n{program}", self.source);
            let module = checked(gpu, || {
                gpu.device.create_shader_module(ShaderModuleDescriptor {
                    label: Some("voxel pack program"),
                    source: ShaderSource::Wgsl(source.into()),
                })
            })
            .map_err(|e| error(format!("voxel pack program: {e}")))?;
            self.program_modules.insert(key, module);
        }
        Ok(key)
    }

    fn overlay_pipeline(
        &mut self,
        gpu: &Gpu,
        format: TextureFormat,
        extras: Extras,
    ) -> GraphicsResult<()> {
        if self.overlay_pipelines.contains_key(&(format, extras)) {
            return Ok(());
        }
        let mut targets = vec![Some(ColorTargetState {
            format,
            blend: Some(BlendState::ALPHA_BLENDING),
            write_mask: ColorWrites::ALL,
        })];
        // Overlays leave every G-buffer unchanged.
        targets.extend(extras.iter().flatten().map(|format| {
            Some(ColorTargetState {
                format: *format,
                blend: None,
                write_mask: ColorWrites::empty(),
            })
        }));
        let layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("voxel overlay"),
                bind_group_layouts: &[Some(&self.layout), Some(&self.overlay_layout)],
                immediate_size: 0,
            });
        let pipeline = checked(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("voxel overlay"),
                    layout: Some(&layout),
                    vertex: VertexState {
                        module: &self.module,
                        entry_point: Some("vs_overlay"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState {
                        topology: PrimitiveTopology::LineList,
                        ..Default::default()
                    },
                    depth_stencil: Some(DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: DepthBiasState::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module: &self.module,
                        entry_point: Some("fs_overlay"),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        self.overlay_pipelines.insert((format, extras), pipeline);
        Ok(())
    }

    fn grow(
        gpu: &Gpu,
        slot: &mut Option<Buffer>,
        label: &str,
        size: u64,
        usage: BufferUsages,
    ) -> GraphicsResult<bool> {
        quasar_frame::grow_buffer(
            gpu,
            slot,
            label,
            size.max(64),
            usage | BufferUsages::COPY_DST,
        )
    }

    /// Uploads per-frame tables through staging copies in `encoder` so every
    /// pass of a frame sees the values it was prepared with.
    #[allow(clippy::too_many_arguments)]
    fn write_frame(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        origin: DVec3,
        view_projection: Mat4,
        lighting: Option<(Lighting<'_>, Option<&ShadowBinding>)>,
        shading: &VoxelShading,
    ) -> GraphicsResult<()> {
        let mut changed = false;
        // One staging allocation for every table this frame uploads.
        let mut uploads = quasar_frame::StagingBatch::new();
        // Grid table (camera-relative, computed in f64).
        let cell_lights = &self.cell_lights;
        let grids: Vec<f32> = self
            .grid_slots
            .iter()
            .flat_map(|slot| {
                let (model, look) = match slot {
                    Some(slot) => (slot.camera_relative(origin), slot.look),
                    None => (Mat4::IDENTITY, None),
                };
                let look = GridLook::packed(look);
                let light = slot.map_or([0; 4], |s| cell_lights.numbers(s.grid));
                let light = light.map(f32::from_bits);
                model.to_cols_array().into_iter().chain(look).chain(light)
            })
            .collect();
        let grid_bytes = f32_bytes(grids);
        changed |= Self::grow(
            gpu,
            &mut self.grid_buffer,
            "voxel grids",
            grid_bytes.len() as u64,
            BufferUsages::STORAGE,
        )?;
        if let Some(buffer) = &self.grid_buffer {
            uploads.write(buffer, 0, &grid_bytes);
        }
        if self.cell_lights.buffer.is_none() {
            changed |= Self::grow(
                gpu,
                &mut self.cell_lights.buffer,
                "voxel cell light",
                64,
                BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            )?;
        }
        let place = |grid| {
            let first = *self.grid_regions.get(&grid)?.first()?;
            let slot = self.grid_slots[first as usize]?;
            Some((slot.transform, slot.cell))
        };
        let head = self.cell_lights.head(origin, place);
        if !head.is_empty()
            && let Some(buffer) = &self.cell_lights.buffer
            && buffer.size() >= head.len() as u64 * 4
        {
            let bytes: Vec<u8> = head.iter().flat_map(|w| w.to_ne_bytes()).collect();
            uploads.write(buffer, 0, &bytes);
        }
        let instance_len = (self.instances.len() * 32) as u64;
        let grew = Self::grow(
            gpu,
            &mut self.instance_buffer,
            "voxel instances",
            instance_len,
            BufferUsages::STORAGE,
        )?;
        changed |= grew;
        if (self.instances_dirty || grew) && instance_len > 0 {
            let instance_bytes: Vec<u8> = self
                .instances
                .iter()
                .flatten()
                .flat_map(|v| v.to_ne_bytes())
                .collect();
            if let Some(buffer) = &self.instance_buffer {
                uploads.write(buffer, 0, &instance_bytes);
            }
            self.instances_dirty = false;
        }
        // Lights rebased to the camera so positions stay precise; fog height
        // moves with it (positions in the shader are camera-relative).
        let camera = LitCamera3D {
            view_projection,
            position: [0.0; 3],
        };
        let options = LightingOptions {
            fog: shading.fog.map(|f| f.rebased(origin.y as f32)),
            toon: shading.toon,
            ..LightingOptions::default()
        };
        let (light_bytes, shadow_bytes) = match lighting {
            Some((lighting, shadow)) => {
                let rebased: Vec<Light> = lighting
                    .lights
                    .iter()
                    .map(|light| match *light {
                        Light::Point {
                            position,
                            color,
                            intensity,
                            range,
                            attenuation,
                        } => Light::Point {
                            position: (DVec3::from(position.map(f64::from)) - origin)
                                .as_vec3()
                                .to_array(),
                            color,
                            intensity,
                            range,
                            attenuation,
                        },
                        Light::Spot {
                            position,
                            direction,
                            color,
                            intensity,
                            range,
                            inner_angle,
                            outer_angle,
                            attenuation,
                            cookie,
                        } => Light::Spot {
                            position: (DVec3::from(position.map(f64::from)) - origin)
                                .as_vec3()
                                .to_array(),
                            direction,
                            color,
                            intensity,
                            range,
                            inner_angle,
                            outer_angle,
                            attenuation,
                            cookie,
                        },
                        other => other,
                    })
                    .collect();
                let lights = quasar_render_3d::encode_lighting_with(
                    camera,
                    Lighting {
                        lights: &rebased,
                        ..lighting
                    },
                    self.config.max_lights,
                    &options,
                )?;
                let shadows = shadow.map_or_else(
                    || f32_bytes([0.0f32; 28]),
                    |s| s.records_bytes_rebased(origin.to_array()),
                );
                (lights, shadows)
            }
            // No scene lights: the header still carries fog and toon bands.
            None => (
                quasar_render_3d::encode_lighting_with(
                    camera,
                    Lighting {
                        ambient: [0.0; 3],
                        lights: &[],
                        output_color_space: ColorSpace::Linear,
                        ..Default::default()
                    },
                    self.config.max_lights,
                    &options,
                )?,
                f32_bytes([0.0f32; 28]),
            ),
        };
        changed |= Self::grow(
            gpu,
            &mut self.lights_buffer,
            "voxel lights",
            light_bytes.len() as u64,
            BufferUsages::STORAGE,
        )?;
        changed |= Self::grow(
            gpu,
            &mut self.shadow_buffer,
            "voxel shadows",
            shadow_bytes.len() as u64,
            BufferUsages::STORAGE,
        )?;
        if let Some(buffer) = &self.lights_buffer {
            uploads.write(buffer, 0, &light_bytes);
        }
        if let Some(buffer) = &self.shadow_buffer {
            uploads.write(buffer, 0, &shadow_bytes);
        }
        let model = shading.model.code();
        let fog = shading.fog;
        let mut frame: Vec<f32> = view_projection.to_cols_array().to_vec();
        frame.extend([
            shading.ao_strength,
            f32::from(shading.voxel_light),
            shading.sky_brightness,
            model,
        ]);
        frame.extend([
            shading.specular[0],
            shading.specular[1],
            shading.specular[2],
            shading.shininess,
        ]);
        let fog_color = fog.map_or([0.0; 3], |f| f.color);
        frame.extend([
            fog_color[0],
            fog_color[1],
            fog_color[2],
            f32::from(fog.is_some()),
        ]);
        frame.extend([
            fog.map_or(0.0, |f| f.start),
            fog.map_or(1.0, |f| f.end),
            shading.min_light,
            f32::from(self.materials.undecoded),
        ]);
        let frame = f32_bytes(frame);
        debug_assert_eq!(frame.len() as u64, FRAME_BYTES);
        uploads.write(&self.frame_buffer, 0, &frame);
        uploads.encode(gpu, encoder, "voxel frame uploads");
        if changed {
            self.resources_generation += 1;
        }
        Ok(())
    }

    fn group(
        &mut self,
        gpu: &Gpu,
        stream: u8,
        page: u32,
        shadow: Option<&TextureView>,
    ) -> BindGroup {
        let generation = self.resources_generation ^ (self.materials.generation << 32);
        if generation != self.groups_generation || self.groups.len() > 512 {
            self.groups.clear();
            self.groups_generation = generation;
        }
        let key = (stream, page, shadow.cloned());
        if let Some(group) = self.groups.get(&key) {
            return group.clone();
        }
        let shadow_view = shadow.unwrap_or(&self.empty_shadow);
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("voxel draw"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, BindingResource::TextureView(&self.materials.view)),
                (1, BindingResource::Sampler(&self.materials.sampler)),
                (2, self.materials.table.as_entire_binding()),
                (3, self.lights_buffer.as_ref().unwrap().as_entire_binding()),
                (5, BindingResource::TextureView(shadow_view)),
                (6, self.shadow_buffer.as_ref().unwrap().as_entire_binding()),
                (
                    7,
                    self.instance_buffer.as_ref().unwrap().as_entire_binding(),
                ),
                (
                    8,
                    self.streams[stream as usize].buffers[page as usize].as_entire_binding(),
                ),
                (9, self.frame_buffer.as_entire_binding()),
                (10, self.grid_buffer.as_ref().unwrap().as_entire_binding()),
                (
                    11,
                    self.cell_lights
                        .buffer
                        .as_ref()
                        .unwrap()
                        .as_entire_binding(),
                ),
                (21, BindingResource::Sampler(&self.comparison)),
            ]),
        });
        self.groups.insert(key, group.clone());
        group
    }

    /// Where each grid slot is relative to a camera at `origin`.
    fn grid_matrices(&self, origin: DVec3) -> Vec<Mat4> {
        let matrix = |slot: &Option<GridSlot>| {
            slot.map_or(Mat4::IDENTITY, |slot| slot.camera_relative(origin))
        };
        self.grid_slots.iter().map(matrix).collect()
    }

    fn instance_grid(&self, instance: u32) -> u32 {
        self.instances[instance as usize][4]
    }

    /// The bytes of `words`' elements (`words.len() / order.len()` words
    /// each) in `order`.
    fn ordered_bytes(words: &[u32], order: &[u32], bytes: &mut Vec<u8>) {
        bytes.clear();
        if order.is_empty() {
            return;
        }
        let per = words.len() / order.len();
        for &i in order {
            let start = i as usize * per;
            bytes.extend(
                words[start..start + per]
                    .iter()
                    .flat_map(|w| w.to_ne_bytes()),
            );
        }
    }

    /// Sorts the translucent quads of `only`, or of all chunks, for `camera`
    /// where it crossed the plane of one. Returns how many layers have
    /// another order now; [`upload_orders`](Self::upload_orders) sends it.
    fn resort(&mut self, camera: DVec3, only: Option<&[ChunkKey]>) -> usize {
        let mut resorted = 0;
        let all = only.is_none().then_some(&self.translucent_keys);
        for &key in all.into_iter().flatten().chain(only.into_iter().flatten()) {
            if !self.translucent_keys.contains(&key) {
                continue;
            }
            let Some(&slot) = self.grid_index.get(&(key.grid, [0; 3])) else {
                continue;
            };
            let Some(GridSlot {
                transform, cell, ..
            }) = self.grid_slots[slot as usize]
            else {
                continue;
            };
            let data = self.chunks.get_mut(&key).unwrap();
            if data.translucent.is_empty() {
                continue;
            }
            let voxel = transform.rotation.inverse() * (camera - transform.position) / cell;
            let local = ((voxel - data.placement.origin.as_dvec3())
                / f64::from(data.placement.scale))
            .as_vec3();
            for t in &mut data.translucent {
                if !t.fixed && t.sorter.sort_keys(&t.keys, local, &mut t.order) {
                    t.stale = true;
                    self.stale_orders.push(key);
                    resorted += 1;
                }
            }
        }
        resorted
    }

    /// Uploads new orders of translucent quads with `encoder`, so that a pass
    /// prepared earlier for another camera keeps its own.
    fn upload_orders(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder) {
        if self.stale_orders.is_empty() {
            return;
        }
        let mut uploads = quasar_frame::StagingBatch::new();
        let mut bytes = std::mem::take(&mut self.upload_scratch);
        for key in std::mem::take(&mut self.stale_orders) {
            let Some(data) = self.chunks.get_mut(&key) else {
                continue;
            };
            for t in data.translucent.iter_mut().filter(|t| t.stale) {
                Self::ordered_bytes(&t.words, &t.order, &mut bytes);
                let buffer = &self.streams[t.stream as usize].buffers[t.allocation.page as usize];
                uploads.write(buffer, t.allocation.range.offset, &bytes);
                t.stale = false;
            }
            self.sent_orders.push(key);
        }
        self.upload_scratch = bytes;
        uploads.encode(gpu, encoder, "voxel quad orders");
    }

    /// Prepares one pass. If that fails, the uploads it recorded are lost
    /// with its commands, and the next pass makes them again.
    fn prepare_with(
        &mut self,
        gpu: &Gpu,
        prepare: impl FnOnce(&mut Self) -> GraphicsResult<PreparedVoxels>,
    ) -> GraphicsResult<PreparedVoxels> {
        self.sent_orders.clear();
        let result = checked(gpu, || prepare(self)).and_then(|result| result);
        if result.is_err() {
            self.instances_dirty = true;
            self.cull_cache = None;
            for key in std::mem::take(&mut self.sent_orders) {
                let translucent = self.chunks.get_mut(&key).map(|c| &mut c.translucent);
                translucent
                    .into_iter()
                    .flatten()
                    .for_each(|t| t.stale = true);
                self.stale_orders.push(key);
            }
        }
        result
    }

    fn depth_view(&mut self, gpu: &Gpu, target: &RenderTarget) -> GraphicsResult<TextureView> {
        if let Some(depth) = &target.depth {
            return Ok(depth.clone());
        }
        if !self.depths.contains_key(&target.color) {
            if self.depths.len() >= 8 {
                self.depths.clear();
            }
            self.depths.insert(
                target.color.clone(),
                texture_2d(
                    &gpu.device,
                    "voxel depth",
                    target.width,
                    target.height,
                    DEPTH_FORMAT,
                    TextureUsages::RENDER_ATTACHMENT,
                )?,
            );
        }
        Ok(self.depths[&target.color].create_view(&Default::default()))
    }

    /// Records the colour pass (opaque, cutout, translucent, overlays) into
    /// one command buffer. Submit it after passes it must draw over, and call
    /// [`Self::retire`] with `submission` once that work is complete.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: &VoxelCamera,
        lighting: Lighting<'_>,
        shadow: Option<&ShadowBinding>,
        shading: &VoxelShading,
        options: &VoxelPassOptions,
    ) -> GraphicsResult<PreparedVoxels> {
        self.prepare_with(gpu, |this| {
            this.prepare_inner(gpu, target, camera, lighting, shadow, shading, options)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_inner(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: &VoxelCamera,
        lighting: Lighting<'_>,
        shadow: Option<&ShadowBinding>,
        shading: &VoxelShading,
        options: &VoxelPassOptions,
    ) -> GraphicsResult<PreparedVoxels> {
        if options.gbuffer.is_some() && options.programs.is_some() {
            return Err(error(
                "VoxelPassOptions: give the normal gbuffer or pack programs, not both",
            ));
        }
        self.frame += 1;
        let origin = camera.position;
        let vp = camera.relative_view_projection();
        if !vp.is_finite() {
            return Err(error("invalid voxel camera"));
        }
        let frustum = Frustum::new(vp);
        let mut stats = VoxelStats {
            resorted_chunks: if options.translucent {
                self.resort(camera.position, options.translucent_order.as_deref())
            } else {
                0
            },
            ..VoxelStats::default()
        };
        let depth = self.depth_view(gpu, target)?;
        let shadow_view = shadow.map(|s| s.texture_view().clone());
        let mut encoder = gpu.encoder("voxels");
        self.upload_orders(gpu, &mut encoder);
        self.write_frame(
            gpu,
            &mut encoder,
            origin,
            vp,
            Some((lighting, shadow)),
            shading,
        )?;
        let layers: Vec<(u8, Layer)> = [
            (0u8, Layer::Opaque, options.opaque),
            (1, Layer::Cutout, options.cutout),
            (2, Layer::Translucent, options.translucent),
        ]
        .into_iter()
        .filter(|(_, _, on)| *on)
        .map(|(i, l, _)| (i, l))
        .collect();
        let listed = options
            .translucent_order
            .as_ref()
            .filter(|_| options.translucent);
        // Record lists and GPU cull input only change when geometry or the
        // visibility filter does. They are kept for all layers, so a static
        // scene costs a plane upload and a dispatch per pass, whichever
        // layers each pass draws.
        let unlisted: Vec<usize> = layers
            .iter()
            .filter(|(_, l)| listed.is_none() || *l != Layer::Translucent)
            .map(|(i, _)| usize::from(*i))
            .collect();
        let fresh = matches!(&self.cull_cache, Some(c) if c.version == self.draw_version);
        let mut upload_records: Option<Vec<u8>> = None;
        // A pass of listed chunks alone needs no lists.
        if !fresh && !unlisted.is_empty() {
            let mut cache = CullCache {
                version: self.draw_version,
                ..CullCache::default()
            };
            let mut cull_bytes: Vec<u8> = Vec::new();
            let filters = &self.visible_filters;
            let mut grouped: BTreeMap<(u8, u8, u32), Vec<DrawRecord>> = BTreeMap::new();
            for r in self.draws.records() {
                let layer_index = match r.key.layer {
                    Layer::Opaque => 0u8,
                    Layer::Cutout => 1,
                    Layer::Translucent => 2,
                    Layer::Custom(_) => continue,
                };
                if !filters
                    .get(&r.key.grid)
                    .is_none_or(|set| set.contains(&r.key.chunk))
                {
                    cache.occlusion_culled[usize::from(layer_index)] += 1;
                    continue;
                }
                cache.records[usize::from(layer_index)] += 1;
                if self.gpu_cull && layer_index < 2 && r.key.stream != STREAM_SMOOTH {
                    grouped
                        .entry((layer_index, r.key.stream, r.page))
                        .or_default()
                        .push(*r);
                } else {
                    cache.cpu.push((layer_index, *r));
                }
            }
            for ((layer_index, stream, page), group) in grouped {
                let start = cache.cull_count;
                let mut triangles = 0;
                for r in &group {
                    let grid = self.instance_grid(r.instance);
                    let args = draw_args(r);
                    let values: [u32; 12] = [
                        r.min.x.to_bits(),
                        r.min.y.to_bits(),
                        r.min.z.to_bits(),
                        facing_code(r.key.facing),
                        r.max.x.to_bits(),
                        r.max.y.to_bits(),
                        r.max.z.to_bits(),
                        u32::from(layer_index),
                        args.base_vertex as u32,
                        args.index_count,
                        r.instance,
                        grid,
                    ];
                    cull_bytes.extend(values.iter().flat_map(|v| v.to_ne_bytes()));
                    triangles += r.count as usize * 2;
                    cache.cull_count += 1;
                }
                cache.indirect.push((
                    layer_index,
                    stream,
                    page,
                    u64::from(start) * ARGS_BYTES,
                    cache.cull_count - start,
                    triangles,
                ));
            }
            upload_records = Some(cull_bytes);
            self.cull_cache = Some(cache);
        }
        let cache = self.cull_cache.take().unwrap_or_default();
        for &layer in &unlisted {
            stats.records += cache.records[layer];
            stats.occlusion_culled += cache.occlusion_culled[layer];
        }
        let is_drawn = |layer: u8| unlisted.contains(&usize::from(layer));
        let indirect: Vec<_> = cache.indirect.iter().filter(|i| is_drawn(i.0)).collect();
        let cull_count = cache.cull_count;
        let models = self.grid_matrices(origin);
        // Layers whose face groups are skipped when they cannot face the
        // camera: those that cull back faces (the cutout layer is
        // double-sided).
        let facing_mask: u32 = if options.face_groups { 0b101 } else { 0 };
        // (layer, record) in draw order
        let mut direct: Vec<(u8, DrawRecord)> = Vec::new();
        for &(layer_index, layer) in &layers {
            if let Some(keys) = listed.filter(|_| layer == Layer::Translucent) {
                let records = keys.iter().filter_map(|key| self.chunks.get(key));
                for r in records
                    .flat_map(|c| &c.records)
                    .filter(|r| r.key.layer == layer)
                {
                    let model = &models[self.instance_grid(r.instance) as usize];
                    stats.records += 1;
                    if frustum.sees_box_in(model, r.min, r.max) {
                        direct.push((layer_index, *r));
                    } else {
                        stats.cpu_culled += 1;
                    }
                }
                continue;
            }
            let mut visible: Vec<DrawRecord> = Vec::new();
            for (l, r) in &cache.cpu {
                if *l != layer_index {
                    continue;
                }
                let model = &models[self.instance_grid(r.instance) as usize];
                if !frustum.sees_box_in(model, r.min, r.max) {
                    stats.cpu_culled += 1;
                } else if facing_mask & (1 << layer_index) != 0 && !faces_origin(model, r) {
                    stats.facing_culled += 1;
                } else {
                    visible.push(*r);
                }
            }
            if layer == Layer::Translucent {
                let mut keyed: Vec<(f32, DrawRecord)> = visible
                    .into_iter()
                    .map(|r| {
                        let model = &models[self.instance_grid(r.instance) as usize];
                        (
                            model
                                .transform_point3((r.min + r.max) * 0.5)
                                .length_squared(),
                            r,
                        )
                    })
                    .collect();
                keyed.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.key.cmp(&b.1.key)));
                visible = keyed.into_iter().map(|(_, r)| r).collect();
            }
            direct.extend(visible.into_iter().map(|r| (layer_index, r)));
        }
        // The lists are uploaded when they are made, also for later passes.
        if cull_count > 0 && (upload_records.is_some() || !indirect.is_empty()) {
            let mut uploads = quasar_frame::StagingBatch::new();
            if let Some(cull_bytes) = &upload_records {
                let grew_records = Self::grow(
                    gpu,
                    &mut self.cull_records,
                    "voxel cull records",
                    cull_bytes.len() as u64,
                    BufferUsages::STORAGE,
                )?;
                let grew_args = Self::grow(
                    gpu,
                    &mut self.cull_args,
                    "voxel indirect args",
                    u64::from(cull_count) * ARGS_BYTES,
                    BufferUsages::STORAGE | BufferUsages::INDIRECT,
                )?;
                if grew_records || grew_args {
                    self.resources_generation += 1;
                    self.cull_group = None;
                }
                if let Some(buffer) = &self.cull_records {
                    uploads.write(buffer, 0, cull_bytes);
                }
            }
            let mut plane_bytes = f32_bytes(frustum.planes().iter().flat_map(Vec4::to_array));
            plane_bytes.extend(
                [cull_count, 6, facing_mask, 0]
                    .iter()
                    .flat_map(|v| v.to_ne_bytes()),
            );
            debug_assert_eq!(plane_bytes.len(), 112);
            uploads.write(&self.cull_planes, 0, &plane_bytes);
            uploads.encode(gpu, &mut encoder, "voxel cull uploads");
            if self
                .cull_group
                .as_ref()
                .is_none_or(|(generation, _)| *generation != self.resources_generation)
            {
                let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("voxel cull"),
                    layout: &self.cull_layout,
                    entries: &bind_entries([
                        (0, self.cull_records.as_ref().unwrap().as_entire_binding()),
                        (1, self.grid_buffer.as_ref().unwrap().as_entire_binding()),
                        (2, self.cull_planes.as_entire_binding()),
                        (3, self.cull_args.as_ref().unwrap().as_entire_binding()),
                    ]),
                });
                self.cull_group = Some((self.resources_generation, group));
            }
            let group = self
                .cull_group
                .as_ref()
                .map(|(_, g)| g.clone())
                .expect("cull group");
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("voxel cull"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.cull_pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(cull_count.div_ceil(64), 1, 1);
        }
        let mut extras: Extras = [None; 7];
        let mut layer_programs: [Option<u64>; 3] = [None; 3];
        if let Some(programs) = &options.programs {
            if programs.outputs.len() > extras.len() {
                return Err(error("VoxelPrograms: at most 7 outputs"));
            }
            for (slot, (_, format)) in extras.iter_mut().zip(&programs.outputs) {
                *slot = Some(*format);
            }
            // Shaders reloaded while a game runs must not pile up. This makes
            // room before the first one: all of this pass's stay.
            if self.program_modules.len() + programs.layers.len() > 64 {
                self.program_modules.clear();
                self.pipelines.retain(|(_, kind), _| {
                    !matches!(
                        kind,
                        PassKind::Color {
                            program: Some(_),
                            ..
                        }
                    )
                });
            }
            for (layer, source) in programs.layers.iter().enumerate() {
                if let Some(source) = source {
                    layer_programs[layer] = Some(self.program_module(gpu, source)?);
                }
            }
        }
        let kind_for = |layer: u8| PassKind::Color {
            format: target.format,
            layer,
            gbuffer: options.gbuffer.is_some(),
            program: layer_programs.get(usize::from(layer)).copied().flatten(),
            extras,
        };
        for &(layer_index, _) in &layers {
            for &stream in self.streams_in_use() {
                self.pipeline(gpu, stream, kind_for(layer_index))?;
            }
        }
        let runs = Runs::new(direct.iter().map(|(layer, r)| (*layer, r)));
        self.upload_runs(gpu, &mut encoder, &runs)?;
        let mut groups: Vec<(u8, u32, BindGroup)> = Vec::new();
        let needed: Vec<(u8, u32)> = indirect
            .iter()
            .map(|(_, s, p, _, _, _)| (*s, *p))
            .chain(runs.runs.iter().map(|run| (run.stream, run.page)))
            .collect();
        for (stream, page) in needed {
            if !groups.iter().any(|(s, p, _)| *s == stream && *p == page) {
                let group = self.group(gpu, stream, page, shadow_view.as_ref());
                groups.push((stream, page, group));
            }
        }
        let gbuffer = options.gbuffer.is_some();
        let overlay_extras = if gbuffer {
            let mut normals: Extras = [None; 7];
            normals[0] = Some(GBUFFER_FORMAT);
            normals
        } else {
            extras
        };
        if !options.overlays.is_empty() {
            self.overlay_pipeline(gpu, target.format, overlay_extras)?;
        }
        let overlay =
            self.overlay_resources(gpu, &mut encoder, &options.overlays, shadow_view.as_ref())?;
        {
            let extra_attachment = |view| {
                Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: if options.clear_color.is_some() {
                            LoadOp::Clear(Color::TRANSPARENT)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    },
                })
            };
            let mut colors = vec![Some(RenderPassColorAttachment {
                view: &target.color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: match options.clear_color {
                        Some(c) => LoadOp::Clear(Color {
                            r: c[0] as f64,
                            g: c[1] as f64,
                            b: c[2] as f64,
                            a: c[3] as f64,
                        }),
                        None => LoadOp::Load,
                    },
                    store: StoreOp::Store,
                },
            })];
            colors.extend(options.gbuffer.iter().map(extra_attachment));
            if let Some(programs) = &options.programs {
                colors.extend(
                    programs
                        .outputs
                        .iter()
                        .map(|(view, _)| extra_attachment(view)),
                );
            }
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("voxels"),
                color_attachments: &colors,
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
                ..Default::default()
            });
            let group_of = |stream: u8, page: u32| {
                &groups
                    .iter()
                    .find(|(s, p, _)| *s == stream && *p == page)
                    .unwrap()
                    .2
            };
            let mut recorder = Recorder::new(&mut pass);
            for &(layer_index, _) in &layers {
                let kind = kind_for(layer_index);
                for (l, stream, page, offset, count, triangles) in &indirect {
                    if *l != layer_index {
                        continue;
                    }
                    recorder.state(
                        &self.pipelines[&(*stream, kind)],
                        group_of(*stream, *page),
                        self.index_buffer(*stream, *page, runs.quad_indices),
                    );
                    recorder.pass.multi_draw_indexed_indirect(
                        self.cull_args.as_ref().unwrap(),
                        *offset,
                        *count,
                    );
                    stats.indirect_batches += 1;
                    stats.triangles += triangles;
                }
                for run in runs.runs.iter().filter(|run| run.program == layer_index) {
                    let pipeline = &self.pipelines[&(run.stream, kind)];
                    let group = group_of(run.stream, run.page);
                    self.record_run(&mut recorder, pipeline, group, &runs, run, &mut stats);
                }
            }
            if let Some((group0, overlay_group, boxes)) = &overlay {
                pass.set_pipeline(&self.overlay_pipelines[&(target.format, overlay_extras)]);
                pass.set_bind_group(0, group0, &[]);
                pass.set_bind_group(1, overlay_group, &[]);
                pass.draw(0..boxes * 24, 0..1);
            }
        }
        self.cull_cache = Some(cache);
        Ok(PreparedVoxels {
            commands: encoder.finish(),
            stats,
            submission: self.frame,
        })
    }

    /// The bind groups for `overlays` and how many of them there are to
    /// draw: a box on a grid that is not [placed](Self::set_grid) isn't.
    fn overlay_resources(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        overlays: &[OverlayBox],
        shadow: Option<&TextureView>,
    ) -> GraphicsResult<Option<(BindGroup, BindGroup, u32)>> {
        let mut bytes = Vec::new();
        let mut boxes = 0;
        for b in overlays {
            // Counted from the region its blocks are in, like they are.
            let region = region_of(((b.min + b.max) * 0.5).floor().as_ivec3());
            let slot = |region: IVec3| self.grid_index.get(&(b.grid, region.to_array()));
            let own = slot(region).map(|slot| (*slot, region_base(region)));
            let Some((grid, base)) = own.or_else(|| Some((*slot(IVec3::ZERO)?, DVec3::ZERO)))
            else {
                continue;
            };
            boxes += 1;
            let (min, max) = ((b.min - base).as_vec3(), (b.max - base).as_vec3());
            bytes.extend(f32_bytes([
                min.x, min.y, min.z, 0.0, max.x, max.y, max.z, 0.0,
            ]));
            bytes.extend(f32_bytes(b.color));
            bytes.extend([grid, 0, 0, 0].iter().flat_map(|v| v.to_ne_bytes()));
        }
        if boxes == 0 {
            return Ok(None);
        }
        if Self::grow(
            gpu,
            &mut self.overlay_buffer,
            "voxel overlays",
            bytes.len() as u64,
            BufferUsages::STORAGE,
        )? {
            self.resources_generation += 1;
        }
        let staging = quasar_frame::staging_buffer(gpu, "voxel overlays", &bytes);
        encoder.copy_buffer_to_buffer(
            &staging,
            0,
            self.overlay_buffer.as_ref().unwrap(),
            0,
            bytes.len() as u64,
        );
        // Group 0 needs some geometry page; overlays only read frame and grids.
        if self.streams.iter().all(|s| s.buffers.is_empty()) {
            let allocation = self.allocate(gpu, STREAM_PACKED, &[0u8; 16])?;
            self.streams[0].arena.free(allocation);
        }
        let stream = (0..4u8)
            .find(|s| !self.streams[*s as usize].buffers.is_empty())
            .unwrap();
        let group0 = self.group(gpu, stream, 0, shadow);
        let overlay_group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("voxel overlay"),
            layout: &self.overlay_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: self.overlay_buffer.as_ref().unwrap().as_entire_binding(),
            }],
        });
        Ok(Some((group0, overlay_group, boxes)))
    }

    /// Depth-only pass of opaque and cutout geometry into `depth` (e.g. a
    /// render-3d [`quasar_render_3d::ShadowTarget::layer_view`]), with a world-space
    /// light `view_projection` and the frame's camera `origin`. It doesn't
    /// look at textures: cutout faces cast the shadow of the whole face.
    pub fn prepare_depth(
        &mut self,
        gpu: &Gpu,
        depth: &TextureView,
        view_projection: DMat4,
        origin: DVec3,
        clear: bool,
    ) -> GraphicsResult<PreparedVoxels> {
        self.prepare_with(gpu, |this| {
            this.prepare_depth_inner(gpu, depth, view_projection, origin, clear)
        })
    }

    fn prepare_depth_inner(
        &mut self,
        gpu: &Gpu,
        depth: &TextureView,
        view_projection: DMat4,
        origin: DVec3,
        clear: bool,
    ) -> GraphicsResult<PreparedVoxels> {
        self.frame += 1;
        let vp = (view_projection * DMat4::from_translation(origin)).as_mat4();
        let frustum = Frustum::new(vp);
        let mut encoder = gpu.encoder("voxel depth");
        self.write_frame(
            gpu,
            &mut encoder,
            origin,
            vp,
            None,
            &VoxelShading::default(),
        )?;
        let mut stats = VoxelStats::default();
        let mut visible = Vec::new();
        let models = self.grid_matrices(origin);
        for r in self.draws.records() {
            if r.key.layer == Layer::Translucent {
                continue;
            }
            let grid = self.instance_grid(r.instance);
            let look = self.grid_slots[grid as usize].and_then(|s| s.look);
            if look.is_some_and(|l| !l.casts_shadows) {
                continue;
            }
            stats.records += 1;
            if frustum.sees_box_in(&models[grid as usize], r.min, r.max) {
                visible.push(*r);
            } else {
                stats.cpu_culled += 1;
            }
        }
        for &stream in self.streams_in_use() {
            self.pipeline(gpu, stream, PassKind::Depth)?;
        }
        let runs = Runs::new(visible.iter().map(|r| ((), r)));
        self.upload_runs(gpu, &mut encoder, &runs)?;
        let groups = self.run_groups(gpu, &runs);
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("voxel depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(Operations {
                        load: if clear {
                            LoadOp::Clear(1.0)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let mut recorder = Recorder::new(&mut pass);
            for (run, group) in runs.runs.iter().zip(&groups) {
                let pipeline = &self.pipelines[&(run.stream, PassKind::Depth)];
                self.record_run(&mut recorder, pipeline, group, &runs, run, &mut stats);
            }
        }
        Ok(PreparedVoxels {
            commands: encoder.finish(),
            stats,
            submission: self.frame,
        })
    }
}
