//! Making a pipeline: its textures, buffers, bindings and compiled passes.
use super::desc::{format, option_constants, parse_condition, sample_filterable, storage_format};
use super::pictures::ShaderFn;
use super::shadow::SHADOW_HELPER;
use super::{DataPipeline, PackDir, PackFiles, Pass, PipelineDesc, PostInputs, ShaderDesc, Target};
use crate::mips::MipBuilder;
use quasar_frame::{Gpu, GraphicsResult, error, texture_2d};
use std::collections::BTreeMap;
use std::path::Path;
use vulkanic_gal::*;

pub(super) const INPUTS_BYTES: u64 = 16 * 2 + 64 + 16 * 2 + 64 + 16;

const PRELUDE: &str = include_str!("prelude.wgsl");

/// First binding after the uniform and the three samplers.
pub(super) const FIRST_BINDING: u32 = 4;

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

impl Pass {
    /// Makes the pipeline that writes `formats`, unless it is there.
    pub(super) fn build(&mut self, gpu: &Gpu, formats: Vec<TextureFormat>) -> GraphicsResult<()> {
        let module = self.module.as_ref().expect("compiled");
        let wrong = |e| error(format!("pass {}: {e}", self.desc.name));
        if self.desc.compute.is_some() {
            if self.compute.is_none() {
                let pipeline = quasar_frame::validation_scope(gpu, || {
                    gpu.device
                        .create_compute_pipeline(&ComputePipelineDescriptor {
                            label: Some(&self.desc.name),
                            layout: Some(&self.pipeline_layout),
                            module,
                            entry_point: Some("cs"),
                            compilation_options: Default::default(),
                            cache: None,
                        })
                });
                self.compute = Some(pipeline.map_err(wrong)?);
            }
            return Ok(());
        }
        if self.render.iter().any(|(f, _)| *f == formats) {
            return Ok(());
        }
        let targets: Vec<Option<ColorTargetState>> = formats
            .iter()
            .map(|format| Some((*format).into()))
            .collect();
        let pipeline = quasar_frame::validation_scope(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(&self.desc.name),
                    layout: Some(&self.pipeline_layout),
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
        });
        self.render.push((formats, pipeline.map_err(wrong)?));
        Ok(())
    }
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
        let most = gpu.device.limits().max_compute_workgroups_per_dimension;
        for pass in &desc.passes {
            let groups = pass.compute.as_ref().and_then(|c| c.groups);
            if groups.is_some_and(|g| g.iter().any(|n| *n > most)) {
                return Err(error(format!(
                    "pass {}: the device allows {most} work groups in a direction",
                    pass.name
                )));
            }
        }
        // What the checks above don't know, such as too many inputs for the
        // device, is an error of the pipeline too.
        quasar_frame::validation_scope(gpu, || Self::build(gpu, desc, files))?
    }

    fn build(gpu: &Gpu, desc: PipelineDesc, files: &dyn PackFiles) -> GraphicsResult<Self> {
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
            if data.rgba.len() != data.width as usize * data.height as usize * 4 {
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
            mips: MipBuilder::default(),
            shadow: None,
            scene: None,
            options_dirty: false,
            post_inputs: PostInputs::default(),
        };
        pipeline.compile(gpu)?;
        Ok(pipeline)
    }

    /// (Re)compiles every pass module with the current option values.
    pub(super) fn compile(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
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
}

fn layout_entry(binding: u32, ty: BindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT | ShaderStages::COMPUTE,
        ty,
        count: None,
    }
}

pub(super) fn vec4_bytes(values: &[f32]) -> Vec<u8> {
    let mut bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    bytes.resize(values.len().div_ceil(4) * 16, 0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_pad_to_vec4() {
        assert_eq!(vec4_bytes(&[1.0, 2.0, 3.0, 4.0, 5.0]).len(), 32);
    }
}
