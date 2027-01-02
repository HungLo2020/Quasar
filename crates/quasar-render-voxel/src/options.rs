//! What a game sets on the renderer and its passes, and the counts it gets back.
use crate::{ChunkKey, Fog};
use quasar_math::DVec3;
use quasar_render_3d::{ShadingModel, ToonSettings};
use quasar_voxel::GridId;
use quasar_voxel_mesh::Quad;
use vulkanic_gal::*;

/// Where a renderer or a [pass](crate::VoxelGeometryPass::cull) culls.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CullMode {
    /// On the graphics card where it has compute shaders and indirect draws,
    /// otherwise on the CPU. Both leave out the same.
    #[default]
    Auto,
    /// Always CPU frustum culling and direct draws, one call each.
    Cpu,
}

/// Renderer limits.
#[derive(Clone, Copy, Debug)]
pub struct VoxelRendererConfig {
    /// Bytes per geometry page (one buffer each; a chunk must fit one page).
    /// Draws share a call only within a page. A pass in the game's own order
    /// changes page as often as its chunks do, unless its programs allow
    /// [`any_order`](crate::VoxelProgram::any_order).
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
    ///
    /// [`VoxelRenderer::upload_encoded`]: crate::VoxelRenderer::upload_encoded
    pub face_groups: bool,
    /// Collect the geometry and light of chunks until the game calls
    /// [`VoxelRenderer::encode_uploads`], for a game that submits on another
    /// thread than it uploads on. By default each upload goes to the queue at
    /// once, and waits while another thread submits. Default `false`.
    ///
    /// [`VoxelRenderer::encode_uploads`]: crate::VoxelRenderer::encode_uploads
    pub staged_uploads: bool,
}

impl Default for VoxelRendererConfig {
    fn default() -> Self {
        Self {
            page_bytes: 32 << 20,
            max_lights: 64,
            cull: CullMode::Auto,
            face_groups: false,
            staged_uploads: false,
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
/// `custom_flat` (flat); both default to zero. `instances[instance].user` is
/// the [`user`](crate::EncodedLayer::user) value of the draw. Light per cell
/// ([`VoxelRenderer::set_chunk_light`]) goes into `light` afterwards, unless
/// the WGSL has `const CUSTOM_READS_CELLS: bool = true;` and the function
/// calls `cell_light` itself. Smooth (surface-net)
/// geometry keeps its built-in format.
///
/// [`VoxelRenderer::set_chunk_light`]: crate::VoxelRenderer::set_chunk_light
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
///
/// [`VoxelRenderer::set_grid_look`]: crate::VoxelRenderer::set_grid_look
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLook {
    /// See [`VoxelShading::ao_strength`].
    pub ao_strength: f32,
    /// See [`VoxelShading::sky_brightness`].
    pub sky_brightness: f32,
    /// See [`VoxelShading::min_light`].
    pub min_light: f32,
    /// Whether it is in [`VoxelRenderer::prepare_depth`].
    ///
    /// [`VoxelRenderer::prepare_depth`]: crate::VoxelRenderer::prepare_depth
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
    pub(crate) fn packed(look: Option<Self>) -> [f32; 4] {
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
    ///
    /// [`VoxelRenderer::translucent_chunks`]: crate::VoxelRenderer::translucent_chunks
    pub translucent_order: Option<Vec<ChunkKey>>,
    /// Sort the translucent quads of each chunk for this camera (default
    /// `true`) and send the new orders. Turn it off for a second, small picture:
    /// it then takes the orders of the camera before it. Otherwise two cameras
    /// of one frame sort and send the quads that they see from other sides again
    /// and again.
    pub sort_translucent: bool,
    pub overlays: Vec<OverlayBox>,
    /// A normal G-buffer ([`GBUFFER_FORMAT`], frame-sized) written beside
    /// colour by opaque and cutout geometry: the world-space normal in
    /// `rgb` and 1 in `a`. Cleared to zero when colour is cleared;
    /// translucent geometry and overlays leave it unchanged.
    ///
    /// [`GBUFFER_FORMAT`]: crate::GBUFFER_FORMAT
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
/// geometry or [set for its cells](crate::VoxelRenderer::set_chunk_light).
/// `surface_light` is the one to use: it is right for the spot being drawn
/// on merged faces too, has the color of block light, and counts the light
/// and shade of other grids there, such as ships
/// ([`VoxelRenderer::set_light_reaches`]). `in.light` is what the grid itself
/// has at the vertices. The `LAYER` override is 0 (solid), 1 (cutout) or 2
/// (translucent, alpha blended).
///
/// [`VoxelRenderer::set_light_reaches`]: crate::VoxelRenderer::set_light_reaches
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
            sort_translucent: true,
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
    /// [Clusters](crate::EncodedLayer::clusters) left out on the CPU. Those
    /// that the graphics card leaves out are not known here, and
    /// [`triangles`](Self::triangles) still counts them.
    pub clusters_culled: usize,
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
    /// Records drawn together with the one before them, because their geometry
    /// follows it in the page and nothing else differs. This many plus
    /// `batched_draws` and `direct_draws` are the records that were drawn.
    pub joined_draws: usize,
    /// Draws taken over from the last pass with the same label because their
    /// steps, programs and chunks are the same
    /// ([`VoxelGeometryPass::sequence`]): they cost next to no CPU time.
    ///
    /// [`VoxelGeometryPass::sequence`]: crate::VoxelGeometryPass::sequence
    pub reused_draws: usize,
    pub resorted_chunks: usize,
    /// Records skipped by a [`VoxelRenderer::set_visible_chunks`] filter.
    ///
    /// [`VoxelRenderer::set_visible_chunks`]: crate::VoxelRenderer::set_visible_chunks
    pub occlusion_culled: usize,
    /// Face-direction groups skipped on the CPU because none of their
    /// faces can face the camera ([`VoxelPassOptions::face_groups`]); the
    /// GPU-culled path skips them in its cull pass instead.
    pub facing_culled: usize,
    /// Bind groups made for [`VoxelGeometryPass::bindings`]: 0 in a steady
    /// frame.
    ///
    /// [`VoxelGeometryPass::bindings`]: crate::VoxelGeometryPass::bindings
    pub bind_groups_created: usize,
    /// Pipelines that had to be made for this pass, which can take long: 0 in
    /// a steady frame. To make those of a [`VoxelGeometryPass`] ahead of time
    /// see [`VoxelRenderer::pipeline_build`].
    ///
    /// [`VoxelGeometryPass`]: crate::VoxelGeometryPass
    /// [`VoxelRenderer::pipeline_build`]: crate::VoxelRenderer::pipeline_build
    pub pipelines_created: usize,
    /// Bytes that the pass copied to buffers before it draws. With 0 it
    /// recorded no copy at all.
    pub upload_bytes: usize,
}

/// What geometry takes of the GPU's memory, in bytes
/// ([`VoxelRenderer::geometry_memory`]).
///
/// [`VoxelRenderer::geometry_memory`]: crate::VoxelRenderer::geometry_memory
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeometryMemory {
    /// Geometry, including what waits.
    pub used: u64,
    /// Geometry that was removed or replaced and that the GPU may still read.
    pub waiting: u64,
    /// The pages that all of it lies in.
    pub held: u64,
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
