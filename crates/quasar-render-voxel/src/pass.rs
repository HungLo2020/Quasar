//! Geometry passes with shader-pack programs ([`VoxelRenderer::prepare_pass`]).
//!
//! A shader pack draws terrain several times a frame (shadow, main,
//! extra) with its own vertex and fragment programs, render state, bind
//! group, targets and projection. [`VoxelGeometryPass`] describes one such
//! pass; the renderer keeps owning geometry, instances and grid transforms.

use crate::batch::{Recorder, Runs};
use crate::color::faces_origin;
use crate::upload::{ChunkData, class_code};
use crate::{
    ChunkKey, DEPTH_FORMAT, ELEMENT_BYTES, EncodedVoxels, PreparedVoxels, QuadIndices,
    STREAM_CUSTOM, STREAM_MODEL, STREAM_PACKED, VariantSet, VoxelCamera, VoxelRenderer,
    VoxelShading, VoxelStats,
};
use quasar_frame::{Gpu, GraphicsResult, ProgramInterface, error};
use quasar_math::{DVec3, Frustum};
use quasar_voxel::{Face as VoxelFace, FxHashMap, FxHasher, Layer};
use quasar_voxel_view::DrawRecord;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::Arc;
use vulkanic_gal::*;

/// Shader sources and colour attachments shared with
/// [`RecordRenderer`](quasar_render_3d::RecordRenderer).
pub use quasar_render_3d::{PassSampler, PassTarget, ProgramBindings, ProgramSource, SharedSource};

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
///   [`VoxelGeometryPass`]) and the pass's own from `set = 1` on. In GLSL
///   `ALPHA_CUTOFF` is a preprocessor define. `gl_VertexIndex` is four
///   times the quad's index in the geometry page plus the corner (0 to 3;
///   triangles in [`VoxelGeometryPass::quad_indices`]), or the vertex's index in a smooth mesh.
/// * [`ProgramSource::shared`] wraps any of them so that it is hashed once
///   instead of in every pass.
///
/// [`VoxelPrograms`]: crate::VoxelPrograms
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
    /// In a pass with an [`order`](VoxelGeometryPass::order) or a
    /// [`sequence`](VoxelGeometryPass::sequence): these draws may change
    /// places, because depth decides what shows (default `false`).
    ///
    /// Chunks lie in several geometry pages, mixed more and more as a world
    /// streams, and each change of page takes a call of its own. With this
    /// on, neighbouring draws are put together by page: at most one call per
    /// page and stream for each stretch, in the game's order within a page.
    /// A stretch is all draws of one layer that follow each other, up to one
    /// of a program without `any_order`. In it lower variants are drawn
    /// first, whatever order the game lists them in.
    ///
    /// Turn it on for solid and cutout blocks, not for blended ones, and not
    /// where faces of different chunks lie in the same place.
    pub any_order: bool,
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
            any_order: false,
        }
    }
}

/// The program of one [variant](crate::EncodedLayer::variant) of a layer in a
/// [`VoxelGeometryPass`].
#[derive(Clone, Debug, PartialEq)]
pub struct LayerVariant {
    pub layer: Layer,
    pub variant: u8,
    /// `None`: this pass does not draw the variant.
    pub program: Option<VoxelProgram>,
}

/// One entry of [`VoxelGeometryPass::sequence`]: a chunk's geometry of one
/// layer, in one or more of its variants.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DrawStep {
    pub chunk: ChunkKey,
    pub layer: Layer,
    /// Drawn from the lowest to the highest. One step with several variants
    /// costs less than a step for each. With
    /// [`any_order`](VoxelProgram::any_order), one step per chunk is all a
    /// layer needs.
    pub variants: VariantSet,
}

/// One geometry pass with pack programs ([`VoxelRenderer::prepare_pass`]).
///
/// # Bindings
///
/// Programs read the renderer's resources in group 0: `0` material images
/// (`texture_2d_array`), `1` their sampler, `2` material records, `3` lights,
/// `5` the shadow map (empty here), `6` shadow records, `7` instances, `8`
/// the geometry page being drawn, `9` the frame uniform (view-projection of
/// this pass's camera, camera relative, then shading), `10` grid transforms,
/// `11` [light per cell](VoxelRenderer::set_chunk_light) and `21` a
/// comparison sampler. The pass's [own](Self::bindings) follow from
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
    /// Programs for single [variants](crate::EncodedLayer::variant) of a layer, in
    /// place of its program in [`layers`](Self::layers). Variants not listed
    /// use that one. Variants with equal programs and render state are drawn
    /// together, as if they were one. This is also how a [`Layer::Custom`] layer gets its
    /// programs; only a [`sequence`](Self::sequence) draws those layers.
    pub variants: Vec<LayerVariant>,
    /// The textures, samplers and buffers that the programs use in groups 1,
    /// 2 and so on: as many groups as the device's `max_bind_groups` leaves
    /// after the renderer's group 0 (three on most devices). One list serves
    /// all programs of the pass; each takes what it uses.
    pub bindings: ProgramBindings,
    /// Bind groups that the game made itself, with their layouts, for groups
    /// 1, 2 and so on. [`bindings`](Self::bindings) then has the groups after
    /// them.
    pub bind_groups: Vec<(BindGroupLayout, BindGroup)>,
    /// The game's draw order: chunks drawn in exactly this order in each
    /// layer, one layer after the other, with no frustum culling. `None`:
    /// CPU frustum culling against this pass's camera, translucent chunks
    /// back to front.
    ///
    /// The renderer keeps the last list of each [`label`](Self::label) and
    /// shares it instead of copying it. Hand the same `Arc` over again while
    /// nothing changes: then the lists are not even compared.
    pub order: Option<Arc<[ChunkKey]>>,
    /// The game's draw order across layers and variants: exactly these
    /// steps, in this order, with no frustum culling. For games that draw
    /// by material class, each class in its own chunk order, so that faces
    /// at equal depth resolve as they do elsewhere in the game. Geometry
    /// that is not listed is not drawn, and a step whose chunk has none is
    /// skipped. Shared like [`order`](Self::order); set only one of the two.
    ///
    /// The renderer remembers what the last passes with an order or a
    /// sequence drew, by [`label`](Self::label). While the list, the programs
    /// and all chunks stay the same, a pass is drawn from that for next to no
    /// CPU time ([`VoxelStats::reused_draws`]), so give each pass of a frame
    /// its own label. A pass that skips [face groups](Self::face_groups)
    /// depends on the camera and is worked out every time.
    pub sequence: Option<Arc<[DrawStep]>>,
    /// Order of a chunk's face-direction groups in passes with an
    /// [`order`](Self::order) or [`sequence`](Self::sequence); quads facing
    /// any other way come last. `-X, +X, -Y, +Y, -Z, +Z` by default.
    pub face_order: [VoxelFace; 6],
    /// Skip face-direction groups that cannot face this pass's camera
    /// (default `true`; see [`VoxelPassOptions::face_groups`]), in layers
    /// whose program culls back faces. Turn it off for a pass that wants
    /// every face whatever its culling.
    ///
    /// [`VoxelPassOptions::face_groups`]: crate::VoxelPassOptions::face_groups
    pub face_groups: bool,
    /// The corners of every quad's two triangles (default `0 1 2, 0 2 3`),
    /// for passes that must match another renderer pixel for pixel. Vertex
    /// programs still get `quad * 4 + corner`.
    pub quad_indices: QuadIndices,
}

impl VoxelGeometryPass {
    /// A pass for `camera` with no targets, programs or bindings.
    pub fn new(label: impl Into<String>, camera: VoxelCamera) -> Self {
        Self {
            label: label.into(),
            camera,
            shading: VoxelShading::default(),
            targets: Vec::new(),
            depth: None,
            layers: [None, None, None],
            variants: Vec::new(),
            bindings: ProgramBindings::new(),
            bind_groups: Vec::new(),
            order: None,
            sequence: None,
            face_order: VoxelFace::ALL,
            face_groups: true,
            quad_indices: QuadIndices::default(),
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

/// The program of every layer and variant of a pass, by index.
struct Programs<'a> {
    all: Vec<PassProgram<'a>>,
    /// The key of each one's compiled modules.
    modules: Vec<u64>,
    /// For each one the first that draws just the same. Draws of those share
    /// calls, whatever variants they are of.
    same: Vec<usize>,
    layers: FxHashMap<Layer, usize>,
    /// The variants that don't use their layer's program.
    variants: FxHashMap<(Layer, u8), Option<usize>>,
    /// For each one whether the pass leaves out its quads that face away.
    skips_facing: Vec<bool>,
    /// For each one whether its draws may change places.
    any_order: Vec<bool>,
}

impl<'a> Programs<'a> {
    fn new(pass: &'a VoxelGeometryPass) -> Self {
        let all = pass.programs();
        let depth_only = pass.targets.is_empty();
        let modules: Vec<u64> = all
            .iter()
            .map(|p| module_key(p.program, depth_only))
            .collect();
        let mut first = HashMap::new();
        let same = (0..all.len())
            .map(|i| *first.entry(all[i].draws_like(modules[i])).or_insert(i))
            .collect();
        let skips_facing = all.iter().map(|p| skips_facing(pass, p.program)).collect();
        let any_order = all.iter().map(|p| p.program.any_order).collect();
        let mut layers = FxHashMap::default();
        let mut variants: FxHashMap<_, _> = pass
            .variants
            .iter()
            .map(|v| ((v.layer, v.variant), None))
            .collect();
        for (i, p) in all.iter().enumerate() {
            match p.variant {
                None => _ = layers.insert(p.layer, i),
                Some(variant) => _ = variants.entry((p.layer, variant)).insert_entry(Some(i)),
            }
        }
        Self {
            all,
            modules,
            same,
            layers,
            variants,
            skips_facing,
            any_order,
        }
    }

    /// The one that draws a layer's variant, if the pass draws it.
    fn of(&self, layer: Layer, variant: u8) -> Option<usize> {
        let program = match self.variants.get(&(layer, variant)) {
            Some(own) => *own,
            None => self.layers.get(&layer).copied(),
        };
        program.map(|i| self.same[i])
    }
}

/// What makes a pipeline, apart from the pass and the stream, and whether
/// the draws may change places.
type DrawsLike = (
    u64,
    u8,
    Vec<Option<BlendState>>,
    bool,
    CompareFunction,
    Option<Face>,
    bool,
);

impl PassProgram<'_> {
    /// What programs know their layer by. Only WGSL ones are told (`LAYER`).
    fn layer_code(&self) -> u8 {
        if !matches!(self.program.source.get(), ProgramSource::Wgsl(_)) {
            return 0;
        }
        // The built-in shading keeps alpha in every layer after cutout.
        match self.layer {
            Layer::Opaque => 0,
            Layer::Cutout => 1,
            Layer::Translucent | Layer::Custom(_) => 2,
        }
    }

    fn draws_like(&self, modules: u64) -> DrawsLike {
        let p = self.program;
        (
            modules,
            self.layer_code(),
            p.blend.clone(),
            p.depth_write,
            p.depth_compare,
            p.cull,
            p.any_order,
        )
    }
}

/// Whether a pass leaves out groups of `program`'s quads that face away.
fn skips_facing(pass: &VoxelGeometryPass, program: &VoxelProgram) -> bool {
    pass.face_groups && program.cull == Some(Face::Back)
}

/// What a pass in the game's order drew, for the next one with its label.
#[derive(Default)]
pub(crate) struct Listed {
    label: String,
    /// The frame that used it last.
    used: u64,
    /// What the draws were made from.
    from: ListedFrom,
    /// They were made from the camera too, so they are good for one pass
    /// only.
    once: bool,
    records: usize,
    runs: Runs<usize>,
}

/// Everything the draws of a pass in the game's order follow from.
#[derive(Default)]
struct ListedFrom {
    draw_version: u64,
    order: Option<Arc<[ChunkKey]>>,
    sequence: Option<Arc<[DrawStep]>>,
    /// `None`: nothing was drawn yet.
    face_order: Option<[VoxelFace; 6]>,
    same: Vec<usize>,
    layers: FxHashMap<Layer, usize>,
    variants: FxHashMap<(Layer, u8), Option<usize>>,
    skips_facing: Vec<bool>,
    any_order: Vec<bool>,
}

impl ListedFrom {
    /// Copies it all into the memory of the last time.
    fn set(&mut self, pass: &VoxelGeometryPass, programs: &Programs<'_>, draw_version: u64) {
        self.draw_version = draw_version;
        self.order.clone_from(&pass.order);
        self.sequence.clone_from(&pass.sequence);
        self.face_order = Some(pass.face_order);
        self.same.clone_from(&programs.same);
        self.layers.clone_from(&programs.layers);
        self.variants.clone_from(&programs.variants);
        self.skips_facing.clone_from(&programs.skips_facing);
        self.any_order.clone_from(&programs.any_order);
    }

    fn is(&self, pass: &VoxelGeometryPass, programs: &Programs<'_>, draw_version: u64) -> bool {
        self.draw_version == draw_version
            && self.face_order == Some(pass.face_order)
            && self.same == programs.same
            && self.skips_facing == programs.skips_facing
            && self.any_order == programs.any_order
            && self.layers == programs.layers
            && self.variants == programs.variants
            && self.order == pass.order
            && self.sequence == pass.sequence
    }
}

/// How many passes in the game's order are remembered: more than a frame
/// has, and few enough that labels which never come back cost little.
const MOST_LISTED: usize = 32;

/// Compiled modules of one program.
pub(crate) struct ProgramModules {
    vertex: ShaderModule,
    /// `None`: depth-only (no fragment stage).
    fragment: Option<ShaderModule>,
    /// WGSL: entry points are suffixed per stream; otherwise `main`.
    wgsl: bool,
    vs_program: bool,
    fs_program: bool,
    /// What the program uses of the pass's own groups, once a pass with
    /// [`VoxelGeometryPass::bindings`] asked.
    interface: Option<ProgramInterface>,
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
    program.source.key().hash(&mut hasher);
    program.alpha_cutoff.map(f32::to_bits).hash(&mut hasher);
    hasher.finish() ^ u64::from(depth_only)
}

impl VoxelRenderer {
    /// A WGSL program with the voxel shader in front, and whether it has a
    /// vertex and a fragment stage of its own.
    fn full_source(&self, source: &str, cutoff: f32) -> (String, bool, bool) {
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
        (full, vs_program, fs_program)
    }

    /// Finds out what a compiled program uses of the pass's own groups.
    fn program_interface(&mut self, program: &VoxelProgram, key: u64) -> GraphicsResult<()> {
        if self.pass_modules[&key].interface.is_some() {
            return Ok(());
        }
        let cutoff = program.alpha_cutoff.unwrap_or(-1.0);
        let interface = match program.source.get() {
            ProgramSource::Wgsl(source) => {
                let (full, ..) = self.full_source(source, cutoff);
                // The renderer's own stages only read group 0, and what one
                // of the wrappers uses, all do.
                let own = |entry: &str| entry == "fs_program" || entry == "vs_packed_program";
                ProgramSource::Wgsl(full).interface(&[], own)?
            }
            source => {
                let cutoff = format!("{cutoff:?}");
                source.interface(&[("ALPHA_CUTOFF", &cutoff)], |_| true)?
            }
        };
        let modules = self.pass_modules.get_mut(&key).expect("just read");
        modules.interface = Some(interface);
        Ok(())
    }

    fn program_modules(
        &mut self,
        gpu: &Gpu,
        program: &VoxelProgram,
        key: u64,
        depth_only: bool,
    ) -> GraphicsResult<()> {
        if self.pass_modules.contains_key(&key) {
            return Ok(());
        }
        let cutoff = program.alpha_cutoff.unwrap_or(-1.0);
        let modules = match program.source.get() {
            ProgramSource::Wgsl(source) => {
                let (full, vs_program, fs_program) = self.full_source(source, cutoff);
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
                    interface: None,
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
                    interface: None,
                }
            }
        };
        self.pass_modules.insert(key, modules);
        Ok(())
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
        bound: Option<usize>,
    ) -> GraphicsResult<RenderPipeline> {
        let given = pass.bind_groups.iter().map(|(layout, _)| layout);
        let own = bound.map(|i| &self.pass_binder.bound(i).layouts.groups);
        let groups: Vec<_> = given.chain(own.into_iter().flatten()).cloned().collect();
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
            groups,
        };
        if let Some(pipeline) = self.pass_pipelines.get(&key) {
            return Ok(pipeline.clone());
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
        layouts.extend(key.groups.iter().map(Some));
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
        self.pass_pipelines.insert(key, pipeline.clone());
        Ok(pipeline)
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
        self.prepare_with(gpu, |this| {
            let mut encoder = gpu.encoder(&pass.label);
            let encoded = this.encode_pass_inner(gpu, &mut encoder, pass)?;
            Ok(PreparedVoxels {
                commands: encoder.finish(),
                stats: encoded.stats,
                submission: encoded.submission,
            })
        })
    }

    /// [`prepare_pass`](Self::prepare_pass) into the caller's own `encoder`,
    /// for a game that draws voxels in the middle of a frame it records
    /// itself: no command buffer of its own.
    ///
    /// No render pass may be open on `encoder`. It also gets the uploads of
    /// what changed since the last pass, so submit it, before anything that
    /// is prepared later. After an error it may hold part of the pass: drop
    /// it. Validation errors in recorded commands surface when the caller
    /// finishes the encoder.
    pub fn encode_pass(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<EncodedVoxels> {
        self.prepare_with(gpu, |this| this.encode_pass_inner(gpu, encoder, pass))
    }

    fn encode_pass_inner(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<EncodedVoxels> {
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
        let programs = Programs::new(pass);
        let ordered = pass.order.is_some() || pass.sequence.is_some();
        if !ordered && programs.all.iter().any(|p| p.layer == Layer::Translucent) {
            stats.resorted_chunks = self.resort(origin, None);
        }
        self.upload_orders(gpu, encoder);
        self.write_frame(gpu, encoder, origin, vp, None, &pass.shading)?;
        let mut listed = ordered.then(|| self.take_listed(&pass.label));
        let mut culled;
        let runs = if let Some(listed) = &mut listed {
            self.list(gpu, pass, &programs, origin, listed, &mut stats);
            &mut listed.runs
        } else {
            culled = self.culled_draws(pass, &programs, origin, &Frustum::new(vp), &mut stats);
            &mut culled
        };
        runs.quad_indices = pass.quad_indices;
        // Modules and pipelines for every (program, stream) drawn.
        let depth_only = pass.targets.is_empty();
        let modules = &programs.modules;
        let missing = modules
            .iter()
            .filter(|key| !self.pass_modules.contains_key(key))
            .count();
        // Makes room before the first program: all of this pass's stay.
        if missing > 0 && self.pass_modules.len() + missing > 64 {
            self.pass_modules.clear();
            self.pass_pipelines.clear();
        }
        for (p, key) in programs.all.iter().zip(modules) {
            self.program_modules(gpu, p.program, *key, depth_only)
                .map_err(|e| error(format!("voxel pass program: {e}")))?;
        }
        // What the pass gives each program, by index.
        let mut bound: Vec<Option<usize>> = vec![None; programs.all.len()];
        self.pass_binder.start();
        if !pass.bindings.is_empty() {
            let first = 1 + pass.bind_groups.len() as u32;
            for (key, p) in modules.iter().zip(&programs.all) {
                self.program_interface(p.program, *key)?;
            }
            for (key, bound) in modules.iter().zip(&mut bound) {
                let interface = self.pass_modules[key].interface.as_ref();
                let interface = interface.expect("found above");
                let ready = self
                    .pass_binder
                    .bind(gpu, interface, &pass.bindings, first)?;
                *bound = Some(ready);
            }
        }
        let blocks = self.pass_binder.finish(gpu);
        stats.bind_groups_created = self.pass_binder.bind_groups_created();
        let mut pipelines: HashMap<(usize, u8), RenderPipeline> = HashMap::new();
        for run in &runs.runs {
            if pipelines.contains_key(&(run.program, run.stream)) {
                continue;
            }
            let program = &programs.all[run.program];
            let layer = program.layer_code();
            let modules = modules[run.program];
            let bound = bound[run.program];
            let program = program.program;
            let pipeline =
                self.pass_pipeline(gpu, run.stream, layer, program, modules, pass, bound)?;
            pipelines.insert((run.program, run.stream), pipeline);
        }
        self.upload_runs(gpu, encoder, runs)?;
        let groups = self.run_groups(gpu, runs);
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
            let first = 1 + pass.bind_groups.len() as u32;
            let mut recorder = Recorder::new(&mut render);
            let mut set: Vec<Option<&(BindGroup, Vec<DynamicOffset>)>> = Vec::new();
            for (run, group) in runs.runs.iter().zip(&groups) {
                if let Some(bound) = bound[run.program] {
                    let own = &self.pass_binder.bound(bound).groups;
                    set.resize(set.len().max(own.len()), None);
                    for (index, (group, set)) in (first..).zip(own.iter().zip(&mut set)) {
                        if set.replace(group) != Some(group) {
                            recorder.pass.set_bind_group(index, &group.0, &group.1);
                        }
                    }
                }
                let pipeline = &pipelines[&(run.program, run.stream)];
                self.record_run(&mut recorder, pipeline, group, runs, run, &mut stats);
            }
            if let Some(blocks) = blocks {
                render.on_submitted_work_done(move || drop(blocks));
            }
        }
        if let Some(listed) = listed {
            self.keep_listed(listed);
        }
        Ok(EncodedVoxels {
            stats,
            submission: self.frame,
        })
    }

    /// What the last pass called `label` drew, or an empty one.
    fn take_listed(&mut self, label: &str) -> Listed {
        match self.listed.iter().position(|l| l.label == label) {
            Some(at) => self.listed.swap_remove(at),
            None => Listed {
                label: label.to_string(),
                ..Listed::default()
            },
        }
    }

    fn keep_listed(&mut self, mut listed: Listed) {
        if self.listed.len() == MOST_LISTED {
            let oldest = (0..MOST_LISTED).min_by_key(|i| self.listed[*i].used);
            self.listed.swap_remove(oldest.unwrap_or_default());
        }
        listed.used = self.frame;
        self.listed.push(listed);
    }

    /// Brings `listed` up to date with a pass in the game's order. Its runs
    /// have indices into `programs`.
    fn list(
        &self,
        gpu: &Gpu,
        pass: &VoxelGeometryPass,
        programs: &Programs<'_>,
        origin: DVec3,
        listed: &mut Listed,
        stats: &mut VoxelStats,
    ) {
        let version = self.draw_version;
        if !listed.once && listed.from.is(pass, programs, version) {
            stats.records = listed.records;
            stats.reused_draws = listed.runs.draw_count();
            self.keep_args(gpu, &mut listed.runs);
            return;
        }
        listed.runs.clear();
        let any_camera = self.ordered_draws(pass, programs, origin, &mut listed.runs, stats);
        listed.records = stats.records;
        listed.once = !any_camera;
        if any_camera {
            listed.from.set(pass, programs, version);
        }
    }

    /// Fills `runs` with what a pass in the game's own order draws. Returns
    /// whether they are the same for every camera.
    fn ordered_draws(
        &self,
        pass: &VoxelGeometryPass,
        programs: &Programs<'_>,
        origin: DVec3,
        runs: &mut Runs<usize>,
        stats: &mut VoxelStats,
    ) -> bool {
        let mut rank = [6u8; 6];
        for (at, face) in (0u8..).zip(pass.face_order) {
            rank[face.index()] = at;
        }
        // Chunks keep their records in the usual order of faces.
        let resorts = pass.face_order != VoxelFace::ALL;
        let mut any_camera = true;
        let mut sorted: Vec<DrawRecord> = Vec::new();
        let models = self.grid_matrices(origin);
        // The program of each class so far, and which one was drawn last. Most
        // draws are of the same class or, chunk after chunk, of the next.
        let mut known: Vec<(u32, Option<usize>)> = Vec::new();
        let mut last = 0;
        // Draws what `chunk` has of a layer's `variants`.
        let mut step = |chunk: &ChunkData, layer: Layer, variants: VariantSet| {
            let (from, to) = (class_code(layer, 0), class_code(layer, u8::MAX));
            let classes = chunk.classes.iter().skip_while(|c| c.code < from);
            for class in classes.take_while(|c| c.code <= to) {
                if !variants.contains((class.code - from) as u8) {
                    continue;
                }
                let mut records = &chunk.records[class.first as usize..][..class.count as usize];
                let is = |at: usize| known.get(at).is_some_and(|k| k.0 == class.code);
                if !is(last) {
                    let next = [last + 1, 0].into_iter().find(|at| is(*at));
                    let next = next.or_else(|| known.iter().position(|k| k.0 == class.code));
                    let next = next.unwrap_or_else(|| {
                        known.push((class.code, programs.of(layer, records[0].key.variant)));
                        known.len() - 1
                    });
                    // Layers stay in the game's order.
                    if known[last].0 >> 8 != class.code >> 8 {
                        runs.settle();
                    }
                    last = next;
                }
                let program = known[last].1;
                let Some(program) = program else {
                    continue;
                };
                stats.records += records.len();
                if resorts && records.len() > 1 {
                    sorted.clear();
                    sorted.extend_from_slice(records);
                    sorted.sort_unstable_by_key(|r| {
                        let face = r.key.facing.map_or(7, |face| rank[face.index()]);
                        (r.key.stream, face)
                    });
                    records = &sorted;
                }
                for r in records {
                    if r.key.facing.is_some() && programs.skips_facing[program] {
                        any_camera = false;
                        let grid = self.instance_grid(r.instance) as usize;
                        if !faces_origin(&models[grid], r) {
                            stats.facing_culled += 1;
                            continue;
                        }
                    }
                    if programs.any_order[program] {
                        runs.push_loose(class.code, program, r);
                    } else {
                        runs.push(program, r);
                    }
                }
            }
        };
        if let Some(sequence) = &pass.sequence {
            for entry in sequence.iter() {
                if let Some(chunk) = self.chunks.get(&entry.chunk) {
                    step(chunk, entry.layer, entry.variants);
                }
            }
        } else if let Some(order) = &pass.order {
            // Once per chunk, however often it is listed.
            let mut seen = HashSet::<_, BuildHasherDefault<FxHasher>>::default();
            let listed = order.iter().filter(|key| seen.insert(**key));
            let chunks: Vec<&ChunkData> = listed.filter_map(|key| self.chunks.get(key)).collect();
            for layer in LAYERS {
                for chunk in &chunks {
                    step(chunk, layer, VariantSet::ALL);
                }
            }
        }
        runs.settle();
        any_camera
    }

    /// What a pass without an order draws: everything its camera can see,
    /// translucent records back to front.
    fn culled_draws(
        &self,
        pass: &VoxelGeometryPass,
        programs: &Programs<'_>,
        origin: DVec3,
        frustum: &Frustum,
        stats: &mut VoxelStats,
    ) -> Runs<usize> {
        let mut runs = Runs::default();
        let models = self.grid_matrices(origin);
        for layer in LAYERS {
            let mut visible: Vec<(f32, usize, &DrawRecord)> = Vec::new();
            for r in self.draws.records().filter(|r| r.key.layer == layer) {
                let Some(program) = programs.of(layer, r.key.variant) else {
                    continue;
                };
                stats.records += 1;
                let model = &models[self.instance_grid(r.instance) as usize];
                if !frustum.sees_box_in(model, r.min, r.max) {
                    stats.cpu_culled += 1;
                } else if skips_facing(pass, programs.all[program].program)
                    && !faces_origin(model, r)
                {
                    stats.facing_culled += 1;
                } else {
                    let distance = model
                        .transform_point3((r.min + r.max) * 0.5)
                        .length_squared();
                    visible.push((distance, program, r));
                }
            }
            if layer == Layer::Translucent {
                visible.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2.key.cmp(&b.2.key)));
            }
            for (_, program, r) in visible {
                if layer == Layer::Translucent {
                    runs.push(program, r);
                } else {
                    let class = class_code(layer, r.key.variant);
                    runs.push_loose(class, program, r);
                }
            }
            runs.settle();
        }
        runs
    }

    /// Draws `key`'s translucent quads in the game's `order` (indices into
    /// the chunk's translucent quads in upload order) and stops re-sorting
    /// them, for engines whose pixels depend on their own sort (BSP or
    /// topological). The next [`upload`](Self::upload) of the chunk sorts
    /// automatically again. Returns `false` when the chunk has no
    /// translucent quads of [variant](crate::EncodedLayer::variant) 0.
    pub fn set_translucent_order(&mut self, key: ChunkKey, order: &[u32]) -> GraphicsResult<bool> {
        self.set_translucent_variant_order(key, 0, order)
    }

    /// [`Self::set_translucent_order`] for the quads of one
    /// [variant](crate::EncodedLayer::variant).
    pub fn set_translucent_variant_order(
        &mut self,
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
        let mut seen = vec![false; quads];
        let is_new = |i: &u32| {
            let seen = seen.get_mut(*i as usize);
            seen.is_some_and(|seen| !std::mem::replace(seen, true))
        };
        if order.len() != quads || !order.iter().all(is_new) {
            return Err(error(
                "set_translucent_order: give every translucent quad's index once",
            ));
        }
        t.order = order.to_vec();
        t.fixed = true;
        t.stale = true;
        self.stale_orders.push(key);
        Ok(true)
    }
}
