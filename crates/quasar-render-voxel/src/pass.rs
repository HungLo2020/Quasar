//! Geometry passes with shader-pack programs ([`VoxelRenderer::prepare_pass`]).
//!
//! A shader pack draws terrain several times a frame (shadow, main,
//! extra) with its own vertex and fragment programs, render state, bind
//! group, targets and projection. [`VoxelGeometryPass`] describes one such
//! pass; the renderer keeps owning geometry, instances and grid transforms.

use super::*;
use std::hash::{Hash, Hasher};

/// Shader sources and colour attachments shared with
/// [`RecordRenderer`](quasar_render_3d::RecordRenderer).
pub use quasar_render_3d::{PassTarget, ProgramSource};

/// One layer's program and render state in a [`VoxelGeometryPass`].
///
/// * [`ProgramSource::Wgsl`] is appended to the voxel shader. It may define
///   `fn vs_program(v: VertexOutput) -> VertexOutput` (runs after the
///   renderer decodes a vertex: move it, change `clip`, fill `custom`) and
///   `@fragment fn fs_program(..)` (see [`VoxelPrograms`] for what it can
///   call). Without `fs_program` the built-in shading writes colour.
///   `ALPHA_CUTOFF` (an `f32` constant) holds
///   [`alpha_cutoff`](Self::alpha_cutoff) (`-1` when unset).
/// * [`ProgramSource::Glsl`] (feature `glsl`) and [`ProgramSource::SpirV`]
///   (feature `spirv`) are complete stages with entry point `main`. They
///   read the renderer's resources at `set = 0` (bindings in
///   [`VoxelGeometryPass`]) and the pass's bind groups from `set = 1` on. In GLSL
///   `ALPHA_CUTOFF` is a preprocessor define.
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

/// The program of one [variant](EncodedLayer::variant) of a layer in a
/// [`VoxelGeometryPass`].
#[derive(Clone, Debug, PartialEq)]
pub struct LayerVariant {
    pub layer: Layer,
    pub variant: u8,
    /// `None`: this pass does not draw the variant.
    pub program: Option<VoxelProgram>,
}

/// One entry of [`VoxelGeometryPass::sequence`]: a chunk's geometry of one
/// layer and variant.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DrawStep {
    pub chunk: ChunkKey,
    pub layer: Layer,
    pub variant: u8,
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
/// and `21` a comparison sampler. The pass's own bind groups follow from
/// group 1: uniform blocks the game fills, shadow maps, earlier passes'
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
    /// Programs for single [variants](EncodedLayer::variant) of a layer, in
    /// place of its program in [`layers`](Self::layers). Variants not listed
    /// use that one. This is also how a [`Layer::Custom`] layer gets its
    /// programs; only a [`sequence`](Self::sequence) draws those layers.
    pub variants: Vec<LayerVariant>,
    /// The pass's bind groups with their layouts, bound as groups 1, 2 and
    /// so on: as many as the device's `max_bind_groups` leaves after the
    /// renderer's group 0 (three on most devices).
    pub bind_groups: Vec<(BindGroupLayout, BindGroup)>,
    /// The game's draw order: chunks drawn in exactly this order in each
    /// layer, one layer after the other, with no frustum culling. `None`:
    /// CPU frustum culling against this pass's camera, translucent chunks
    /// back to front.
    pub order: Option<Vec<ChunkKey>>,
    /// The game's draw order across layers and variants: exactly these
    /// steps, in this order, with no frustum culling. For games that draw
    /// by material class, each class in its own chunk order, so that faces
    /// at equal depth resolve as they do elsewhere in the game. Geometry
    /// that is not listed is not drawn, and a step whose chunk has none is
    /// skipped. Set this or [`order`](Self::order), not both.
    pub sequence: Option<Vec<DrawStep>>,
    /// Order of a chunk's face-direction groups in passes with an
    /// [`order`](Self::order) or [`sequence`](Self::sequence); quads facing
    /// any other way come last. `-X, +X, -Y, +Y, -Z, +Z` by default.
    pub face_order: [VoxelFace; 6],
    /// Skip face-direction groups that cannot face this pass's camera
    /// (default `true`; see [`VoxelPassOptions::face_groups`]), in layers
    /// whose program culls back faces. Turn it off for a pass that wants
    /// every face whatever its culling.
    pub face_groups: bool,
}

impl VoxelGeometryPass {
    /// A pass for `camera` with no targets, programs or bind groups.
    pub fn new(label: impl Into<String>, camera: VoxelCamera) -> Self {
        Self {
            label: label.into(),
            camera,
            shading: VoxelShading::default(),
            targets: Vec::new(),
            depth: None,
            layers: [None, None, None],
            variants: Vec::new(),
            bind_groups: Vec::new(),
            order: None,
            sequence: None,
            face_order: VoxelFace::ALL,
            face_groups: true,
        }
    }

    /// Every program of the pass: the layers' own, then the variants'.
    fn programs(&self) -> Vec<PassProgram<'_>> {
        let layers = LAYERS.into_iter().zip(&self.layers);
        let layers = layers.map(|(layer, p)| (layer, None, p));
        let variants = self
            .variants
            .iter()
            .map(|v| (v.layer, Some(v.variant), &v.program));
        layers
            .chain(variants)
            .filter_map(|(layer, variant, program)| {
                Some(PassProgram {
                    layer,
                    variant,
                    program: program.as_ref()?,
                })
            })
            .collect()
    }

    /// The index in `programs` ([`programs`](Self::programs)) of the one that
    /// draws a layer's variant.
    fn program_of(&self, programs: &[PassProgram], layer: Layer, variant: u8) -> Option<usize> {
        let listed = |v: &LayerVariant| v.layer == layer && v.variant == variant;
        let variant = self.variants.iter().any(listed).then_some(variant);
        programs
            .iter()
            .position(|p| p.layer == layer && p.variant == variant)
    }
}

/// The layers of [`VoxelGeometryPass::layers`], in draw order.
const LAYERS: [Layer; 3] = [Layer::Opaque, Layer::Cutout, Layer::Translucent];

/// A program that a pass draws with, for one variant or for the rest of the
/// layer (`None`).
struct PassProgram<'a> {
    layer: Layer,
    variant: Option<u8>,
    program: &'a VoxelProgram,
}

/// Whether a pass leaves out groups of `program`'s quads that face away.
fn skips_facing(pass: &VoxelGeometryPass, program: &VoxelProgram) -> bool {
    pass.face_groups && program.cull == Some(Face::Back)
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
    groups: Vec<BindGroupLayout>,
}

/// Identifies a program's compiled modules.
fn module_key(program: &VoxelProgram, depth_only: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match &program.source {
        ProgramSource::Wgsl(s) => (0u8, s).hash(&mut hasher),
        ProgramSource::Glsl { vertex, fragment } => (1u8, vertex, fragment).hash(&mut hasher),
        ProgramSource::SpirV { vertex, fragment } => (2u8, vertex, fragment).hash(&mut hasher),
    }
    program.alpha_cutoff.map(f32::to_bits).hash(&mut hasher);
    hasher.finish() ^ u64::from(depth_only)
}

impl VoxelRenderer {
    fn program_modules(
        &mut self,
        gpu: &Gpu,
        program: &VoxelProgram,
        depth_only: bool,
    ) -> GraphicsResult<u64> {
        let key = module_key(program, depth_only);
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
            source => {
                let cutoff = format!("{cutoff:?}");
                let defines = [("ALPHA_CUTOFF", cutoff.as_str())];
                let (vertex, fragment) = source.compile(gpu, "voxel pass program", &defines)?;
                ProgramModules {
                    vertex,
                    fragment: Some(fragment),
                    wgsl: false,
                    vs_program: true,
                    fs_program: true,
                }
            }
        };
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
            groups: pass.bind_groups.iter().map(|(l, _)| l.clone()).collect(),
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
        layouts.extend(pass.bind_groups.iter().map(|(layout, _)| Some(layout)));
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
    /// render state and the pass's bind groups into the pass's targets,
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
        let most = gpu.device.limits().max_bind_groups as usize - 1;
        if pass.bind_groups.len() > most {
            return Err(error(format!(
                "VoxelGeometryPass: at most {most} bind groups on this device"
            )));
        }
        self.frame += 1;
        let origin = pass.camera.position;
        let vp = pass.camera.relative_view_projection();
        if !vp.is_finite() {
            return Err(error("invalid voxel camera"));
        }
        if pass.order.is_some() && pass.sequence.is_some() {
            return Err(error("VoxelGeometryPass: set order or sequence, not both"));
        }
        let mut stats = VoxelStats::default();
        let programs = pass.programs();
        let ordered = pass.order.is_some() || pass.sequence.is_some();
        if !ordered && programs.iter().any(|p| p.layer == Layer::Translucent) {
            stats.resorted_chunks = self.resort(gpu, origin);
        }
        let mut encoder = gpu.encoder(&pass.label);
        self.write_frame(gpu, &mut encoder, origin, vp, None, &pass.shading)?;
        // (program, record) in draw order.
        let draws = if ordered {
            self.ordered_draws(pass, &programs, origin, &mut stats)
        } else {
            self.culled_draws(pass, &programs, origin, &frustum_planes(vp), &mut stats)
        };
        // Modules and pipelines for every (program, stream) drawn.
        let depth_only = pass.targets.is_empty();
        let missing = programs
            .iter()
            .filter(|p| {
                let key = module_key(p.program, depth_only);
                !self.pass_modules.contains_key(&key)
            })
            .count();
        // Makes room before the first program: all of this pass's stay.
        if missing > 0 && self.pass_modules.len() + missing > 64 {
            self.pass_modules.clear();
            self.pass_pipelines.clear();
        }
        let modules = programs
            .iter()
            .map(|p| {
                self.program_modules(gpu, p.program, depth_only)
                    .map_err(|e| error(format!("voxel pass program: {e}")))
            })
            .collect::<GraphicsResult<Vec<u64>>>()?;
        let mut pipelines: Vec<(usize, u8, ProgramPipelineKey)> = Vec::new();
        for (index, r) in &draws {
            let stream = r.key.stream;
            if pipelines.iter().any(|(i, s, _)| i == index && *s == stream) {
                continue;
            }
            let PassProgram { layer, program, .. } = programs[*index];
            // The built-in shading keeps alpha in every layer after cutout.
            let layer = match layer {
                Layer::Opaque => 0,
                Layer::Cutout => 1,
                Layer::Translucent | Layer::Custom(_) => 2,
            };
            let key = self.pass_pipeline(gpu, stream, layer, program, modules[*index], pass)?;
            pipelines.push((*index, stream, key));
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
            let colors: Vec<_> = pass.targets.iter().map(|t| Some(t.attachment())).collect();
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
            for (index, (_, group)) in (1..).zip(&pass.bind_groups) {
                render.set_bind_group(index, group, &[]);
            }
            for (index, r) in &draws {
                let key = &pipelines
                    .iter()
                    .find(|(i, s, _)| i == index && *s == r.key.stream)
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

    /// What a pass with the game's own order draws: indices into `programs`
    /// with their records.
    fn ordered_draws(
        &self,
        pass: &VoxelGeometryPass,
        programs: &[PassProgram<'_>],
        origin: DVec3,
        stats: &mut VoxelStats,
    ) -> Vec<(usize, DrawRecord)> {
        let mut rank = [6u8; 6];
        for (at, face) in (0u8..).zip(pass.face_order) {
            rank[face.index()] = at;
        }
        let mut draws = Vec::new();
        let mut step = |key: &ChunkKey, layer: Layer, variant: Option<u8>| {
            let Some(chunk) = self.chunks.get(key) else {
                return;
            };
            let mut keys: Vec<DrawKey> = chunk
                .keys
                .iter()
                .filter(|k| k.layer == layer && variant.is_none_or(|v| k.variant == v))
                .copied()
                .collect();
            keys.sort_unstable_by_key(|k| {
                let face = k.facing.map_or(7, |face| rank[face.index()]);
                (k.variant, k.stream, face)
            });
            for r in keys.iter().filter_map(|key| self.draws.get(key)) {
                let Some(program) = pass.program_of(programs, layer, r.key.variant) else {
                    continue;
                };
                stats.records += 1;
                if skips_facing(pass, programs[program].program)
                    && !faces_origin(&self.grid_matrix(self.instance_grid(r.instance), origin), r)
                {
                    stats.facing_culled += 1;
                    continue;
                }
                draws.push((program, *r));
            }
        };
        if let Some(sequence) = &pass.sequence {
            for entry in sequence {
                step(&entry.chunk, entry.layer, Some(entry.variant));
            }
        } else if let Some(order) = &pass.order {
            // Once per chunk, however often it is listed.
            let mut seen = std::collections::HashSet::new();
            let chunks: Vec<&ChunkKey> = order.iter().filter(|key| seen.insert(**key)).collect();
            for layer in LAYERS {
                for key in &chunks {
                    step(key, layer, None);
                }
            }
        }
        draws
    }

    /// What a pass without an order draws: everything its camera can see,
    /// translucent records back to front.
    fn culled_draws(
        &self,
        pass: &VoxelGeometryPass,
        programs: &[PassProgram<'_>],
        origin: DVec3,
        planes: &[[f32; 4]; 6],
        stats: &mut VoxelStats,
    ) -> Vec<(usize, DrawRecord)> {
        let mut draws = Vec::new();
        for layer in LAYERS {
            let mut visible: Vec<(f32, usize, DrawRecord)> = Vec::new();
            for r in self.draws.records().filter(|r| r.key.layer == layer) {
                let Some(program) = pass.program_of(programs, layer, r.key.variant) else {
                    continue;
                };
                stats.records += 1;
                let model = self.grid_matrix(self.instance_grid(r.instance), origin);
                if !box_visible(planes, &model, r.min, r.max) {
                    stats.cpu_culled += 1;
                } else if skips_facing(pass, programs[program].program) && !faces_origin(&model, r)
                {
                    stats.facing_culled += 1;
                } else {
                    let distance = model
                        .transform_point3((r.min + r.max) * 0.5)
                        .length_squared();
                    visible.push((distance, program, *r));
                }
            }
            if layer == Layer::Translucent {
                visible.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2.key.cmp(&b.2.key)));
            }
            draws.extend(visible.into_iter().map(|(_, program, r)| (program, r)));
        }
        draws
    }

    /// Draws `key`'s translucent quads in the game's `order` (indices into
    /// the chunk's translucent quads in upload order) and stops re-sorting
    /// them, for engines whose pixels depend on their own sort (BSP or
    /// topological). The next [`upload`](Self::upload) of the chunk sorts
    /// automatically again. Returns `false` when the chunk has no
    /// translucent quads of [variant](EncodedLayer::variant) 0.
    pub fn set_translucent_order(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        order: &[u32],
    ) -> GraphicsResult<bool> {
        self.set_translucent_variant_order(gpu, key, 0, order)
    }

    /// [`Self::set_translucent_order`] for the quads of one
    /// [variant](EncodedLayer::variant).
    pub fn set_translucent_variant_order(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        variant: u8,
        order: &[u32],
    ) -> GraphicsResult<bool> {
        let custom_words = self.custom.as_ref().map(|f| f.words_per_quad as u64);
        let Some(data) = self.chunks.get_mut(&key) else {
            return Ok(false);
        };
        let Some(t) = data.translucent.iter_mut().find(|t| t.variant == variant) else {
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
