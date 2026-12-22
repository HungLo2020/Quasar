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
//! fixed `size`, a clear rule (cleared to `clear_color` before each pass
//! that writes it, or `keep` its contents), optional `mipmaps` (the chain is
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
use crate::{FeatureContext, FeatureOutput, FeatureStats};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, error, texture_2d};
use quasar_math::{DMat4, DVec3, Mat4};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use vulkanic_gal::*;

/// Pipeline file format version.
pub const PIPELINE_FORMAT: u32 = 1;

/// Draw kinds renderers look programs up by. Games may use other kinds of
/// their own; these are the shared names.
pub const DRAW_KINDS: [&str; 8] = [
    "terrain_solid",
    "terrain_cutout",
    "terrain_translucent",
    "entities",
    "hand",
    "sky",
    "weather",
    "shadow",
];

/// An intermediate render target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetDesc {
    pub name: String,
    /// See [`FORMATS`].
    #[serde(default = "default_format")]
    pub format: String,
    /// Size relative to the frame (ignored with `size`).
    #[serde(default = "one")]
    pub scale: f32,
    /// A fixed size in texels instead of one relative to the frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
    /// Keep the contents when a pass writes it, instead of clearing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep: bool,
    /// What a pass that writes it clears it to first (default black).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_color: Option<[f32; 4]>,
    /// A full mip chain, rebuilt after each pass that writes it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mipmaps: bool,
    /// Two copies flipped after each pass that writes it (see the module
    /// docs).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ping_pong: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_format() -> String {
    "rgba16float".into()
}
fn one() -> f32 {
    1.0
}

/// A uniform buffer of parameters, padded to `vec4`s.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BufferDesc {
    pub name: String,
    pub values: Vec<f32>,
}

/// Where a pass's WGSL comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShaderDesc {
    /// WGSL text.
    Source(String),
    /// A file relative to the pipeline file.
    Path(String),
}

/// How a compute pass is dispatched.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ComputeDesc {
    /// The shader's work-group size, as `QUASAR_WORKGROUP_X`/`_Y`
    /// (default 8 x 8).
    #[serde(default = "workgroup")]
    pub workgroup: [u32; 2],
    /// Work groups to dispatch; default: enough to cover the first output
    /// one invocation per texel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<[u32; 3]>,
}

fn workgroup() -> [u32; 2] {
    [8, 8]
}

/// One pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PassDesc {
    pub name: String,
    pub shader: ShaderDesc,
    /// Textures read: `scene`, `depth`, `shadow`, a G-buffer, an image or a
    /// target.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Parameter buffers bound.
    #[serde(default)]
    pub buffers: Vec<String>,
    /// A target name, or `output` for the frame (one output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Several targets written at once (`@location(0)`, `@location(1)`,
    /// ...). Use either this or `output`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    /// A compute pass instead of a full-screen one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute: Option<ComputeDesc>,
    /// Run only while this holds: `option`, `!option` or
    /// `option <op> number` with `==`, `!=`, `<`, `<=`, `>`, `>=`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

impl PassDesc {
    /// The targets this pass writes, in `@location` order.
    pub fn written(&self) -> Vec<&str> {
        match &self.output {
            Some(output) => vec![output.as_str()],
            None => self.outputs.iter().map(String::as_str).collect(),
        }
    }
}

/// A sun shadow map: an orthographic depth map centred on the camera.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadowDesc {
    /// Texels per side (64..=8192).
    #[serde(default = "shadow_size")]
    pub size: u32,
    /// Half the covered width, in world units.
    #[serde(default = "shadow_extent")]
    pub extent: f32,
    /// Depth range along the sun direction, centred on the camera.
    #[serde(default = "shadow_depth")]
    pub depth: f32,
}

impl Default for ShadowDesc {
    fn default() -> Self {
        Self {
            size: shadow_size(),
            extent: shadow_extent(),
            depth: shadow_depth(),
        }
    }
}

fn shadow_size() -> u32 {
    2048
}
fn shadow_extent() -> f32 {
    48.0
}
fn shadow_depth() -> f32 {
    192.0
}

/// An extra scene attachment the game's renderer writes beside colour,
/// at the frame's size. By convention `normal` (`rgba16float`) holds the
/// world-space normal in `rgb` and 1 in `a` where geometry was drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GbufferDesc {
    pub name: String,
    /// See [`FORMATS`].
    #[serde(default = "default_format")]
    pub format: String,
}

/// A texture loaded from the pack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageDesc {
    pub name: String,
    /// A PNG relative to the pipeline file.
    pub path: String,
    /// Colour data stored as sRGB (decoded to linear when sampled).
    #[serde(default, skip_serializing_if = "is_false")]
    pub srgb: bool,
}

/// An option's value: a switch or a number.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Number(f32),
}

impl OptionValue {
    fn number(self) -> f32 {
        match self {
            OptionValue::Bool(b) => f32::from(u8::from(b)),
            OptionValue::Number(n) => n,
        }
    }
}

/// A player-facing option: shaders see it as a constant, and pass
/// conditions test it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OptionDesc {
    pub name: String,
    /// The default value.
    pub value: OptionValue,
}

/// A pack's shader for one kind of scene draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProgramDesc {
    /// The draw kind (see [`DRAW_KINDS`]).
    pub kind: String,
    pub shader: ShaderDesc,
    /// G-buffers written after the scene colour, in `@location` order from
    /// 1.
    #[serde(default)]
    pub outputs: Vec<String>,
}

/// A pipeline file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipelineDesc {
    pub format: u32,
    pub name: String,
    /// Scene colour format (`rgba8unorm` or `rgba16float`; default: the
    /// frame's format).
    #[serde(default)]
    pub scene_format: Option<String>,
    #[serde(default)]
    pub targets: Vec<TargetDesc>,
    #[serde(default)]
    pub buffers: Vec<BufferDesc>,
    /// A sun shadow map passes read as `shadow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowDesc>,
    /// Extra scene attachments passes read by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gbuffers: Vec<GbufferDesc>,
    /// Textures loaded from the pack.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageDesc>,
    /// Player-facing options.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionDesc>,
    /// Geometry programs by draw kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<ProgramDesc>,
    pub passes: Vec<PassDesc>,
}

/// Target and G-buffer formats a pipeline may name. Formats marked
/// storable can be written by compute passes.
pub const FORMATS: [(&str, bool); 10] = [
    ("rgba8unorm", true),
    ("rgba8unorm_srgb", false),
    ("rgba16float", true),
    ("rgba32float", true),
    ("r32float", true),
    ("rg32float", true),
    ("r16float", false),
    ("rg16float", false),
    ("r8unorm", false),
    ("rgb10a2unorm", false),
];

/// A pass condition, parsed.
#[derive(Clone, Debug, PartialEq)]
struct Condition {
    option: String,
    negate: bool,
    compare: Option<(String, f32)>,
}

fn parse_condition(text: &str) -> GraphicsResult<Condition> {
    let text = text.trim();
    for op in ["==", "!=", "<=", ">=", "<", ">"] {
        if let Some((left, right)) = text.split_once(op) {
            let option = left.trim().to_owned();
            ident(&option)?;
            let value: f32 = right
                .trim()
                .parse()
                .map_err(|_| error(format!("condition {text:?}: {right:?} is not a number")))?;
            return Ok(Condition {
                option,
                negate: false,
                compare: Some((op.to_owned(), value)),
            });
        }
    }
    let (negate, option) = match text.strip_prefix('!') {
        Some(rest) => (true, rest.trim()),
        None => (false, text),
    };
    ident(option)?;
    Ok(Condition {
        option: option.to_owned(),
        negate,
        compare: None,
    })
}

impl Condition {
    fn holds(&self, value: OptionValue) -> bool {
        let v = value.number();
        let held = match &self.compare {
            None => v != 0.0,
            Some((op, n)) => match op.as_str() {
                "==" => v == *n,
                "!=" => v != *n,
                "<" => v < *n,
                "<=" => v <= *n,
                ">" => v > *n,
                _ => v >= *n,
            },
        };
        held != self.negate
    }
}

impl PipelineDesc {
    pub fn from_json(text: &str) -> GraphicsResult<Self> {
        serde_json::from_str(text).map_err(|e| error(format!("pipeline: {e}")))
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("pipeline serializes")
    }

    /// Checks names, references and order.
    pub fn validate(&self) -> GraphicsResult<()> {
        if self.format != PIPELINE_FORMAT {
            return Err(error(format!(
                "pipeline format {} is not {PIPELINE_FORMAT}",
                self.format
            )));
        }
        let mut taken: Vec<String> = [
            "scene",
            "depth",
            "output",
            "shadow",
            "quasar",
            "quasar_sampler",
            "quasar_repeat_sampler",
            "quasar_point_sampler",
            "quasar_shadow_sampler",
        ]
        .map(str::to_owned)
        .to_vec();
        let claim = |name: &str, taken: &mut Vec<String>| -> GraphicsResult<()> {
            ident(name)?;
            if taken.iter().any(|n| n == name) {
                return Err(error(format!("duplicate or reserved name {name}")));
            }
            taken.push(name.to_owned());
            Ok(())
        };
        // Readable before any pass runs.
        let mut readable = vec!["scene".to_owned(), "depth".to_owned()];
        if let Some(shadow) = &self.shadow {
            if !(64..=8192).contains(&shadow.size) {
                return Err(error("shadow: size must be in 64..=8192"));
            }
            if !(shadow.extent > 0.0 && shadow.depth > 0.0) {
                return Err(error("shadow: extent and depth must be positive"));
            }
            readable.push("shadow".to_owned());
        }
        for g in &self.gbuffers {
            claim(&g.name, &mut taken)?;
            format(&g.format)?;
            readable.push(g.name.clone());
        }
        for image in &self.images {
            claim(&image.name, &mut taken)?;
            if image.path.is_empty() {
                return Err(error(format!("image {}: no path", image.name)));
            }
            readable.push(image.name.clone());
        }
        for t in &self.targets {
            claim(&t.name, &mut taken)?;
            format(&t.format)?;
            match t.size {
                Some([w, h]) if w == 0 || h == 0 || w > 16384 || h > 16384 => {
                    return Err(error(format!("target {}: size must be 1..=16384", t.name)));
                }
                Some(_) => {}
                None if !(t.scale > 0.0 && t.scale <= 4.0) => {
                    return Err(error(format!("target {}: scale must be in (0, 4]", t.name)));
                }
                None => {}
            }
            if t.clear_color
                .is_some_and(|c| c.iter().any(|v| !v.is_finite()))
            {
                return Err(error(format!("target {}: clear colour", t.name)));
            }
            if t.ping_pong {
                readable.push(t.name.clone());
            }
        }
        for b in &self.buffers {
            claim(&b.name, &mut taken)?;
            if b.values.is_empty() || b.values.len() > 256 {
                return Err(error(format!("buffer {}: 1..=256 values", b.name)));
            }
        }
        for o in &self.options {
            claim(&o.name, &mut taken)?;
            if !o.value.number().is_finite() {
                return Err(error(format!("option {}: not finite", o.name)));
            }
        }
        if let Some(f) = &self.scene_format {
            format(f)?;
        }
        let mut kinds = Vec::new();
        for program in &self.programs {
            ident(&program.kind)?;
            if kinds.contains(&program.kind) {
                return Err(error(format!("two programs for {}", program.kind)));
            }
            kinds.push(program.kind.clone());
            for (i, output) in program.outputs.iter().enumerate() {
                if !self.gbuffers.iter().any(|g| g.name == *output) {
                    return Err(error(format!(
                        "program {}: output {output} is not a G-buffer",
                        program.kind
                    )));
                }
                if program.outputs[..i].contains(output) {
                    return Err(error(format!(
                        "program {}: writes {output} twice",
                        program.kind
                    )));
                }
            }
            if program.outputs.len() > 7 {
                return Err(error(format!(
                    "program {}: at most 7 outputs",
                    program.kind
                )));
            }
        }
        if self.passes.is_empty() {
            return Err(error("a pipeline needs at least one pass"));
        }
        for (i, p) in self.passes.iter().enumerate() {
            let last = i + 1 == self.passes.len();
            let written = p.written();
            if p.output.is_some() == !p.outputs.is_empty() {
                return Err(error(format!(
                    "pass {}: give either output or outputs",
                    p.name
                )));
            }
            if written.len() > 8 {
                return Err(error(format!("pass {}: at most 8 outputs", p.name)));
            }
            if (written.first() == Some(&"output")) != last
                || written.iter().skip(1).any(|w| *w == "output")
            {
                return Err(error(format!(
                    "pass {}: only the last pass writes output, and it must (first)",
                    p.name
                )));
            }
            if let Some(condition) = &p.condition {
                let c = parse_condition(condition)?;
                if !self.options.iter().any(|o| o.name == c.option) {
                    return Err(error(format!(
                        "pass {}: condition names unknown option {}",
                        p.name, c.option
                    )));
                }
                if last {
                    return Err(error(format!(
                        "pass {}: the last pass writes the frame and can't be conditional",
                        p.name
                    )));
                }
            }
            if let Some(compute) = &p.compute {
                if last {
                    return Err(error(format!(
                        "pass {}: the last pass must be a full-screen pass",
                        p.name
                    )));
                }
                if compute.workgroup.iter().any(|v| *v == 0 || *v > 256)
                    || compute.workgroup[0] * compute.workgroup[1] > 256
                {
                    return Err(error(format!("pass {}: work group size", p.name)));
                }
                if compute.groups.is_some_and(|g| g.contains(&0)) {
                    return Err(error(format!("pass {}: zero work groups", p.name)));
                }
            }
            for (k, output) in written.iter().enumerate() {
                if *output == "output" {
                    continue;
                }
                let Some(target) = self.targets.iter().find(|t| t.name == *output) else {
                    return Err(error(format!("pass {}: unknown target {output}", p.name)));
                };
                if written[..k].contains(output) {
                    return Err(error(format!("pass {}: writes {output} twice", p.name)));
                }
                if p.compute.is_some()
                    && !FORMATS
                        .iter()
                        .any(|(f, storable)| *f == target.format && *storable)
                {
                    return Err(error(format!(
                        "pass {}: compute can't write {} ({})",
                        p.name, output, target.format
                    )));
                }
                if p.inputs.contains(&output.to_string()) && !target.ping_pong {
                    return Err(error(format!(
                        "pass {}: reads its own output (make {output} ping_pong)",
                        p.name
                    )));
                }
            }
            for input in &p.inputs {
                if !readable.contains(input) {
                    return Err(error(format!(
                        "pass {}: input {input} is not scene, depth, shadow, a G-buffer, an image or an earlier target",
                        p.name
                    )));
                }
            }
            for b in &p.buffers {
                if !self.buffers.iter().any(|d| d.name == *b) {
                    return Err(error(format!("pass {}: unknown buffer {b}", p.name)));
                }
            }
            for w in written {
                if !readable.iter().any(|r| r == w) {
                    readable.push(w.to_owned());
                }
            }
        }
        Ok(())
    }
}

fn ident(name: &str) -> GraphicsResult<()> {
    let mut chars = name.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(error(format!("{name:?} is not a lowercase identifier")))
    }
}

fn format(name: &str) -> GraphicsResult<TextureFormat> {
    Ok(match name {
        "rgba8unorm" => TextureFormat::Rgba8Unorm,
        "rgba8unorm_srgb" => TextureFormat::Rgba8UnormSrgb,
        "rgba16float" => TextureFormat::Rgba16Float,
        "rgba32float" => TextureFormat::Rgba32Float,
        "r32float" => TextureFormat::R32Float,
        "rg32float" => TextureFormat::Rg32Float,
        "r16float" => TextureFormat::R16Float,
        "rg16float" => TextureFormat::Rg16Float,
        "r8unorm" => TextureFormat::R8Unorm,
        "rgb10a2unorm" => TextureFormat::Rgb10a2Unorm,
        other => return Err(error(format!("unknown target format {other}"))),
    })
}

fn format_of(name: &str) -> GraphicsResult<TextureFormat> {
    format(name)
}

/// The WGSL name of a storage texture format.
fn storage_format(format: TextureFormat) -> &'static str {
    match format {
        TextureFormat::Rgba8Unorm => "rgba8unorm",
        TextureFormat::Rgba16Float => "rgba16float",
        TextureFormat::Rgba32Float => "rgba32float",
        TextureFormat::R32Float => "r32float",
        _ => "rg32float",
    }
}

/// Whether textures of this format can be sampled with filtering.
fn filterable(format: TextureFormat) -> bool {
    !matches!(
        format,
        TextureFormat::R32Float | TextureFormat::Rg32Float | TextureFormat::Rgba32Float
    )
}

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

/// Declared after the bindings of passes that read `shadow`.
const SHADOW_HELPER: &str = r#"
// Light reaching a camera-relative position (1 = lit, 0 = shadowed), 3x3
// PCF; `bias` is in shadow depth units. Outside the map counts as lit.
fn quasar_shadow(position: vec3<f32>, bias: f32) -> f32 {
    let clip = quasar.shadow_view_projection * vec4<f32>(position, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0 || ndc.z > 1.0) {
        return 1.0;
    }
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let offset = vec2<f32>(f32(x), f32(y)) * quasar.shadow.y;
            lit += textureSampleCompareLevel(shadow, quasar_shadow_sampler, uv + offset, ndc.z - bias);
        }
    }
    return lit / 9.0;
}
"#;

const INPUTS_BYTES: u64 = 16 * 2 + 64 + 16 * 2 + 64 + 16;

/// The sun shadow map of a pipeline with a `shadow` section.
#[derive(Clone, Debug)]
pub struct ShadowMap {
    /// `Depth32Float`, `size`² texels: draw casters into it, cleared to 1.
    pub view: TextureView,
    pub size: u32,
    /// World space to shadow clip space (depth 0..1).
    pub view_projection: DMat4,
}

/// The sun's world view-projection for `shadow` around `camera`, with its
/// centre snapped to whole texels so the map does not shimmer as the camera
/// moves. `sun` points toward the sun.
pub fn shadow_view_projection(shadow: &ShadowDesc, camera: DVec3, sun: DVec3) -> DMat4 {
    let sun = if sun.length_squared() > 0.0 {
        sun.normalize()
    } else {
        DVec3::Y
    };
    let up = if sun.y.abs() > 0.99 {
        DVec3::Z
    } else {
        DVec3::Y
    };
    // Rotation only, so snapping happens on a grid fixed in the world.
    let view = quasar_math::glam::dcamera::rh::view::look_at_mat4(DVec3::ZERO, -sun, up);
    let p = view.transform_point3(camera);
    let extent = f64::from(shadow.extent);
    let texel = 2.0 * extent / f64::from(shadow.size);
    let (x, y) = ((p.x / texel).floor() * texel, (p.y / texel).floor() * texel);
    let half = f64::from(shadow.depth) / 2.0;
    let projection = quasar_math::glam::dcamera::rh::proj::directx::orthographic(
        x - extent,
        x + extent,
        y - extent,
        y + extent,
        -p.z - half,
        -p.z + half,
    );
    projection * view
}

const PRELUDE: &str = r#"
struct QuasarInputs {
    // width, height, 1/width, 1/height
    resolution: vec4<f32>,
    // seconds, frame, 0, 0
    time: vec4<f32>,
    inverse_view_projection: mat4x4<f32>,
    camera: vec4<f32>,
    sun: vec4<f32>,
    // Camera-relative position to shadow clip space.
    shadow_view_projection: mat4x4<f32>,
    // size, 1/size, extent, 1 if the pipeline has a shadow map
    shadow: vec4<f32>,
};
struct QuasarVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};
@group(0) @binding(0) var<uniform> quasar: QuasarInputs;
@group(0) @binding(1) var quasar_sampler: sampler;
@group(0) @binding(2) var quasar_repeat_sampler: sampler;
@group(0) @binding(3) var quasar_point_sampler: sampler;
@vertex
fn quasar_fullscreen(@builtin(vertex_index) i: u32) -> QuasarVertex {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: QuasarVertex;
    out.position = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(p.x, 1.0 - p.y);
    return out;
}
// World position of a uv and a depth (0..1).
fn quasar_world(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let w = quasar.inverse_view_projection * clip;
    return w.xyz / w.w;
}
"#;

/// First binding after the uniform and the three samplers.
const FIRST_BINDING: u32 = 4;

/// Builds each level of a mip chain from the one above (2x2 average).
const DOWNSAMPLE: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(src));
    let base = vec2<i32>(position.xy) * 2;
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            sum += textureLoad(src, min(base + vec2<i32>(x, y), size - 1), 0);
        }
    }
    return sum * 0.25;
}
"#;

/// The option constants every pass and program sees.
fn option_constants(options: &[OptionDesc]) -> String {
    let mut out = String::new();
    for o in options {
        match o.value {
            OptionValue::Bool(b) => out.push_str(&format!("const {}: bool = {b};\n", o.name)),
            OptionValue::Number(n) => out.push_str(&format!("const {}: f32 = {n:?};\n", o.name)),
        }
    }
    out
}

/// A pack image, decoded to RGBA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows top to bottom.
    pub rgba: Vec<u8>,
}

/// Reads a pack's files: shaders by path, and images.
pub trait PackFiles {
    fn shader(&self, path: &str) -> GraphicsResult<String>;
    fn image(&self, path: &str) -> GraphicsResult<ImageData>;
}

/// Pack files in a directory (images are PNG).
pub struct PackDir(pub std::path::PathBuf);

impl PackFiles for PackDir {
    fn shader(&self, path: &str) -> GraphicsResult<String> {
        std::fs::read_to_string(self.0.join(path))
            .map_err(|e| error(format!("read shader {path}: {e}")))
    }
    fn image(&self, path: &str) -> GraphicsResult<ImageData> {
        let (width, height, rgba) = read_picture(&self.0.join(path)).map_err(error)?;
        Ok(ImageData {
            width,
            height,
            rgba,
        })
    }
}

/// Shaders from a function; no images.
struct ShaderFn<F>(F);

impl<F: Fn(&str) -> GraphicsResult<String>> PackFiles for ShaderFn<F> {
    fn shader(&self, path: &str) -> GraphicsResult<String> {
        (self.0)(path)
    }
    fn image(&self, path: &str) -> GraphicsResult<ImageData> {
        Err(error(format!(
            "image {path}: load the pipeline with DataPipeline::with_files to read images"
        )))
    }
}

/// A picture: its width, height and RGBA8 pixels.
type Picture = (u32, u32, Vec<u8>);

/// Pictures that a scene on its way will need.
#[cfg(feature = "standard")]
static AHEAD: quasar_components::assets::ReadAhead<Picture> =
    quasar_components::assets::ReadAhead::new(256);

/// The endings of what [`read_picture`] reads.
#[cfg(feature = "standard")]
pub(crate) const PICTURES: &[&str] = if cfg!(feature = "pictures") {
    &["png", "jpg", "jpeg", "webp", "gif", "bmp"]
} else {
    &["png"]
};

/// Reads a picture that [`read_picture`] will be asked for.
#[cfg(feature = "standard")]
pub(crate) fn read_picture_ahead(path: &Path) {
    AHEAD.read(path, |p| decode_picture(p).ok());
}

/// Reads a picture as RGBA8: a PNG and, with the feature `pictures`, what
/// `quasar-pictures` reads.
pub(crate) fn read_picture(path: &Path) -> Result<Picture, String> {
    #[cfg(feature = "standard")]
    if let Some(picture) = AHEAD.take(path) {
        return Ok(picture);
    }
    decode_picture(path)
}

fn decode_picture(path: &Path) -> Result<Picture, String> {
    #[cfg(feature = "pictures")]
    {
        let named = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let bytes = std::fs::read(path).map_err(|e| named(&e))?;
        if !bytes.starts_with(b"\x89PNG") {
            // More than any texture needs.
            let limit = 1024 * 1024 * 1024;
            let picture = quasar_pictures::decode(&bytes, limit).map_err(|e| named(&e))?;
            return Ok((picture.width, picture.height, picture.rgba));
        }
    }
    read_png(path)
}

fn read_png(path: &Path) -> Result<Picture, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let px = (info.width * info.height) as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..px * 4].to_vec(),
        png::ColorType::Rgb => buf[..px * 3]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf[..px * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => buf[..px].iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(format!("{}: unexpanded palette", path.display())),
    };
    Ok((info.width, info.height, rgba))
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
    downsample: Option<(ShaderModule, BindGroupLayout, PipelineLayout)>,
    downsample_pipelines: Vec<(TextureFormat, RenderPipeline)>,
    shadow: Option<TextureView>,
    scene: Option<Scene>,
    options_dirty: bool,
    /// Values for the next run.
    pub post_inputs: PostInputs,
}

fn uniform_entry(binding: u32) -> BindGroupLayoutEntry {
    layout_entry(
        binding,
        BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}

impl DataPipeline {
    /// Loads `path` (JSON); shader and image paths are relative to its
    /// folder.
    pub fn load(gpu: &Gpu, path: &Path) -> GraphicsResult<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| error(format!("read {}: {e}", path.display())))?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        Self::with_files(gpu, PipelineDesc::from_json(&text)?, &PackDir(dir))
    }

    /// Compiles `desc`; `load_shader` reads [`ShaderDesc::Path`] shaders.
    /// A pipeline with images needs [`with_files`](Self::with_files).
    pub fn new(
        gpu: &Gpu,
        desc: PipelineDesc,
        load_shader: impl Fn(&str) -> GraphicsResult<String>,
    ) -> GraphicsResult<Self> {
        Self::with_files(gpu, desc, &ShaderFn(load_shader))
    }

    /// Compiles `desc`, reading shaders and images through `files`.
    pub fn with_files(
        gpu: &Gpu,
        desc: PipelineDesc,
        files: &dyn PackFiles,
    ) -> GraphicsResult<Self> {
        desc.validate()?;
        let d = &gpu.device;
        let mut buffers = BTreeMap::new();
        for b in &desc.buffers {
            let buffer = d.create_buffer(&BufferDescriptor {
                label: Some(&b.name),
                size: (b.values.len().div_ceil(4) * 16) as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue.write_buffer(&buffer, 0, &vec4_bytes(&b.values));
            buffers.insert(b.name.clone(), buffer);
        }
        let mut images = BTreeMap::new();
        for image in &desc.images {
            let data = files.image(&image.path)?;
            if data.rgba.len() != (data.width * data.height * 4) as usize {
                return Err(error(format!("image {}: wrong byte count", image.name)));
            }
            let texture = texture_2d(
                d,
                &image.name,
                data.width,
                data.height,
                if image.srgb {
                    TextureFormat::Rgba8UnormSrgb
                } else {
                    TextureFormat::Rgba8Unorm
                },
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            )?;
            gpu.queue.write_texture(
                texture.as_image_copy(),
                &data.rgba,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(data.width * 4),
                    rows_per_image: Some(data.height),
                },
                texture.size(),
            );
            images.insert(image.name.clone(), texture.create_view(&Default::default()));
        }
        let targets = desc
            .targets
            .iter()
            .map(|t| {
                Ok(Target {
                    format: format(&t.format)?,
                    storage: desc
                        .passes
                        .iter()
                        .any(|p| p.compute.is_some() && p.written().contains(&t.name.as_str())),
                    desc: t.clone(),
                    copies: None,
                    current: 0,
                })
            })
            .collect::<GraphicsResult<Vec<_>>>()?;
        let mut programs = BTreeMap::new();
        for program in &desc.programs {
            let source = match &program.shader {
                ShaderDesc::Source(s) => s.clone(),
                ShaderDesc::Path(file) => files.shader(file)?,
            };
            programs.insert(program.kind.clone(), source);
        }
        let mut passes = Vec::new();
        for p in &desc.passes {
            let source = match &p.shader {
                ShaderDesc::Source(s) => s.clone(),
                ShaderDesc::Path(file) => files.shader(file)?,
            };
            let mut bindings = String::new();
            let mut entries = vec![
                uniform_entry(0),
                layout_entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
                layout_entry(2, BindingType::Sampler(SamplerBindingType::Filtering)),
                layout_entry(3, BindingType::Sampler(SamplerBindingType::Filtering)),
            ];
            let mut binding = FIRST_BINDING;
            for input in &p.inputs {
                let depth = input == "depth" || input == "shadow";
                bindings.push_str(&format!(
                    "@group(0) @binding({binding}) var {input}: {};\n",
                    if depth {
                        "texture_depth_2d"
                    } else {
                        "texture_2d<f32>"
                    }
                ));
                entries.push(layout_entry(
                    binding,
                    BindingType::Texture {
                        sample_type: if depth {
                            TextureSampleType::Depth
                        } else {
                            TextureSampleType::Float {
                                filterable: sample_filterable(&desc, input),
                            }
                        },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                ));
                binding += 1;
            }
            for b in &p.buffers {
                let n = desc
                    .buffers
                    .iter()
                    .find(|d| d.name == *b)
                    .map_or(1, |d| d.values.len().div_ceil(4));
                bindings.push_str(&format!(
                    "struct {b}_values {{ v: array<vec4<f32>, {n}> }};\n@group(0) @binding({binding}) var<uniform> {b}: {b}_values;\n"
                ));
                entries.push(uniform_entry(binding));
                binding += 1;
            }
            if let Some(compute) = &p.compute {
                bindings.push_str(&format!(
                    "const QUASAR_WORKGROUP_X: u32 = {}u;\nconst QUASAR_WORKGROUP_Y: u32 = {}u;\n",
                    compute.workgroup[0], compute.workgroup[1]
                ));
                for output in p.written() {
                    let target = targets
                        .iter()
                        .find(|t| t.desc.name == output)
                        .expect("validated target");
                    bindings.push_str(&format!(
                        "@group(0) @binding({binding}) var {output}_out: texture_storage_2d<{}, write>;\n",
                        storage_format(target.format)
                    ));
                    entries.push(layout_entry(
                        binding,
                        BindingType::StorageTexture {
                            access: StorageTextureAccess::WriteOnly,
                            format: target.format,
                            view_dimension: TextureViewDimension::D2,
                        },
                    ));
                    binding += 1;
                }
            }
            if p.inputs.iter().any(|i| i == "shadow") {
                bindings.push_str(&format!(
                    "@group(0) @binding({binding}) var quasar_shadow_sampler: sampler_comparison;\n{SHADOW_HELPER}"
                ));
                entries.push(layout_entry(
                    binding,
                    BindingType::Sampler(SamplerBindingType::Comparison),
                ));
            }
            let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some(&p.name),
                entries: &entries,
            });
            let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(&p.name),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            passes.push(Pass {
                desc: p.clone(),
                source,
                bindings,
                layout,
                pipeline_layout,
                module: None,
                condition: p.condition.as_deref().map(parse_condition).transpose()?,
                render: Vec::new(),
                compute: None,
            });
        }
        let inputs = d.create_buffer(&BufferDescriptor {
            label: Some("pipeline inputs"),
            size: INPUTS_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = |label, filter, address| {
            d.create_sampler(&SamplerDescriptor {
                label: Some(label),
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: match filter {
                    FilterMode::Linear => MipmapFilterMode::Linear,
                    FilterMode::Nearest => MipmapFilterMode::Nearest,
                },
                address_mode_u: address,
                address_mode_v: address,
                ..Default::default()
            })
        };
        let samplers = [
            sampler("pipeline", FilterMode::Linear, AddressMode::ClampToEdge),
            sampler("pipeline repeat", FilterMode::Linear, AddressMode::Repeat),
            sampler(
                "pipeline point",
                FilterMode::Nearest,
                AddressMode::ClampToEdge,
            ),
        ];
        let shadow_sampler = d.create_sampler(&SamplerDescriptor {
            label: Some("pipeline shadow"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::LessEqual),
            ..Default::default()
        });
        let mut pipeline = Self {
            desc,
            targets,
            buffers,
            images,
            programs,
            passes,
            inputs,
            samplers,
            shadow_sampler,
            downsample: None,
            downsample_pipelines: Vec::new(),
            shadow: None,
            scene: None,
            options_dirty: false,
            post_inputs: PostInputs::default(),
        };
        pipeline.compile(gpu)?;
        Ok(pipeline)
    }

    /// (Re)compiles every pass module with the current option values.
    fn compile(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let constants = option_constants(&self.desc.options);
        for pass in &mut self.passes {
            let module = quasar_frame::validation_scope(gpu, || {
                gpu.device.create_shader_module(ShaderModuleDescriptor {
                    label: Some(&pass.desc.name),
                    source: ShaderSource::Wgsl(
                        format!("{PRELUDE}{constants}{}\n{}", pass.bindings, pass.source).into(),
                    ),
                })
            })
            .map_err(|e| error(format!("pass {}: {e}", pass.desc.name)))?;
            pass.module = Some(module);
            pass.render.clear();
            pass.compute = None;
        }
        self.options_dirty = false;
        Ok(())
    }

    pub fn desc(&self) -> &PipelineDesc {
        &self.desc
    }

    /// Pass names in order.
    pub fn pass_names(&self) -> Vec<&str> {
        self.passes.iter().map(|p| p.desc.name.as_str()).collect()
    }

    /// Names of the passes that run with the current options.
    pub fn enabled_passes(&self) -> Vec<&str> {
        self.passes
            .iter()
            .filter(|p| self.pass_enabled(p))
            .map(|p| p.desc.name.as_str())
            .collect()
    }

    fn pass_enabled(&self, pass: &Pass) -> bool {
        pass.condition
            .as_ref()
            .is_none_or(|c| self.option(&c.option).is_some_and(|value| c.holds(value)))
    }

    /// An option's current value.
    pub fn option(&self, name: &str) -> Option<OptionValue> {
        self.desc
            .options
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.value)
    }

    /// Sets an option (same kind as its default: switch or number). Passes
    /// are recompiled with the new constant on the next run; geometry
    /// programs see it from the next [`geometry_program`](Self::geometry_program).
    pub fn set_option(&mut self, name: &str, value: OptionValue) -> GraphicsResult<()> {
        let option = self
            .desc
            .options
            .iter_mut()
            .find(|o| o.name == name)
            .ok_or_else(|| error(format!("no pipeline option {name}")))?;
        let same_kind = matches!(
            (option.value, value),
            (OptionValue::Bool(_), OptionValue::Bool(_))
                | (OptionValue::Number(_), OptionValue::Number(_))
        );
        if !same_kind || !value.number().is_finite() {
            return Err(error(format!("option {name}: wrong kind of value")));
        }
        if option.value != value {
            option.value = value;
            self.options_dirty = true;
        }
        Ok(())
    }

    /// Replaces a parameter buffer's values (same length).
    pub fn set_buffer(&mut self, gpu: &Gpu, name: &str, values: &[f32]) -> GraphicsResult<()> {
        let desc = self
            .desc
            .buffers
            .iter_mut()
            .find(|b| b.name == name)
            .ok_or_else(|| error(format!("no pipeline buffer {name}")))?;
        if desc.values.len() != values.len() {
            return Err(error(format!(
                "buffer {name} holds {} values, not {}",
                desc.values.len(),
                values.len()
            )));
        }
        desc.values = values.to_vec();
        gpu.queue
            .write_buffer(&self.buffers[name], 0, &vec4_bytes(values));
        Ok(())
    }

    /// The target to draw the scene into, sized like the frame (`format` is
    /// the frame's; the scene uses it unless the pipeline names one). Its
    /// depth is sampleable by passes.
    pub fn scene_target(
        &mut self,
        gpu: &Gpu,
        width: u32,
        height: u32,
        frame_format: TextureFormat,
    ) -> GraphicsResult<RenderTarget> {
        let format = match &self.desc.scene_format {
            Some(f) => format(f)?,
            None => frame_format,
        };
        if let Some(s) = &self.scene
            && (s.width, s.height, s.format) == (width, height, format)
        {
            return Ok(s.target.clone());
        }
        let color = texture_2d(
            &gpu.device,
            "pipeline scene",
            width,
            height,
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let depth = texture_2d(
            &gpu.device,
            "pipeline scene depth",
            width,
            height,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let target = RenderTarget {
            color: color.create_view(&Default::default()),
            depth: Some(depth.create_view(&Default::default())),
            format,
            width,
            height,
        };
        let mut gbuffers = Vec::new();
        for g in &self.desc.gbuffers {
            gbuffers.push(
                texture_2d(
                    &gpu.device,
                    &g.name,
                    width,
                    height,
                    format_of(&g.format)?,
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                )?
                .create_view(&Default::default()),
            );
        }
        self.scene = Some(Scene {
            width,
            height,
            format,
            target: target.clone(),
            gbuffers,
        });
        Ok(target)
    }

    /// A G-buffer of the scene target (after
    /// [`scene_target`](Self::scene_target)) and its format, for the
    /// renderer to write beside colour and clear with it.
    pub fn gbuffer(&self, name: &str) -> Option<(TextureView, TextureFormat)> {
        let index = self.desc.gbuffers.iter().position(|g| g.name == name)?;
        let view = self.scene.as_ref()?.gbuffers.get(index)?.clone();
        Some((view, format_of(&self.desc.gbuffers[index].format).ok()?))
    }

    /// The pack's program for a draw kind (after
    /// [`scene_target`](Self::scene_target), which makes the G-buffers it
    /// writes), or `None` when the pack has none and the renderer uses its
    /// own shading.
    pub fn geometry_program(&self, kind: &str) -> Option<GeometryProgram> {
        let desc = self.desc.programs.iter().find(|p| p.kind == kind)?;
        let source = self.programs.get(kind)?;
        let outputs = desc
            .outputs
            .iter()
            .map(|name| {
                let (view, format) = self.gbuffer(name)?;
                Some((name.clone(), view, format))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(GeometryProgram {
            kind: kind.to_owned(),
            source: format!("{}{source}", option_constants(&self.desc.options)),
            outputs,
        })
    }

    /// The draw kinds the pack has programs for.
    pub fn program_kinds(&self) -> Vec<&str> {
        self.programs.keys().map(String::as_str).collect()
    }

    /// The sun shadow map for this frame, if the pipeline has one: set
    /// [`post_inputs`](Self::post_inputs) (camera position and sun
    /// direction) first, draw shadow casters into `view` with
    /// `view_projection`, and submit that before [`run`](Self::run).
    pub fn shadow_map(&mut self, gpu: &Gpu) -> GraphicsResult<Option<ShadowMap>> {
        let Some(desc) = self.desc.shadow.clone() else {
            return Ok(None);
        };
        let view = self.shadow_view(gpu, desc.size)?;
        Ok(Some(ShadowMap {
            view,
            size: desc.size,
            view_projection: self.world_shadow_view_projection(&desc),
        }))
    }

    fn world_shadow_view_projection(&self, desc: &ShadowDesc) -> DMat4 {
        let i = &self.post_inputs;
        shadow_view_projection(
            desc,
            DVec3::from(i.camera_position.map(f64::from)),
            DVec3::from(i.sun_direction.map(f64::from)),
        )
    }

    fn shadow_view(&mut self, gpu: &Gpu, size: u32) -> GraphicsResult<TextureView> {
        if let Some(view) = &self.shadow {
            return Ok(view.clone());
        }
        let view = texture_2d(
            &gpu.device,
            "pipeline shadow",
            size,
            size,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?
        .create_view(&Default::default());
        self.shadow = Some(view.clone());
        Ok(view)
    }

    /// Makes sure a target's copies exist at the right size.
    fn ensure_target(
        &mut self,
        gpu: &Gpu,
        index: usize,
        width: u32,
        height: u32,
    ) -> GraphicsResult<()> {
        let t = &mut self.targets[index];
        let (w, h) = match t.desc.size {
            Some([w, h]) => (w, h),
            None => (
                ((width as f32 * t.desc.scale).round() as u32).max(1),
                ((height as f32 * t.desc.scale).round() as u32).max(1),
            ),
        };
        if t.copies
            .as_ref()
            .is_some_and(|(cw, ch, _)| (*cw, *ch) == (w, h))
        {
            return Ok(());
        }
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if w > limit || h > limit {
            return Err(error(format!(
                "target {}: larger than the device allows",
                t.desc.name
            )));
        }
        let levels = if t.desc.mipmaps {
            32 - w.max(h).leading_zeros()
        } else {
            1
        };
        let mut usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        if t.storage {
            usage |= TextureUsages::STORAGE_BINDING;
        }
        let mut copies = Vec::new();
        for _ in 0..if t.desc.ping_pong { 2 } else { 1 } {
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some(&t.desc.name),
                size: Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: t.format,
                usage,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let level_views = (0..levels)
                .map(|level| {
                    texture.create_view(&TextureViewDescriptor {
                        base_mip_level: level,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            copies.push(Copy {
                view,
                levels: level_views,
            });
        }
        t.copies = Some((w, h, copies));
        t.current = 0;
        Ok(())
    }

    fn target_index(&self, name: &str) -> usize {
        self.targets
            .iter()
            .position(|t| t.desc.name == name)
            .expect("validated target")
    }

    /// The copy a pass reads.
    fn read_view(&self, index: usize) -> TextureView {
        let t = &self.targets[index];
        t.copies.as_ref().expect("allocated").2[t.current]
            .view
            .clone()
    }

    /// The copy a pass writes (the other one for ping-pong).
    fn write_copy(&self, index: usize) -> usize {
        let t = &self.targets[index];
        if t.desc.ping_pong { 1 - t.current } else { 0 }
    }

    fn downsample_pipeline(&mut self, gpu: &Gpu, format: TextureFormat) -> RenderPipeline {
        if let Some((_, p)) = self.downsample_pipelines.iter().find(|(f, _)| *f == format) {
            return p.clone();
        }
        let d = &gpu.device;
        let (module, _, layout) = self.downsample.get_or_insert_with(|| {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("pipeline mipmaps"),
                source: ShaderSource::Wgsl(DOWNSAMPLE.into()),
            });
            let group = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("pipeline mipmaps"),
                entries: &[layout_entry(
                    0,
                    BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: false },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                )],
            });
            let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("pipeline mipmaps"),
                bind_group_layouts: &[Some(&group)],
                immediate_size: 0,
            });
            (module, group, layout)
        });
        let pipeline = d.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("pipeline mipmaps"),
            layout: Some(layout),
            vertex: VertexState {
                module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module,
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
        self.downsample_pipelines.push((format, pipeline.clone()));
        pipeline
    }

    fn build_mips(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, index: usize) {
        let format = self.targets[index].format;
        let pipeline = self.downsample_pipeline(gpu, format);
        let group_layout = &self.downsample.as_ref().expect("made above").1;
        let t = &self.targets[index];
        let copy = &t.copies.as_ref().expect("allocated").2[t.current];
        for level in 1..copy.levels.len() {
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("pipeline mipmaps"),
                layout: group_layout,
                entries: &[BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&copy.levels[level - 1]),
                }],
            });
            let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("pipeline mipmaps"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &copy.levels[level],
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&pipeline);
            rp.set_bind_group(0, &group, &[]);
            rp.draw(0..3, 0..1);
        }
    }

    fn write_inputs(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<()> {
        let shadow = match self.desc.shadow.clone() {
            Some(desc) => {
                let world = self.world_shadow_view_projection(&desc);
                let camera = DVec3::from(self.post_inputs.camera_position.map(f64::from));
                let relative = (world * DMat4::from_translation(camera)).as_mat4();
                self.shadow_view(gpu, desc.size)?;
                Some((desc, relative))
            }
            None => None,
        };
        let i = &self.post_inputs;
        let mut bytes = Vec::with_capacity(INPUTS_BYTES as usize);
        let f = |v: &mut Vec<u8>, xs: &[f32]| {
            xs.iter()
                .for_each(|x| v.extend_from_slice(&x.to_le_bytes()))
        };
        f(
            &mut bytes,
            &[
                width as f32,
                height as f32,
                1.0 / width as f32,
                1.0 / height as f32,
            ],
        );
        f(&mut bytes, &[i.time, i.frame as f32, 0.0, 0.0]);
        for col in i.inverse_view_projection {
            f(&mut bytes, &col);
        }
        let c = i.camera_position;
        f(&mut bytes, &[c[0], c[1], c[2], 0.0]);
        let s = i.sun_direction;
        f(&mut bytes, &[s[0], s[1], s[2], 0.0]);
        let (matrix, shadow_info) = match &shadow {
            Some((desc, relative)) => (
                *relative,
                [desc.size as f32, 1.0 / desc.size as f32, desc.extent, 1.0],
            ),
            None => (Mat4::IDENTITY, [0.0; 4]),
        };
        for col in matrix.to_cols_array_2d() {
            f(&mut bytes, &col);
        }
        f(&mut bytes, &shadow_info);
        gpu.queue.write_buffer(&self.inputs, 0, &bytes);
        Ok(())
    }

    /// Runs every enabled pass, reading the scene drawn into
    /// [`scene_target`](Self::scene_target) and writing `output`.
    pub fn run(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<CommandBuffer> {
        let (width, height) = (output.width, output.height);
        let (scene, gbuffers) = self
            .scene
            .as_ref()
            .filter(|s| (s.width, s.height) == (width, height))
            .map(|s| (s.target.clone(), s.gbuffers.clone()))
            .ok_or_else(|| error("draw into scene_target at the output size before run"))?;
        if self.options_dirty {
            self.compile(gpu)?;
        }
        for index in 0..self.targets.len() {
            self.ensure_target(gpu, index, width, height)?;
        }
        self.write_inputs(gpu, width, height)?;
        let mut encoder = gpu.encoder("data pipeline");
        for p in 0..self.passes.len() {
            if !self.pass_enabled(&self.passes[p]) {
                continue;
            }
            // What the pass reads.
            let mut views = Vec::new();
            for input in &self.passes[p].desc.inputs {
                views.push(match input.as_str() {
                    "scene" => scene.color.clone(),
                    "depth" => scene.depth.clone().expect("scene depth"),
                    "shadow" => self.shadow.clone().expect("validated shadow"),
                    name if self.images.contains_key(name) => self.images[name].clone(),
                    name if self.desc.gbuffers.iter().any(|g| g.name == name) => {
                        let index = self
                            .desc
                            .gbuffers
                            .iter()
                            .position(|g| g.name == name)
                            .expect("gbuffer");
                        gbuffers[index].clone()
                    }
                    name => self.read_view(self.target_index(name)),
                });
            }
            // What it writes: (target index or None for the frame, view, format).
            let mut writes = Vec::new();
            for name in self.passes[p].desc.written() {
                if name == "output" {
                    writes.push((None, output.color.clone(), output.format));
                } else {
                    let index = self.target_index(name);
                    let t = &self.targets[index];
                    let copy = self.write_copy(index);
                    writes.push((
                        Some(index),
                        t.copies.as_ref().expect("allocated").2[copy].levels[0].clone(),
                        t.format,
                    ));
                }
            }
            let mut entries = vec![
                BindGroupEntry {
                    binding: 0,
                    resource: self.inputs.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.samplers[0]),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.samplers[1]),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::Sampler(&self.samplers[2]),
                },
            ];
            let pass = &self.passes[p];
            let mut binding = FIRST_BINDING;
            for view in &views {
                entries.push(BindGroupEntry {
                    binding,
                    resource: BindingResource::TextureView(view),
                });
                binding += 1;
            }
            for b in &pass.desc.buffers {
                entries.push(BindGroupEntry {
                    binding,
                    resource: self.buffers[b].as_entire_binding(),
                });
                binding += 1;
            }
            if pass.desc.compute.is_some() {
                for (_, view, _) in &writes {
                    entries.push(BindGroupEntry {
                        binding,
                        resource: BindingResource::TextureView(view),
                    });
                    binding += 1;
                }
            }
            if pass.desc.inputs.iter().any(|i| i == "shadow") {
                entries.push(BindGroupEntry {
                    binding,
                    resource: BindingResource::Sampler(&self.shadow_sampler),
                });
            }
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some(&pass.desc.name),
                layout: &pass.layout,
                entries: &entries,
            });
            if let Some(compute) = pass.desc.compute.clone() {
                let groups = compute.groups.unwrap_or_else(|| {
                    let index = writes[0].0.expect("compute writes targets");
                    let (w, h, _) = self.targets[index].copies.as_ref().expect("allocated");
                    [
                        w.div_ceil(compute.workgroup[0]),
                        h.div_ceil(compute.workgroup[1]),
                        1,
                    ]
                });
                let pass = &mut self.passes[p];
                if pass.compute.is_none() {
                    let pipeline = quasar_frame::validation_scope(gpu, || {
                        gpu.device
                            .create_compute_pipeline(&ComputePipelineDescriptor {
                                label: Some(&pass.desc.name),
                                layout: Some(&pass.pipeline_layout),
                                module: pass.module.as_ref().expect("compiled"),
                                entry_point: Some("cs"),
                                compilation_options: Default::default(),
                                cache: None,
                            })
                    })
                    .map_err(|e| error(format!("pass {}: {e}", pass.desc.name)))?;
                    pass.compute = Some(pipeline);
                }
                let mut cp = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some(&pass.desc.name),
                    timestamp_writes: None,
                });
                cp.set_pipeline(pass.compute.as_ref().expect("made above"));
                cp.set_bind_group(0, &group, &[]);
                cp.dispatch_workgroups(groups[0], groups[1], groups[2]);
            } else {
                let formats: Vec<TextureFormat> = writes.iter().map(|w| w.2).collect();
                let pass = &mut self.passes[p];
                let pipeline = match pass.render.iter().find(|(f, _)| *f == formats) {
                    Some((_, pipeline)) => pipeline.clone(),
                    None => {
                        let module = pass.module.as_ref().expect("compiled");
                        let targets: Vec<Option<ColorTargetState>> = formats
                            .iter()
                            .map(|format| {
                                Some(ColorTargetState {
                                    format: *format,
                                    blend: None,
                                    write_mask: ColorWrites::ALL,
                                })
                            })
                            .collect();
                        let pipeline = quasar_frame::validation_scope(gpu, || {
                            gpu.device
                                .create_render_pipeline(&RenderPipelineDescriptor {
                                    label: Some(&pass.desc.name),
                                    layout: Some(&pass.pipeline_layout),
                                    vertex: VertexState {
                                        module,
                                        entry_point: Some("quasar_fullscreen"),
                                        compilation_options: Default::default(),
                                        buffers: &[],
                                    },
                                    primitive: PrimitiveState::default(),
                                    depth_stencil: None,
                                    multisample: Default::default(),
                                    fragment: Some(FragmentState {
                                        module,
                                        entry_point: Some("fs"),
                                        compilation_options: Default::default(),
                                        targets: &targets,
                                    }),
                                    multiview_mask: None,
                                    cache: None,
                                })
                        })
                        .map_err(|e| error(format!("pass {}: {e}", pass.desc.name)))?;
                        pass.render.push((formats, pipeline.clone()));
                        pipeline
                    }
                };
                let attachments: Vec<Option<RenderPassColorAttachment>> = writes
                    .iter()
                    .map(|(index, view, _)| {
                        let load = match index.map(|i| &self.targets[i].desc) {
                            Some(t) if t.keep => LoadOp::Load,
                            Some(t) => {
                                LoadOp::Clear(t.clear_color.map_or(Color::BLACK, |[r, g, b, a]| {
                                    Color {
                                        r: f64::from(r),
                                        g: f64::from(g),
                                        b: f64::from(b),
                                        a: f64::from(a),
                                    }
                                }))
                            }
                            None => LoadOp::Clear(Color::BLACK),
                        };
                        Some(RenderPassColorAttachment {
                            view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: Operations {
                                load,
                                store: StoreOp::Store,
                            },
                        })
                    })
                    .collect();
                let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some(&self.passes[p].desc.name),
                    color_attachments: &attachments,
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                rp.set_pipeline(&pipeline);
                rp.set_bind_group(0, &group, &[]);
                rp.draw(0..3, 0..1);
            }
            // Flip ping-pong targets and rebuild mip chains.
            for (index, _, _) in &writes {
                let Some(index) = *index else { continue };
                if self.targets[index].desc.ping_pong {
                    self.targets[index].current = 1 - self.targets[index].current;
                }
                if self.targets[index].desc.mipmaps {
                    self.build_mips(gpu, &mut encoder, index);
                }
            }
        }
        self.post_inputs.frame = self.post_inputs.frame.wrapping_add(1);
        Ok(encoder.finish())
    }
}

/// Post-processing the composer runs after its features (see
/// [`crate::Composer::set_post`]).
pub trait PostProcess {
    /// Where features draw this frame.
    fn scene_target(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<RenderTarget>;
    /// Draws the final image into `ctx.target` (the frame).
    fn run(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput>;
}

impl PostProcess for DataPipeline {
    fn scene_target(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<RenderTarget> {
        DataPipeline::scene_target(self, gpu, output.width, output.height, output.format)
    }
    fn run(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        if let Some(inputs) = ctx.snapshot.get::<PostInputs>() {
            let frame = self.post_inputs.frame;
            self.post_inputs = *inputs;
            self.post_inputs.frame = frame;
        }
        let commands = DataPipeline::run(self, ctx.gpu, ctx.target)?;
        Ok(FeatureOutput::new(vec![commands]).with_stats(FeatureStats {
            draws: self.passes.len() as u64,
            upload_bytes: INPUTS_BYTES,
        }))
    }
}

fn sample_filterable(desc: &PipelineDesc, input: &str) -> bool {
    let named = desc
        .targets
        .iter()
        .map(|t| (&t.name, &t.format))
        .chain(desc.gbuffers.iter().map(|g| (&g.name, &g.format)));
    for (name, f) in named {
        if name == input {
            return format(f).is_ok_and(filterable);
        }
    }
    true
}

fn layout_entry(binding: u32, ty: BindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT | ShaderStages::COMPUTE,
        ty,
        count: None,
    }
}

fn vec4_bytes(values: &[f32]) -> Vec<u8> {
    let mut bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    bytes.resize(values.len().div_ceil(4) * 16, 0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(json: &str) -> PipelineDesc {
        PipelineDesc::from_json(json).unwrap()
    }

    #[test]
    fn validation_checks_names_inputs_and_order() {
        let ok = r#"{"format":1,"name":"p","targets":[{"name":"half","scale":0.5}],
            "buffers":[{"name":"params","values":[1,2,3]}],
            "passes":[
              {"name":"a","shader":{"source":""},"inputs":["scene","depth"],"output":"half"},
              {"name":"b","shader":{"source":""},"inputs":["scene","half"],"buffers":["params"],"output":"output"}]}"#;
        desc(ok).validate().unwrap();
        let round = desc(&desc(ok).to_json());
        assert_eq!(round, desc(ok));
        for (bad, why) in [
            (
                ok.replace(r#""output":"half""#, r#""output":"nope""#),
                "unknown target",
            ),
            (
                ok.replace(r#""inputs":["scene","half"]"#, r#""inputs":["later"]"#),
                "input",
            ),
            (
                ok.replace(r#""output":"output""#, r#""output":"half""#),
                "last pass",
            ),
            (
                ok.replace(r#""buffers":["params"]"#, r#""buffers":["x"]"#),
                "unknown buffer",
            ),
            (
                ok.replace(r#""name":"half""#, r#""name":"Half""#),
                "identifier",
            ),
            (ok.replace(r#""format":1"#, r#""format":2"#), "format"),
        ] {
            assert!(desc(&bad).validate().is_err(), "{why}");
        }
    }

    #[test]
    fn shadow_and_gbuffer_inputs_validate() {
        let ok = r#"{"format":1,"name":"p","shadow":{"size":512},
            "gbuffers":[{"name":"normal"}],
            "passes":[{"name":"a","shader":{"source":""},"inputs":["scene","normal","shadow"],"output":"output"}]}"#;
        let d = desc(ok);
        d.validate().unwrap();
        assert_eq!(d.shadow.as_ref().unwrap().extent, 48.0);
        assert_eq!(d.gbuffers[0].format, "rgba16float");
        assert_eq!(desc(&d.to_json()), d);
        // Pipelines without them still serialize without the fields.
        let plain = r#"{"format":1,"name":"p","passes":[{"name":"a","shader":{"source":""},"output":"output"}]}"#;
        assert!(!desc(plain).to_json().contains("shadow"));
        for (bad, why) in [
            (
                ok.replace(r#""shadow":{"size":512},"#, ""),
                "shadow without a map",
            ),
            (ok.replace(r#""size":512"#, r#""size":16"#), "shadow size"),
            (
                ok.replace(r#"{"name":"normal"}"#, r#"{"name":"depth"}"#),
                "reserved",
            ),
            (
                ok.replace(
                    r#"{"name":"normal"}"#,
                    r#"{"name":"normal","format":"bgra"}"#,
                ),
                "format",
            ),
            (
                ok.replace(r#""gbuffers":[{"name":"normal"}],"#, ""),
                "unknown gbuffer",
            ),
        ] {
            assert!(desc(&bad).validate().is_err(), "{why}");
        }
    }

    #[test]
    fn the_shadow_map_covers_the_camera_and_snaps_to_texels() {
        let shadow = ShadowDesc {
            size: 256,
            extent: 32.0,
            depth: 100.0,
        };
        let sun = DVec3::new(0.35, 0.85, 0.4);
        let camera = DVec3::new(1000.3, 64.0, -77.9);
        let m = shadow_view_projection(&shadow, camera, sun);
        let c = m.project_point3(camera);
        let texel = 2.0 / 256.0;
        assert!(c.x.abs() <= texel && c.y.abs() <= texel, "{c}");
        assert!((c.z - 0.5).abs() < 1e-9, "{c}");
        // Points toward the sun are nearer the light.
        let up = m.project_point3(camera + sun.normalize() * 10.0);
        assert!(up.z < c.z);
        // A world point keeps its texel while the camera moves within one.
        let p = camera + DVec3::new(5.0, 0.0, 5.0);
        let a = m.project_point3(p);
        let b = shadow_view_projection(&shadow, camera + DVec3::new(0.01, 0.0, 0.0), sun)
            .project_point3(p);
        let texels = |v: DVec3| ((v.x / texel).round(), (v.y / texel).round());
        let moved = (texels(a).0 - texels(b).0).abs() + (texels(a).1 - texels(b).1).abs();
        assert!(moved <= 1.0, "shadow texels jump by {moved}");
        assert!((a - b).truncate().length() < 1e-6 || moved == 1.0);
        // A straight-down sun does not degenerate.
        assert!(shadow_view_projection(&shadow, camera, DVec3::Y).is_finite());
    }

    #[test]
    fn pack_features_validate() {
        let ok = r#"{"format":1,"name":"p",
            "gbuffers":[{"name":"normal"}],
            "images":[{"name":"noise","path":"noise.png"}],
            "options":[{"name":"bloom","value":true},{"name":"quality","value":2}],
            "targets":[{"name":"acc","ping_pong":true},{"name":"c","format":"rgba32float","size":[16,16],"mipmaps":true},{"name":"d"}],
            "programs":[{"kind":"terrain_solid","outputs":["normal"],"shader":{"source":""}}],
            "passes":[
              {"name":"k","compute":{"workgroup":[16,16]},"inputs":["noise"],"output":"c","shader":{"source":""}},
              {"name":"m","inputs":["acc","c"],"outputs":["acc","d"],"condition":"quality >= 2","shader":{"source":""}},
              {"name":"f","inputs":["d","acc"],"output":"output","shader":{"source":""}}]}"#;
        let d = desc(ok);
        d.validate().unwrap();
        assert_eq!(desc(&d.to_json()), d);
        assert_eq!(d.passes[1].written(), ["acc", "d"]);
        for (bad, why) in [
            (
                ok.replace(r#""ping_pong":true"#, r#""keep":true"#),
                "reads own output",
            ),
            (
                ok.replace(r#""outputs":["acc","d"]"#, r#""outputs":["acc","acc"]"#),
                "twice",
            ),
            (
                ok.replace(r#""output":"c""#, r#""output":"c","outputs":["d"]"#),
                "both",
            ),
            (
                ok.replace(r#""format":"rgba32float""#, r#""format":"rg16float""#),
                "storable",
            ),
            (
                ok.replace(r#""workgroup":[16,16]"#, r#""workgroup":[32,32]"#),
                "workgroup",
            ),
            (
                ok.replace(r#""quality >= 2""#, r#""speed >= 2""#),
                "unknown option",
            ),
            (
                ok.replace(r#""quality >= 2""#, r#""quality >= x""#),
                "number",
            ),
            (
                ok.replace(r#""outputs":["normal"]"#, r#""outputs":["d"]"#),
                "program output",
            ),
            (
                ok.replace(r#""inputs":["noise"]"#, r#""inputs":["d"]"#),
                "later target",
            ),
            (ok.replace(r#""size":[16,16]"#, r#""size":[0,16]"#), "size"),
            (
                ok.replace(r#"{"name":"f","#, r#"{"name":"f","condition":"bloom","#),
                "last pass",
            ),
            (
                ok.replace(r#""name":"quality""#, r#""name":"noise""#),
                "duplicate",
            ),
        ] {
            assert!(desc(&bad).validate().is_err(), "{why}");
        }
        let c = parse_condition("!bloom").unwrap();
        assert!(!c.holds(OptionValue::Bool(true)) && c.holds(OptionValue::Bool(false)));
        let c = parse_condition(" quality < 3 ").unwrap();
        assert!(c.holds(OptionValue::Number(2.0)) && !c.holds(OptionValue::Number(3.0)));
        assert_eq!(
            option_constants(&d.options),
            "const bloom: bool = true;\nconst quality: f32 = 2.0;\n"
        );
    }

    #[test]
    fn buffers_pad_to_vec4() {
        assert_eq!(vec4_bytes(&[1.0, 2.0, 3.0, 4.0, 5.0]).len(), 32);
    }
}
