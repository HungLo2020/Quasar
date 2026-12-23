//! Data-defined pass pipelines ("shader packs").
//!
//! A [`PipelineDesc`] (JSON) names intermediate render targets, parameter
//! buffers, images, options and an ordered list of passes. The game draws
//! its scene into the pipeline's scene target ([`DataPipeline::scene_target`],
//! colour plus a sampleable depth); [`DataPipeline::run`] then runs every
//! enabled pass in order, each reading named textures and writing named
//! targets, the last one writing `output` (the frame). A game can load a
//! different look, or a player's shader pack, without changing its
//! renderer.
//!
//! # Passes
//!
//! A full-screen pass's WGSL gets a prelude: the [`PostInputs`] uniform as
//! `quasar`, samplers `quasar_sampler` (linear, clamp),
//! `quasar_repeat_sampler` (linear, repeat) and `quasar_point_sampler`
//! (nearest, clamp), a full-screen vertex stage (`QuasarVertex` with `uv`),
//! one texture per input under the input's name (`scene`, `depth` as
//! `texture_depth_2d`, an image, or a target), one `vec4` array uniform per
//! parameter buffer (`params.v[0]`) and one constant per option. It
//! supplies `@fragment fn fs(in: QuasarVertex)` returning `@location(0)`,
//! or with several `outputs` (multiple render targets) a struct with one
//! `@location(i)` per output in order.
//!
//! A **compute pass** (`"compute": {}`) supplies `@compute
//! @workgroup_size(QUASAR_WORKGROUP_X, QUASAR_WORKGROUP_Y) fn cs(...)`; its
//! outputs are write-only storage textures under their names
//! (`texture_storage_2d<format, write>`). By default it runs one invocation
//! per texel of its first output.
//!
//! # Targets
//!
//! Each target has a format, a size relative to the frame (`scale`) or a
//! fixed `size`, a clear rule (cleared to `clear_color` before each
//! full-screen pass that writes it, or `keep` its contents; a compute pass
//! leaves the texels it doesn't write as they were), optional `mipmaps` (the chain is
//! rebuilt after each pass that writes it) and optional `ping_pong`: two
//! copies, where a pass reads the latest copy and writes the other, and the
//! engine flips them after the pass. A ping-pong target may be read by the
//! pass that writes it, and keeps the latest copy across frames (temporal
//! accumulation reads last frame's result).
//!
//! # Images, options and conditions
//!
//! `images` are textures loaded from the pack (noise, colour lookup
//! tables), read by name. `options` are values the player toggles
//! ([`DataPipeline::set_option`]); shaders see each as a WGSL constant, and
//! a pass with a `condition` (`"bloom"`, `"!bloom"`, `"quality >= 2"`)
//! runs only while it holds. A pass that does not run leaves its targets
//! as they were.
//!
//! # Shadow map and G-buffers
//!
//! A pipeline can also ask for a **shadow map** (`"shadow"`: a sun depth
//! map the game draws with [`DataPipeline::shadow_map`]'s matrix, read by
//! passes as the `shadow` input with the prelude's `quasar_shadow(position,
//! bias)`) and **G-buffers** (`"gbuffers"`: extra scene attachments the
//! game's renderer writes beside colour, such as `normal`, read under their
//! names).
//!
//! # Geometry programs
//!
//! `programs` hand renderers the pack's own shaders for each kind of scene
//! draw (see [`DRAW_KINDS`]), so G-buffer contents are pack-defined rather
//! than renderer-defined. Each program names the G-buffers it writes, in
//! `@location` order after the scene colour at `@location(0)`.
//! [`DataPipeline::geometry_program`] returns the WGSL (with the option
//! constants) and the attachments; renderers that support programs
//! (`quasar-render-voxel`'s `VoxelPassOptions::programs`,
//! `quasar-render-3d`'s `LitRenderState3D::set_program_outputs` with a
//! `with_fragment_shader` program) document the inputs
//! (the vertex contract) their programs receive.
//!
//! With a [`crate::Composer`], [`crate::Composer::set_post`] routes every
//! feature into the scene target and runs the pipeline after them.
use crate::mips::MipBuilder;
use quasar_frame::RenderTarget;
use std::collections::BTreeMap;
use vulkanic_gal::*;

mod compile;
mod desc;
mod pictures;
mod run;
mod shadow;

use desc::Condition;
pub use desc::{
    BufferDesc, ComputeDesc, DRAW_KINDS, FORMATS, GbufferDesc, ImageDesc, OptionDesc, OptionValue,
    PIPELINE_FORMAT, PassDesc, PipelineDesc, ProgramDesc, ShaderDesc, ShadowDesc, TargetDesc,
};
pub use pictures::{ImageData, PackDir, PackFiles, Picture, decode_picture};
pub use run::PostProcess;
pub use shadow::{ShadowMap, shadow_view_projection};

/// Per-frame values every pass sees as `quasar`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostInputs {
    /// Seconds since start.
    pub time: f32,
    pub frame: u32,
    /// Column-major inverse view-projection (for rebuilding positions from
    /// depth).
    pub inverse_view_projection: [[f32; 4]; 4],
    pub camera_position: [f32; 3],
    /// Direction toward the sun.
    pub sun_direction: [f32; 3],
}

impl Default for PostInputs {
    fn default() -> Self {
        Self {
            time: 0.0,
            frame: 0,
            inverse_view_projection: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            camera_position: [0.0; 3],
            sun_direction: [0.0, 1.0, 0.0],
        }
    }
}

/// One copy of a target: the texture, a view of every level (for reading)
/// and one view per level (for writing).
struct Copy {
    view: TextureView,
    levels: Vec<TextureView>,
}

struct Target {
    desc: TargetDesc,
    format: TextureFormat,
    /// Written by a compute pass.
    storage: bool,
    /// Width, height and the copies (two for ping-pong).
    copies: Option<(u32, u32, Vec<Copy>)>,
    /// The copy holding the latest contents.
    current: usize,
}

struct Pass {
    desc: PassDesc,
    /// Pack source and the generated bindings (recompiled when options
    /// change).
    source: String,
    bindings: String,
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    module: Option<ShaderModule>,
    condition: Option<Condition>,
    render: Vec<(Vec<TextureFormat>, RenderPipeline)>,
    compute: Option<ComputePipeline>,
}

/// Scene colour and depth the game draws into.
struct Scene {
    width: u32,
    height: u32,
    format: TextureFormat,
    target: RenderTarget,
    gbuffers: Vec<TextureView>,
}

/// A pack's geometry program for one draw kind, ready for a renderer
/// ([`DataPipeline::geometry_program`]).
#[derive(Clone, Debug)]
pub struct GeometryProgram {
    pub kind: String,
    /// The pack's WGSL, after the option constants.
    pub source: String,
    /// Attachments after the scene colour, in `@location` order from 1:
    /// G-buffer name, view and format.
    pub outputs: Vec<(String, TextureView, TextureFormat)>,
}

/// A loaded, compiled pipeline.
pub struct DataPipeline {
    desc: PipelineDesc,
    targets: Vec<Target>,
    buffers: BTreeMap<String, Buffer>,
    images: BTreeMap<String, TextureView>,
    programs: BTreeMap<String, String>,
    passes: Vec<Pass>,
    inputs: Buffer,
    samplers: [Sampler; 3],
    shadow_sampler: Sampler,
    mips: MipBuilder,
    shadow: Option<TextureView>,
    scene: Option<Scene>,
    options_dirty: bool,
    /// Values for the next run.
    pub post_inputs: PostInputs,
}
