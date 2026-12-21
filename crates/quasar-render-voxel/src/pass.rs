//! Geometry passes with shader-pack programs ([`VoxelRenderer::prepare_pass`]).
//!
//! A shader pack draws terrain several times a frame (shadow, main,
//! extra) with its own vertex and fragment programs, render state, bind
//! group, targets and projection. [`VoxelGeometryPass`] describes one such
//! pass; the renderer keeps owning geometry, instances and grid transforms.

use super::*;
use std::hash::{Hash, Hasher};

/// Where a [`VoxelProgram`]'s shaders come from.
#[derive(Clone, Debug, PartialEq)]
pub enum ProgramSource {
    /// WGSL appended to the voxel shader. It may define
    /// `fn vs_program(v: VertexOutput) -> VertexOutput` (runs after the
    /// renderer decodes a vertex: move it, change `clip`, fill `custom`)
    /// and `@fragment fn fs_program(..)` (see [`VoxelPrograms`] for what it
    /// can call). Without `fs_program` the built-in shading writes colour.
    /// `ALPHA_CUTOFF` (an `f32` constant) holds
    /// [`VoxelProgram::alpha_cutoff`] (`-1` when unset).
    Wgsl(String),
    /// Complete GLSL vertex and fragment stages (entry point `main`),
    /// compiled through naga (feature `glsl`). They read the renderer's
    /// resources at `set = 0` (bindings in [`VoxelGeometryPass`]) and the
    /// pass's bind group at `set = 1`. `ALPHA_CUTOFF` is a preprocessor
    /// define.
    Glsl { vertex: String, fragment: String },
    /// Complete SPIR-V stages (entry point `main`, feature `spirv`), with
    /// the same bindings as GLSL.
    SpirV {
        vertex: Vec<u32>,
        fragment: Vec<u32>,
    },
}

/// One layer's program and render state in a [`VoxelGeometryPass`].
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelProgram {
    pub source: ProgramSource,
    /// Blend per colour attachment, in attachment order (missing entries:
    /// no blending).
    pub blend: Vec<Option<BlendState>>,
    /// Alpha-test cutoff handed to the program as `ALPHA_CUTOFF` (the
    /// program discards below it).
    pub alpha_cutoff: Option<f32>,
    pub depth_write: bool,
    pub depth_compare: CompareFunction,
    /// Faces culled (`None`: double-sided, for water or foliage).
    pub cull: Option<Face>,
}

impl VoxelProgram {
    /// A WGSL program with opaque render state: no blending, depth write,
    /// `LessEqual`, back faces culled.
    pub fn wgsl(source: impl Into<String>) -> Self {
        Self {
            source: ProgramSource::Wgsl(source.into()),
            blend: Vec::new(),
            alpha_cutoff: None,
            depth_write: true,
            depth_compare: CompareFunction::LessEqual,
            cull: Some(Face::Back),
        }
    }
}

/// A colour attachment of a [`VoxelGeometryPass`].
#[derive(Clone, Debug)]
pub struct PassTarget {
    pub view: TextureView,
    pub format: TextureFormat,
    /// Clear to this colour first (`None`: keep).
    pub clear: Option<[f32; 4]>,
}

/// One geometry pass with pack programs ([`VoxelRenderer::prepare_pass`]).
///
/// # Bindings
///
/// Programs read the renderer's resources in group 0: `0` material images
/// (`texture_2d_array`), `1` their sampler, `2` material records, `3` lights,
/// `5` the shadow map (empty here), `6` shadow records, `7` instances, `8`
/// the geometry page being drawn, `9` the frame uniform (view-projection of
/// this pass's camera, camera relative, then shading), `10` grid transforms
/// and `21` a comparison sampler. The pass's own bind group, when given,
/// is group 1: a uniform block the game fills, shadow maps, earlier passes'
/// colour targets, noise and custom textures.
#[derive(Clone, Debug)]
pub struct VoxelGeometryPass {
    pub label: String,
    /// This pass's view and projection (a shadow pass gives the light's).
    pub camera: VoxelCamera,
    /// Shading uniforms the built-in shading reads (fog, AO strength).
    pub shading: VoxelShading,
    /// Colour attachments, `@location` order (at most 8; none for a
    /// depth-only pass).
    pub targets: Vec<PassTarget>,
    /// Depth attachment (`Depth32Float`) and whether to clear it first.
    pub depth: Option<(TextureView, bool)>,
    /// Programs for the solid, cutout and translucent layers; a layer
    /// without one is not drawn.
    pub layers: [Option<VoxelProgram>; 3],
    /// The pass's bind group (group 1) and its layout.
    pub bind_group: Option<(BindGroupLayout, BindGroup)>,
    /// The game's draw order: chunks drawn in exactly this order in each
    /// layer, with no frustum culling (a chunk's face-direction groups in
    /// a fixed order: `-X, +X, -Y, +Y, -Z, +Z`, then the rest). `None`:
    /// CPU frustum culling against this pass's camera, translucent chunks
    /// back to front.
    pub order: Option<Vec<ChunkKey>>,
    /// Skip face-direction groups that cannot face this pass's camera
    /// (default `true`; see [`VoxelPassOptions::face_groups`]), in layers
    /// whose program culls back faces. Turn it off for a pass that wants
    /// every face whatever its culling.
    pub face_groups: bool,
}

impl VoxelGeometryPass {
    /// A pass for `camera` with no targets, programs or bind group.
    pub fn new(label: impl Into<String>, camera: VoxelCamera) -> Self {
        Self {
            label: label.into(),
            camera,
            shading: VoxelShading::default(),
            targets: Vec::new(),
            depth: None,
            layers: [None, None, None],
            bind_group: None,
            order: None,
            face_groups: true,
        }
    }
}

/// Compiled modules of one program.
pub(crate) struct ProgramModules {
    vertex: ShaderModule,
    /// `None`: depth-only (no fragment stage).
    fragment: Option<ShaderModule>,
    /// WGSL: entry points are suffixed per stream; otherwise `main`.
    wgsl: bool,
    vs_program: bool,
    fs_program: bool,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ProgramPipelineKey {
    stream: u8,
    layer: u8,
    program: u64,
    blend: Vec<Option<BlendState>>,
    depth_write: bool,
    depth_compare: CompareFunction,
    cull: Option<Face>,
    targets: Vec<TextureFormat>,
    depth: bool,
    group: Option<BindGroupLayout>,
}

fn program_hash(program: &VoxelProgram) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match &program.source {
        ProgramSource::Wgsl(s) => (0u8, s).hash(&mut hasher),
        ProgramSource::Glsl { vertex, fragment } => (1u8, vertex, fragment).hash(&mut hasher),
        ProgramSource::SpirV { vertex, fragment } => (2u8, vertex, fragment).hash(&mut hasher),
    }
    program.alpha_cutoff.map(f32::to_bits).hash(&mut hasher);
    hasher.finish()
}

impl VoxelRenderer {
    fn program_modules(
        &mut self,
        gpu: &Gpu,
        program: &VoxelProgram,
        depth_only: bool,
    ) -> GraphicsResult<u64> {
        let key = program_hash(program) ^ u64::from(depth_only);
        if self.pass_modules.contains_key(&key) {
            return Ok(key);
        }
        let cutoff = program.alpha_cutoff.unwrap_or(-1.0);
        let modules = match &program.source {
            ProgramSource::Wgsl(source) => {
                let vs_program = source.contains("fn vs_program");
                let fs_program = source.contains("fn fs_program");
                let mut wrappers = String::new();
                if vs_program {
                    for stream in ["packed", "model", "custom", "smooth"] {
                        wrappers.push_str(&format!(
                            "@vertex\nfn vs_{stream}_program(@builtin(vertex_index) vertex: u32, \
                             @builtin(instance_index) instance: u32) -> VertexOutput {{\n\
                             \x20   return vs_program(vertex_{stream}(vertex, instance));\n}}\n"
                        ));
                    }
                }
                let full = format!(
                    "{}\nconst ALPHA_CUTOFF: f32 = {cutoff:?};\n{source}\n{wrappers}",
                    self.source
                );
                let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
                    label: Some("voxel pass program"),
                    source: ShaderSource::Wgsl(full.into()),
                });
                ProgramModules {
                    vertex: module.clone(),
                    fragment: (!depth_only || fs_program).then_some(module),
                    wgsl: true,
                    vs_program,
                    fs_program,
                }
            }
            ProgramSource::Glsl { vertex, fragment } => {
                let (vertex, fragment) = glsl_modules(gpu, vertex, fragment, cutoff)?;
                ProgramModules {
                    vertex,
                    fragment: Some(fragment),
                    wgsl: false,
                    vs_program: true,
                    fs_program: true,
                }
            }
            ProgramSource::SpirV { vertex, fragment } => {
                let (vertex, fragment) = spirv_modules(gpu, vertex, fragment)?;
                ProgramModules {
                    vertex,
                    fragment: Some(fragment),
                    wgsl: false,
                    vs_program: true,
                    fs_program: true,
                }
            }
        };
        if self.pass_modules.len() >= 64 {
            self.pass_modules.clear();
            self.pass_pipelines.clear();
        }
        self.pass_modules.insert(key, modules);
        Ok(key)
    }

    #[allow(clippy::too_many_arguments)]
    fn pass_pipeline(
        &mut self,
        gpu: &Gpu,
        stream: u8,
        layer: u8,
        program: &VoxelProgram,
        module_key: u64,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<ProgramPipelineKey> {
        let key = ProgramPipelineKey {
            stream,
            layer,
            program: module_key,
            blend: program.blend.clone(),
            depth_write: program.depth_write,
            depth_compare: program.depth_compare,
            cull: program.cull,
            targets: pass.targets.iter().map(|t| t.format).collect(),
            depth: pass.depth.is_some(),
            group: pass.bind_group.as_ref().map(|(layout, _)| layout.clone()),
        };
        if self.pass_pipelines.contains_key(&key) {
            return Ok(key);
        }
        let modules = &self.pass_modules[&module_key];
        if modules.wgsl && !modules.fs_program && pass.targets.len() > 1 {
            return Err(error(
                "VoxelProgram: extra colour targets need a fs_program to write them",
            ));
        }
        let base = match stream {
            STREAM_PACKED => "vs_packed",
            STREAM_MODEL => "vs_model",
            STREAM_CUSTOM => "vs_custom",
            _ => "vs_smooth",
        };
        let vertex_entry = if !modules.wgsl {
            "main".to_string()
        } else if modules.vs_program {
            format!("{base}_program")
        } else {
            base.to_string()
        };
        let fragment_entry = if !modules.wgsl {
            "main"
        } else if modules.fs_program {
            "fs_program"
        } else {
            "fs_main"
        };
        let targets: Vec<Option<ColorTargetState>> = pass
            .targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                Some(ColorTargetState {
                    format: target.format,
                    blend: program.blend.get(i).copied().flatten(),
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect();
        let layer_constant = [("LAYER", f64::from(layer))];
        let constants: &[(&str, f64)] = if modules.wgsl { &layer_constant } else { &[] };
        let mut layouts = vec![Some(&self.layout)];
        if let Some((layout, _)) = &pass.bind_group {
            layouts.push(Some(layout));
        }
        let pipeline_layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("voxel pass program"),
                bind_group_layouts: &layouts,
                immediate_size: 0,
            });
        let pipeline = gpu
            .device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("voxel pass program"),
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &modules.vertex,
                    entry_point: Some(&vertex_entry),
                    compilation_options: PipelineCompilationOptions {
                        constants,
                        ..Default::default()
                    },
                    buffers: &[],
                },
                primitive: PrimitiveState {
                    cull_mode: program.cull,
                    front_face: FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: pass.depth.as_ref().map(|_| DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(program.depth_write),
                    depth_compare: Some(program.depth_compare),
                    stencil: Default::default(),
                    bias: DepthBiasState::default(),
                }),
                multisample: Default::default(),
                fragment: modules.fragment.as_ref().map(|module| FragmentState {
                    module,
                    entry_point: Some(fragment_entry),
                    compilation_options: PipelineCompilationOptions {
                        constants,
                        ..Default::default()
                    },
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            });
        self.pass_pipelines.insert(key.clone(), pipeline);
        Ok(key)
    }

    /// Records one geometry pass with pack programs: each layer that has a
    /// [`VoxelProgram`] is drawn with its vertex and fragment stages,
    /// render state and the pass's bind group into the pass's targets,
    /// seen from the pass's camera. Use it for every pass of a shader
    /// pack: shadow (the light's camera, a depth target, a `vs_program`
    /// that distorts), main and extra geometry passes. Submit the commands
    /// in order with the frame's other work.
    pub fn prepare_pass(
        &mut self,
        gpu: &Gpu,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<PreparedVoxels> {
        checked(gpu, || self.prepare_pass_inner(gpu, pass))?
    }

    fn prepare_pass_inner(
        &mut self,
        gpu: &Gpu,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<PreparedVoxels> {
        if pass.targets.len() > 8 {
            return Err(error("VoxelGeometryPass: at most 8 colour targets"));
        }
        if pass.targets.is_empty() && pass.depth.is_none() {
            return Err(error("VoxelGeometryPass: needs a colour or depth target"));
        }
        self.frame += 1;
        let origin = pass.camera.position;
        let vp = pass.camera.relative_view_projection();
        if !vp.is_finite() {
            return Err(error("invalid voxel camera"));
        }
        let mut stats = VoxelStats::default();
        if pass.order.is_none() && pass.layers[2].is_some() {
            stats.resorted_chunks = self.resort(gpu, origin);
        }
        let mut encoder = gpu.encoder(&pass.label);
        self.write_frame(gpu, &mut encoder, origin, vp, None, &pass.shading)?;
        let planes = frustum_planes(vp);
        // (layer, record) in draw order.
        let mut draws: Vec<(u8, DrawRecord)> = Vec::new();
        let layers = [Layer::Opaque, Layer::Cutout, Layer::Translucent];
        for (index, layer) in layers.into_iter().enumerate() {
            if pass.layers[index].is_none() {
                continue;
            }
            let skip_facing = pass.face_groups
                && pass.layers[index]
                    .as_ref()
                    .is_some_and(|p| p.cull == Some(Face::Back));
            let records = self.draws.records().filter(|r| r.key.layer == layer);
            match &pass.order {
                Some(order) => {
                    let mut by_chunk: HashMap<ChunkKey, Vec<DrawRecord>> = HashMap::new();
                    for r in records {
                        let key = ChunkKey {
                            grid: r.key.grid,
                            chunk: r.key.chunk,
                            level: r.key.level,
                        };
                        by_chunk.entry(key).or_default().push(*r);
                    }
                    for key in order {
                        for r in by_chunk.remove(key).unwrap_or_default() {
                            stats.records += 1;
                            if skip_facing
                                && !faces_origin(
                                    &self.grid_matrix(self.instance_grid(r.instance), origin),
                                    &r,
                                )
                            {
                                stats.facing_culled += 1;
                                continue;
                            }
                            draws.push((index as u8, r));
                        }
                    }
                }
                None => {
                    let mut visible: Vec<(f32, DrawRecord)> = Vec::new();
                    for r in records {
                        stats.records += 1;
                        let model = self.grid_matrix(self.instance_grid(r.instance), origin);
                        if !box_visible(&planes, &model, r.min, r.max) {
                            stats.cpu_culled += 1;
                        } else if skip_facing && !faces_origin(&model, r) {
                            stats.facing_culled += 1;
                        } else {
                            let distance = model
                                .transform_point3((r.min + r.max) * 0.5)
                                .length_squared();
                            visible.push((distance, *r));
                        }
                    }
                    if layer == Layer::Translucent {
                        visible.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.key.cmp(&b.1.key)));
                    }
                    draws.extend(visible.into_iter().map(|(_, r)| (index as u8, r)));
                }
            }
        }
        // Modules and pipelines for every (layer, stream) drawn.
        let depth_only = pass.targets.is_empty();
        let mut module_keys = [None; 3];
        for (index, program) in pass.layers.iter().enumerate() {
            if let Some(program) = program {
                module_keys[index] = Some(
                    self.program_modules(gpu, program, depth_only)
                        .map_err(|e| error(format!("voxel pass program: {e}")))?,
                );
            }
        }
        let mut pipelines: Vec<(u8, u8, ProgramPipelineKey)> = Vec::new();
        for (layer, r) in &draws {
            let stream = r.key.stream;
            if pipelines.iter().any(|(l, s, _)| l == layer && *s == stream) {
                continue;
            }
            let program = pass.layers[*layer as usize].as_ref().expect("drawn layer");
            let module = module_keys[*layer as usize].expect("compiled");
            let key = self.pass_pipeline(gpu, stream, *layer, program, module, pass)?;
            pipelines.push((*layer, stream, key));
        }
        let mut groups: Vec<(u8, u32, BindGroup)> = Vec::new();
        for (_, r) in &draws {
            if !groups
                .iter()
                .any(|(s, p, _)| *s == r.key.stream && *p == r.page)
            {
                let group = self.group(gpu, r.key.stream, r.page, None);
                groups.push((r.key.stream, r.page, group));
            }
        }
        {
            let colors: Vec<Option<RenderPassColorAttachment>> = pass
                .targets
                .iter()
                .map(|target| {
                    Some(RenderPassColorAttachment {
                        view: &target.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: match target.clear {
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
                    })
                })
                .collect();
            let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some(&pass.label),
                color_attachments: &colors,
                depth_stencil_attachment: pass.depth.as_ref().map(|(view, clear)| {
                    RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: Some(Operations {
                            load: if *clear {
                                LoadOp::Clear(1.0)
                            } else {
                                LoadOp::Load
                            },
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }
                }),
                ..Default::default()
            });
            if let Some((_, group)) = &pass.bind_group {
                render.set_bind_group(1, group, &[]);
            }
            for (layer, r) in &draws {
                let key = &pipelines
                    .iter()
                    .find(|(l, s, _)| l == layer && *s == r.key.stream)
                    .expect("pipeline")
                    .2;
                let group = &groups
                    .iter()
                    .find(|(s, p, _)| *s == r.key.stream && *p == r.page)
                    .expect("group")
                    .2;
                render.set_pipeline(&self.pass_pipelines[key]);
                render.set_bind_group(0, group, &[]);
                if r.key.stream == STREAM_SMOOTH {
                    let buffer = &self.streams[STREAM_SMOOTH as usize].buffers[r.page as usize];
                    render.set_index_buffer(buffer.slice(..), IndexFormat::Uint32);
                    render.draw_indexed(
                        r.first..r.first + r.count,
                        r.base_vertex,
                        r.instance..r.instance + 1,
                    );
                    stats.triangles += r.count as usize / 3;
                } else {
                    render.draw(
                        r.first * 6..(r.first + r.count) * 6,
                        r.instance..r.instance + 1,
                    );
                    stats.triangles += r.count as usize * 2;
                }
                stats.direct_draws += 1;
            }
        }
        Ok(PreparedVoxels {
            commands: encoder.finish(),
            stats,
            submission: self.frame,
        })
    }

    /// Draws `key`'s translucent quads in the game's `order` (indices into
    /// the chunk's translucent quads in upload order) and stops re-sorting
    /// them, for engines whose pixels depend on their own sort (BSP or
    /// topological). The next [`upload`](Self::upload) of the chunk sorts
    /// automatically again. Returns `false` when the chunk has no
    /// translucent quads.
    pub fn set_translucent_order(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        order: &[u32],
    ) -> GraphicsResult<bool> {
        let custom_words = self.custom.as_ref().map(|f| f.words_per_quad as u64);
        let Some(data) = self.chunks.get_mut(&key) else {
            return Ok(false);
        };
        let Some(t) = data.translucent.first_mut() else {
            return Ok(false);
        };
        let per = match t.stream {
            STREAM_CUSTOM => custom_words.unwrap_or(1),
            stream => ELEMENT_BYTES[stream as usize] / 4,
        };
        let quads = t.words.len() / per as usize;
        if order.len() != quads || order.iter().any(|&i| i as usize >= quads) {
            return Err(error(
                "set_translucent_order: give every translucent quad's index once",
            ));
        }
        t.order = order.to_vec();
        t.fixed = true;
        let mut bytes = Vec::new();
        Self::ordered_bytes(&t.words, order, &mut bytes);
        let buffer = &self.streams[t.stream as usize].buffers[t.allocation.page as usize];
        gpu.queue
            .write_buffer(buffer, t.allocation.range.offset, &bytes);
        Ok(true)
    }
}

// naga's stage enum, reached through vulkanic-gal's wgpu re-export (the
// only graphics dependency).
#[cfg(feature = "glsl")]
use vulkanic_gal::naga as shader_ir;

#[cfg(feature = "glsl")]
fn glsl_modules(
    gpu: &Gpu,
    vertex: &str,
    fragment: &str,
    cutoff: f32,
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    let cutoff = format!("{cutoff:?}");
    let defines = [("ALPHA_CUTOFF", cutoff.as_str())];
    let module = |source: &str, stage| {
        gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("voxel pass program (GLSL)"),
            source: ShaderSource::Glsl {
                shader: source.into(),
                stage,
                defines: &defines,
            },
        })
    };
    Ok((
        module(vertex, shader_ir::ShaderStage::Vertex),
        module(fragment, shader_ir::ShaderStage::Fragment),
    ))
}

#[cfg(not(feature = "glsl"))]
fn glsl_modules(_: &Gpu, _: &str, _: &str, _: f32) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    Err(error(
        "GLSL programs need quasar-render-voxel's `glsl` feature",
    ))
}

#[cfg(feature = "spirv")]
fn spirv_modules(
    gpu: &Gpu,
    vertex: &[u32],
    fragment: &[u32],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    let module = |words: &[u32]| {
        gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("voxel pass program (SPIR-V)"),
            source: ShaderSource::SpirV(words.into()),
        })
    };
    Ok((module(vertex), module(fragment)))
}

#[cfg(not(feature = "spirv"))]
fn spirv_modules(_: &Gpu, _: &[u32], _: &[u32]) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    Err(error(
        "SPIR-V programs need quasar-render-voxel's `spirv` feature",
    ))
}
