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
//! With a [`crate::Composer`], [`crate::Composer::set_post`] routes every
//! feature into the scene target and runs the pipeline after them.
use crate::{FeatureContext, FeatureOutput, FeatureStats};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, error, texture_2d};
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
        let mut names: Vec<&str> = vec!["scene", "depth", "output", "quasar", "quasar_sampler"];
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
        let mut written = vec!["scene".to_owned(), "depth".to_owned()];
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
                        "pass {}: input {input} is not scene, depth or an earlier target",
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

const INPUTS_BYTES: u64 = 16 * 2 + 64 + 16 * 2;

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
}

/// A loaded, compiled pipeline.
pub struct DataPipeline {
    desc: PipelineDesc,
    targets: Vec<Target>,
    buffers: BTreeMap<String, Buffer>,
    passes: Vec<Pass>,
    inputs: Buffer,
    sampler: Sampler,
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
                let depth = input == "depth";
                let float = !depth && sample_filterable(&desc, input);
                header.push_str(&format!(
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
        Ok(Self {
            desc,
            targets,
            buffers,
            passes,
            inputs,
            sampler,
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
        self.scene = Some(Scene {
            width,
            height,
            format,
            target: target.clone(),
        });
        Ok(target)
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
        let scene = self
            .scene
            .as_ref()
            .filter(|s| (s.width, s.height) == (width, height))
            .map(|s| s.target.clone())
            .ok_or_else(|| error("draw into scene_target at the output size before run"))?;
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
    desc.targets
        .iter()
        .find(|t| t.name == input)
        .is_none_or(|t| t.format != "r32float")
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
    fn buffers_pad_to_vec4() {
        assert_eq!(vec4_bytes(&[1.0, 2.0, 3.0, 4.0, 5.0]).len(), 32);
    }
}
