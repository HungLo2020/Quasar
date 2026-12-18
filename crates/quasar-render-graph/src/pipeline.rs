//! Data-defined pass pipelines ("shader packs").
//!
//! A [`PipelineDesc`] (JSON) names intermediate render targets, parameter
//! buffers and an ordered list of full-screen WGSL passes. The game draws
//! its scene into the pipeline's scene target ([`DataPipeline::scene_target`],
//! colour plus a sampleable depth); [`DataPipeline::run`] then runs every
//! pass in order, each reading named textures and writing a named target,
//! the last one writing `output` (the frame). A game can load a different
//! look, or a player's shader pack, without changing its renderer.
//!
//! Each pass's WGSL gets a prelude: the [`PostInputs`] uniform as `quasar`,
//! a linear clamp sampler `quasar_sampler`, a full-screen vertex stage
//! (`QuasarVertex` with `uv`), one texture per input under the input's name
//! (`scene`, `depth` as `texture_depth_2d`, or an earlier target), and one
//! `vec4` array uniform per parameter buffer (`params.v[0]`). The pass
//! supplies `@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32>`.
//!
//! A pipeline can also ask for a **shadow map** (`"shadow"`: a sun
//! depth map the game draws with [`DataPipeline::shadow_map`]'s matrix,
//! read by passes as the `shadow` input with the prelude's
//! `quasar_shadow(position, bias)`) and **G-buffers** (`"gbuffers"`: extra
//! scene attachments the game's renderer writes beside colour, such as
//! `normal`, read under their names). Renderers that know the pipeline
//! (for example `quasar-render-voxel` through its pass options) fill them.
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

/// An intermediate render target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetDesc {
    pub name: String,
    /// `rgba8unorm`, `rgba16float` or `r32float`.
    #[serde(default = "default_format")]
    pub format: String,
    /// Size relative to the frame.
    #[serde(default = "one")]
    pub scale: f32,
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

/// One full-screen pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PassDesc {
    pub name: String,
    pub shader: ShaderDesc,
    /// Textures read: `scene`, `depth` or an earlier pass's target.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Parameter buffers bound.
    #[serde(default)]
    pub buffers: Vec<String>,
    /// A target name, or `output` for the frame.
    pub output: String,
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
    /// `rgba8unorm`, `rgba16float` or `r32float`.
    #[serde(default = "default_format")]
    pub format: String,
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
    pub passes: Vec<PassDesc>,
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
        let mut names: Vec<&str> = vec![
            "scene",
            "depth",
            "output",
            "shadow",
            "quasar",
            "quasar_sampler",
            "quasar_shadow_sampler",
        ];
        let mut written = vec!["scene".to_owned(), "depth".to_owned()];
        if let Some(shadow) = &self.shadow {
            if !(64..=8192).contains(&shadow.size) {
                return Err(error("shadow: size must be in 64..=8192"));
            }
            if !(shadow.extent > 0.0 && shadow.depth > 0.0) {
                return Err(error("shadow: extent and depth must be positive"));
            }
            written.push("shadow".to_owned());
        }
        for g in &self.gbuffers {
            ident(&g.name)?;
            format(&g.format)?;
            if names.contains(&g.name.as_str()) {
                return Err(error(format!("duplicate or reserved name {}", g.name)));
            }
            names.push(&g.name);
            written.push(g.name.clone());
        }
        for t in &self.targets {
            ident(&t.name)?;
            format(&t.format)?;
            if !(t.scale > 0.0 && t.scale <= 4.0) {
                return Err(error(format!("target {}: scale must be in (0, 4]", t.name)));
            }
            if names.contains(&t.name.as_str()) {
                return Err(error(format!("duplicate or reserved name {}", t.name)));
            }
            names.push(&t.name);
        }
        for b in &self.buffers {
            ident(&b.name)?;
            if names.contains(&b.name.as_str()) {
                return Err(error(format!("duplicate or reserved name {}", b.name)));
            }
            if b.values.is_empty() || b.values.len() > 256 {
                return Err(error(format!("buffer {}: 1..=256 values", b.name)));
            }
            names.push(&b.name);
        }
        if let Some(f) = &self.scene_format {
            format(f)?;
        }
        if self.passes.is_empty() {
            return Err(error("a pipeline needs at least one pass"));
        }
        for (i, p) in self.passes.iter().enumerate() {
            let last = i + 1 == self.passes.len();
            if (p.output == "output") != last {
                return Err(error(format!(
                    "pass {}: only the last pass writes output, and it must",
                    p.name
                )));
            }
            if !last && !self.targets.iter().any(|t| t.name == p.output) {
                return Err(error(format!(
                    "pass {}: unknown target {}",
                    p.name, p.output
                )));
            }
            for input in &p.inputs {
                if !written.contains(input) {
                    return Err(error(format!(
                        "pass {}: input {input} is not scene, depth, shadow, a G-buffer or an earlier target",
                        p.name
                    )));
                }
                if *input == p.output {
                    return Err(error(format!("pass {}: reads its own output", p.name)));
                }
            }
            for b in &p.buffers {
                if !self.buffers.iter().any(|d| d.name == *b) {
                    return Err(error(format!("pass {}: unknown buffer {b}", p.name)));
                }
            }
            written.push(p.output.clone());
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
    match name {
        "rgba8unorm" => Ok(TextureFormat::Rgba8Unorm),
        "rgba16float" => Ok(TextureFormat::Rgba16Float),
        "r32float" => Ok(TextureFormat::R32Float),
        other => Err(error(format!("unknown target format {other}"))),
    }
}

fn format_of(name: &str) -> GraphicsResult<TextureFormat> {
    format(name)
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

struct Target {
    desc: TargetDesc,
    format: TextureFormat,
    view: Option<(u32, u32, TextureView)>,
}

struct Pass {
    desc: PassDesc,
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    module: ShaderModule,
    pipelines: Vec<(TextureFormat, RenderPipeline)>,
}

/// Scene colour and depth the game draws into.
struct Scene {
    width: u32,
    height: u32,
    format: TextureFormat,
    target: RenderTarget,
    gbuffers: Vec<TextureView>,
}

/// A loaded, compiled pipeline.
pub struct DataPipeline {
    desc: PipelineDesc,
    targets: Vec<Target>,
    buffers: BTreeMap<String, Buffer>,
    passes: Vec<Pass>,
    inputs: Buffer,
    sampler: Sampler,
    shadow_sampler: Sampler,
    shadow: Option<TextureView>,
    scene: Option<Scene>,
    /// Values for the next run.
    pub post_inputs: PostInputs,
}

impl DataPipeline {
    /// Loads `path` (JSON); shader paths are relative to its folder.
    pub fn load(gpu: &Gpu, path: &Path) -> GraphicsResult<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| error(format!("read {}: {e}", path.display())))?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        Self::new(gpu, PipelineDesc::from_json(&text)?, |file| {
            std::fs::read_to_string(dir.join(file))
                .map_err(|e| error(format!("read shader {file}: {e}")))
        })
    }

    /// Compiles `desc`; `load_shader` reads [`ShaderDesc::Path`] shaders.
    pub fn new(
        gpu: &Gpu,
        desc: PipelineDesc,
        load_shader: impl Fn(&str) -> GraphicsResult<String>,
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
        let targets = desc
            .targets
            .iter()
            .map(|t| {
                Ok(Target {
                    format: format(&t.format)?,
                    desc: t.clone(),
                    view: None,
                })
            })
            .collect::<GraphicsResult<Vec<_>>>()?;
        let mut passes = Vec::new();
        for p in &desc.passes {
            let source = match &p.shader {
                ShaderDesc::Source(s) => s.clone(),
                ShaderDesc::Path(file) => load_shader(file)?,
            };
            let mut header = String::from(PRELUDE);
            let mut entries = vec![
                layout_entry(
                    0,
                    BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                layout_entry(1, BindingType::Sampler(SamplerBindingType::Filtering)),
            ];
            let mut binding = 2;
            for input in &p.inputs {
                let shadow_input = input == "shadow";
                let depth = input == "depth" || shadow_input;
                let float = !depth && sample_filterable(&desc, input);
                header.push_str(&format!(
                    "@group(0) @binding({binding}) var {input}: {};\n",
                    if depth || shadow_input {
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
                            TextureSampleType::Float { filterable: float }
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
                header.push_str(&format!(
                    "struct {b}_values {{ v: array<vec4<f32>, {n}> }};\n@group(0) @binding({binding}) var<uniform> {b}: {b}_values;\n"
                ));
                entries.push(layout_entry(
                    binding,
                    BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ));
                binding += 1;
            }
            if p.inputs.iter().any(|i| i == "shadow") {
                header.push_str(&format!(
                    "@group(0) @binding({binding}) var quasar_shadow_sampler: sampler_comparison;\n{SHADOW_HELPER}"
                ));
                entries.push(layout_entry(
                    binding,
                    BindingType::Sampler(SamplerBindingType::Comparison),
                ));
            }
            let module = quasar_frame::validation_scope(gpu, || {
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some(&p.name),
                    source: ShaderSource::Wgsl(format!("{header}\n{source}").into()),
                })
            })
            .map_err(|e| error(format!("pass {}: {e}", p.name)))?;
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
                layout,
                pipeline_layout,
                module,
                pipelines: Vec::new(),
            });
        }
        let inputs = d.create_buffer(&BufferDescriptor {
            label: Some("pipeline inputs"),
            size: INPUTS_BYTES,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = d.create_sampler(&SamplerDescriptor {
            label: Some("pipeline"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let shadow_sampler = d.create_sampler(&SamplerDescriptor {
            label: Some("pipeline shadow"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            compare: Some(CompareFunction::LessEqual),
            ..Default::default()
        });
        Ok(Self {
            desc,
            targets,
            buffers,
            passes,
            inputs,
            sampler,
            shadow_sampler,
            shadow: None,
            scene: None,
            post_inputs: PostInputs::default(),
        })
    }

    pub fn desc(&self) -> &PipelineDesc {
        &self.desc
    }

    /// Pass names in order.
    pub fn pass_names(&self) -> Vec<&str> {
        self.passes.iter().map(|p| p.desc.name.as_str()).collect()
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

    fn target_view(
        &mut self,
        gpu: &Gpu,
        index: usize,
        width: u32,
        height: u32,
    ) -> GraphicsResult<TextureView> {
        let t = &mut self.targets[index];
        let w = ((width as f32 * t.desc.scale).round() as u32).max(1);
        let h = ((height as f32 * t.desc.scale).round() as u32).max(1);
        if let Some((vw, vh, view)) = &t.view
            && (*vw, *vh) == (w, h)
        {
            return Ok(view.clone());
        }
        let texture = texture_2d(
            &gpu.device,
            &t.desc.name,
            w,
            h,
            t.format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let view = texture.create_view(&Default::default());
        t.view = Some((w, h, view.clone()));
        Ok(view)
    }

    /// Runs every pass, reading the scene drawn into
    /// [`scene_target`](Self::scene_target) and writing `output`.
    pub fn run(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<CommandBuffer> {
        let (width, height) = (output.width, output.height);
        let (scene, gbuffers) = self
            .scene
            .as_ref()
            .filter(|s| (s.width, s.height) == (width, height))
            .map(|s| (s.target.clone(), s.gbuffers.clone()))
            .ok_or_else(|| error("draw into scene_target at the output size before run"))?;
        let shadow = match self.desc.shadow.clone() {
            Some(desc) => {
                let world = self.world_shadow_view_projection(&desc);
                let camera = DVec3::from(self.post_inputs.camera_position.map(f64::from));
                let relative = (world * DMat4::from_translation(camera)).as_mat4();
                let view = self.shadow_view(gpu, desc.size)?;
                Some((desc, relative, view))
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
            Some((desc, relative, _)) => (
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
        let mut encoder = gpu.encoder("data pipeline");
        for p in 0..self.passes.len() {
            let pass = &self.passes[p];
            let (target_view, target_format) = if pass.desc.output == "output" {
                (output.color.clone(), output.format)
            } else {
                let index = self
                    .targets
                    .iter()
                    .position(|t| t.desc.name == pass.desc.output)
                    .expect("validated target");
                let format = self.targets[index].format;
                (self.target_view(gpu, index, width, height)?, format)
            };
            let mut views = Vec::new();
            for input in self.passes[p].desc.inputs.clone() {
                views.push(match input.as_str() {
                    "scene" => scene.color.clone(),
                    "depth" => scene.depth.clone().expect("scene depth"),
                    "shadow" => shadow.as_ref().expect("validated shadow").2.clone(),
                    name if self.desc.gbuffers.iter().any(|g| g.name == name) => {
                        let index = self
                            .desc
                            .gbuffers
                            .iter()
                            .position(|g| g.name == name)
                            .expect("gbuffer");
                        gbuffers[index].clone()
                    }
                    name => {
                        let index = self
                            .targets
                            .iter()
                            .position(|t| t.desc.name == name)
                            .expect("validated input");
                        self.target_view(gpu, index, width, height)?
                    }
                });
            }
            let pass = &mut self.passes[p];
            let pipeline = match pass.pipelines.iter().find(|(f, _)| *f == target_format) {
                Some((_, pipeline)) => pipeline.clone(),
                None => {
                    let pipeline = gpu
                        .device
                        .create_render_pipeline(&RenderPipelineDescriptor {
                            label: Some(&pass.desc.name),
                            layout: Some(&pass.pipeline_layout),
                            vertex: VertexState {
                                module: &pass.module,
                                entry_point: Some("quasar_fullscreen"),
                                compilation_options: Default::default(),
                                buffers: &[],
                            },
                            primitive: PrimitiveState::default(),
                            depth_stencil: None,
                            multisample: Default::default(),
                            fragment: Some(FragmentState {
                                module: &pass.module,
                                entry_point: Some("fs"),
                                compilation_options: Default::default(),
                                targets: &[Some(ColorTargetState {
                                    format: target_format,
                                    blend: None,
                                    write_mask: ColorWrites::ALL,
                                })],
                            }),
                            multiview_mask: None,
                            cache: None,
                        });
                    pass.pipelines.push((target_format, pipeline.clone()));
                    pipeline
                }
            };
            let mut entries = vec![
                BindGroupEntry {
                    binding: 0,
                    resource: self.inputs.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ];
            let mut binding = 2;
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
            let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some(&pass.desc.name),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target_view,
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
    // r32float is not filterable without an optional feature.
    let target = desc.targets.iter().find(|t| t.name == input);
    let gbuffer = desc.gbuffers.iter().find(|g| g.name == input);
    target.is_none_or(|t| t.format != "r32float") && gbuffer.is_none_or(|g| g.format != "r32float")
}

fn layout_entry(binding: u32, ty: BindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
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
    fn buffers_pad_to_vec4() {
        assert_eq!(vec4_bytes(&[1.0, 2.0, 3.0, 4.0, 5.0]).len(), 32);
    }
}
