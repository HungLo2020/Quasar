//! Geometry passes with shader-pack programs ([`VoxelRenderer::prepare_pass`]).
//!
//! A shader pack draws terrain several times a frame (shadow, main,
//! extra) with its own vertex and fragment programs, render state, bind
//! group, targets and projection. [`VoxelGeometryPass`] describes one such
//! pass; the renderer keeps owning geometry, instances and grid transforms.

use crate::batch::{Args, Recorder, Runs};
use crate::cull::{Culls, Occluders, Sight};
use crate::facing::faces;
use crate::pass_programs::{check_pass, module_key};
use crate::retire::InUse;
use crate::upload::class_code;
use crate::{
    ChunkKey, CullMode, DEPTH_FORMAT, ELEMENT_BYTES, EncodedVoxels, PreparedVoxels, QuadIndices,
    STREAM_CUSTOM, STREAM_PACKED, STREAM_SMOOTH, VariantSet, VoxelCamera, VoxelRenderer,
    VoxelShading, VoxelStats,
};
use quasar_frame::{
    BlocksInUse, BoundProgram, Gpu, GraphicsResult, ProgramBinder, StagingBatch, error,
};
use quasar_math::{DVec3, Frustum};
use quasar_voxel::{Face as VoxelFace, FxHashMap, Layer};
use quasar_voxel_view::DrawRecord;
use std::collections::HashMap;
use std::sync::Arc;
use vulkanic_gal::*;

/// Shader sources, colour attachments and their formats shared with
/// [`RecordRenderer`](quasar_render_3d::RecordRenderer).
pub use quasar_render_3d::{
    BindingKind, PassFormats, PassSampler, PassTarget, ProgramBindings, ProgramSource, SharedSource,
};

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
    /// Which way round a quad's corners go on the screen when it faces the
    /// camera (default `Ccw`). Give `Cw` when the program draws upside down,
    /// with y turned down. Then [`cull`](Self::cull) and
    /// `@builtin(front_facing)` still mean the same faces, and the pass can
    /// [skip face groups](VoxelGeometryPass::face_groups).
    pub front_face: FrontFace,
    /// In a pass with an [`order`](VoxelGeometryPass::order) or a
    /// [`sequence`](VoxelGeometryPass::sequence): these draws may change
    /// places, because depth decides what shows (default `false`).
    ///
    /// Chunks lie in several geometry pages, mixed more and more as a world
    /// streams, and each change of page takes a call of its own. With this
    /// on, neighbouring draws are put together by page: at most one call per
    /// page and stream for each stretch, in the game's order within a page.
    /// A stretch is all draws of one layer that follow each other, up to one
    /// of a program without `any_order`. In it, variants of one program that
    /// are neighbours by number stay together, and those of other programs come
    /// one after another.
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
            front_face: FrontFace::Ccw,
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
    /// Drawn from the lowest to the highest. Those with neighbouring numbers and
    /// one program are a single draw where their geometry follows each other,
    /// as it does within an upload. One step with several variants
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
/// comparison sampler. An instance is 32 bytes: the chunk's origin (3 floats)
/// and scale, the index of its grid, the [`user`](crate::EncodedLayer::user)
/// value of the draw, and two numbers for its light. The pass's [own](Self::bindings) follow from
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
    /// sequence drew, by [`label`](Self::label). While the list, its chunks
    /// and the programs stay the same, a pass is drawn from that for next to
    /// no CPU time ([`VoxelStats::reused_draws`]); chunks that are not in the
    /// list may change. When some steps or chunks differ, only those are
    /// worked out again. It starts over when most of the list differs, when
    /// only some of the programs draw in [any order](VoxelProgram::any_order),
    /// or when all do and the steps come back to an earlier layer. So give each
    /// pass of a frame its own label. In a pass that skips
    /// [face groups](Self::face_groups), a camera or grid that moves is
    /// another difference: chunks come into it when one of their groups turns
    /// up or away.
    pub sequence: Option<Arc<[DrawStep]>>,
    /// Order of a chunk's face-direction groups in passes with an
    /// [`order`](Self::order) or [`sequence`](Self::sequence); quads facing
    /// any other way come last. `-X, +X, -Y, +Y, -Z, +Z` by default.
    pub face_order: [VoxelFace; 6],
    /// Skip face-direction groups that cannot face this pass's camera
    /// (default `true`; see [`VoxelPassOptions::face_groups`]), in layers
    /// whose program culls back faces. It works for each grid the way it is
    /// turned, and for projections without perspective. Turn it off for a pass that wants
    /// every face whatever its culling.
    ///
    /// [`VoxelPassOptions::face_groups`]: crate::VoxelPassOptions::face_groups
    pub face_groups: bool,
    /// Of translucent chunks draw only the quads that face the camera, where the
    /// game [said](VoxelRenderer::set_translucent_facing) which those are, in
    /// layers whose program culls back faces. `false` by default. For passes
    /// from the camera that the chunks' orders were made for, and not for shadow
    /// maps.
    pub translucent_facing: bool,
    /// In a pass without an [`order`](Self::order) or [`sequence`](Self::sequence),
    /// sort the translucent quads of each chunk for this camera (default `true`):
    /// see [`VoxelPassOptions::sort_translucent`].
    ///
    /// [`VoxelPassOptions::sort_translucent`]: crate::VoxelPassOptions::sort_translucent
    pub sort_translucent: bool,
    /// Leave out the [clusters](crate::EncodedLayer::clusters) of each chunk that
    /// are outside this pass's view, and with [`face_groups`](Self::face_groups)
    /// those that face away from its camera, in layers whose program culls back
    /// faces. The picture and the order of what is drawn stay the same.
    /// `None` (the default): chunks are drawn whole.
    ///
    /// The camera doesn't change the pass's list of draws then, so an
    /// [`order`](Self::order) or a [`sequence`](Self::sequence) stays as it is
    /// while the camera moves. It costs one small compute step before the render
    /// pass with [`CullMode::Auto`], or some CPU time for each cluster with
    /// [`CullMode::Cpu`]. Use it where triangles are what a pass takes its time
    /// for, but not where a pass moves its vertices to other places than the
    /// boxes say.
    ///
    /// [`CullMode::Auto`]: crate::CullMode::Auto
    /// [`CullMode::Cpu`]: crate::CullMode::Cpu
    pub cull: Option<CullMode>,
    /// With [`cull`](Self::cull), also leave out the clusters that are hidden
    /// behind what a depth picture shows. `None` by default.
    ///
    /// With what is drawn already in this frame, from the same camera, the
    /// picture stays the same. With the picture of the last frame, more is hidden,
    /// but what comes out from behind something shows one frame late.
    /// The depth of an object that this pass draws again never hides it.
    /// [`CullMode::Cpu`](crate::CullMode::Cpu), and graphics cards that can't
    /// cull, draw what is hidden.
    pub occluders: Option<Occluders>,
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
            translucent_facing: false,
            sort_translucent: true,
            cull: None,
            occluders: None,
            quad_indices: QuadIndices::default(),
        }
    }

    /// Every program of the pass: the layers' own, then the variants'.
    pub(crate) fn programs(&self) -> Vec<PassProgram<'_>> {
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
pub(crate) const LAYERS: [Layer; 3] = [Layer::Opaque, Layer::Cutout, Layer::Translucent];

/// A program that a pass draws with, for one variant or for the rest of the
/// layer (`None`).
pub(crate) struct PassProgram<'a> {
    pub layer: Layer,
    pub variant: Option<u8>,
    pub program: &'a VoxelProgram,
}

/// The program of every layer and variant of a pass, by index.
pub(crate) struct Programs<'a> {
    all: Vec<PassProgram<'a>>,
    /// The key of each one's compiled modules.
    modules: Vec<u64>,
    /// For each one the first that draws just the same. Draws of those share
    /// calls, whatever variants they are of.
    pub(crate) same: Vec<usize>,
    pub(crate) layers: FxHashMap<Layer, usize>,
    /// The variants that don't use their layer's program.
    pub(crate) variants: FxHashMap<(Layer, u8), Option<usize>>,
    /// For each one whether the pass leaves out its quads that face away.
    pub(crate) skips_facing: Vec<bool>,
    /// How the clusters are culled, and for each program whether those that face
    /// away are left out then.
    pub(crate) culls: Option<Culls>,
    pub(crate) turns_away: Vec<bool>,
    /// For each one whether it draws only the part of translucent chunks that
    /// [faces](crate::upload::ChunkData::facing) the camera.
    pub(crate) only_facing: Vec<bool>,
    /// For each one whether its draws may change places.
    pub(crate) any_order: Vec<bool>,
}

impl<'a> Programs<'a> {
    fn new(pass: &'a VoxelGeometryPass, depth_only: bool, gpu_cull: bool) -> Self {
        let all = pass.programs();
        let modules: Vec<u64> = all
            .iter()
            .map(|p| module_key(p.program, depth_only))
            .collect();
        let mut first = HashMap::new();
        let same = (0..all.len())
            .map(|i| *first.entry(all[i].draws_like(modules[i])).or_insert(i))
            .collect();
        let turns_away: Vec<bool> = all.iter().map(|p| skips_facing(pass, p.program)).collect();
        let culls = pass.cull.map(|cull| Culls {
            on_gpu: gpu_cull && cull == CullMode::Auto,
            parts: 8,
        });
        let skips_facing = match culls {
            Some(_) => vec![false; all.len()],
            None => turns_away.clone(),
        };
        let culls_back = all.iter().map(|p| p.program.cull == Some(Face::Back));
        let only_facing = culls_back.map(|c| c && pass.translucent_facing).collect();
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
            culls,
            turns_away,
            only_facing,
            any_order,
        }
    }

    /// Whether the pass draws anything of a layer.
    pub(crate) fn draws(&self, layer: Layer) -> bool {
        self.all.iter().any(|program| program.layer == layer)
    }

    /// The one that draws a layer's variant, if the pass draws it.
    pub(crate) fn of(&self, layer: Layer, variant: u8) -> Option<usize> {
        let program = match self.variants.get(&(layer, variant)) {
            Some(own) => *own,
            None => self.layers.get(&layer).copied(),
        };
        program.map(|i| self.same[i])
    }

    /// The program of a layer's variant and the class that its draws are put
    /// in when they may change places. Variants that follow each other and have one
    /// program share the class of the first, so that a chunk's draws stay
    /// together.
    pub(crate) fn place(&self, layer: Layer, variant: u8) -> Option<(usize, u32)> {
        let program = self.of(layer, variant)?;
        let shares = |v: &u8| self.of(layer, *v) == Some(program);
        let first = (0..variant).rev().take_while(shares).last();
        Some((program, class_code(layer, first.unwrap_or(variant))))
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
    FrontFace,
    bool,
);

impl PassProgram<'_> {
    /// What programs know their layer by. Only WGSL ones are told (`LAYER`).
    pub fn layer_code(&self) -> u8 {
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
            p.front_face,
            p.any_order,
        )
    }
}

fn chunk_of(record: &DrawRecord) -> ChunkKey {
    let key = &record.key;
    ChunkKey {
        grid: key.grid,
        chunk: key.chunk,
        level: key.level,
    }
}

/// Whether a pass leaves out groups of `program`'s quads that face away.
fn skips_facing(pass: &VoxelGeometryPass, program: &VoxelProgram) -> bool {
    pass.face_groups && program.cull == Some(Face::Back)
}

/// Voxels that are ready to be drawn into a render pass
/// ([`VoxelRenderer::prepare_draws`]). They keep buffers of the renderer, which
/// a later pass uses again once they are drawn or dropped.
#[must_use = "nothing shows until they are drawn"]
pub struct PreparedDraws {
    pub stats: VoxelStats,
    /// Like [`PreparedVoxels::submission`].
    pub submission: u64,
    runs: Arc<Runs<usize>>,
    args: Option<Args>,
    /// The renderer's own group, for each run.
    groups: Vec<BindGroup>,
    /// By program and stream.
    pipelines: HashMap<(usize, u8), RenderPipeline>,
    /// Groups from the pass, for all programs, and then those of each one.
    given: Vec<BindGroup>,
    bound: Vec<Option<Arc<BoundProgram>>>,
    /// Indices of quads, and of each page of smooth geometry.
    quads: Buffer,
    smooth: Vec<Option<Buffer>>,
    blocks: Option<BlocksInUse>,
    in_use: InUse,
    _view: Arc<()>,
}

impl PreparedDraws {
    /// Draws them into `pass`, over what is there. Its viewport and scissor
    /// rectangle count, and its pipeline, bind groups and index buffer are
    /// others afterwards.
    pub fn draw(self, pass: &mut RenderPass<'_>) {
        for (index, group) in (1..).zip(&self.given) {
            pass.set_bind_group(index, group, &[]);
        }
        let first = 1 + self.given.len() as u32;
        let mut recorder = Recorder::new(pass);
        let mut set: Vec<Option<&(BindGroup, Vec<DynamicOffset>)>> = Vec::new();
        for (run, group) in self.runs.runs.iter().zip(&self.groups) {
            if let Some(bound) = &self.bound[run.program] {
                let own = &bound.groups;
                set.resize(set.len().max(own.len()), None);
                for (index, (group, set)) in (first..).zip(own.iter().zip(&mut set)) {
                    if set.replace(group) != Some(group) {
                        recorder.pass.set_bind_group(index, &group.0, &group.1);
                    }
                }
            }
            let indices = match run.stream {
                STREAM_SMOOTH => self.smooth[run.page as usize].as_ref(),
                _ => Some(&self.quads),
            };
            let pipeline = &self.pipelines[&(run.program, run.stream)];
            let indices = indices.expect("a page with geometry stays");
            recorder.state(pipeline, group, indices);
            recorder.run(&self.runs, run, self.args.as_ref());
        }
        let held = (self.blocks, self.in_use);
        pass.on_submitted_work_done(move || drop(held));
    }
}

impl VoxelRenderer {
    /// Frees every program that the game has drawn with, their pipelines and
    /// what was bound for them. Call it when the game changes its set of
    /// shaders, such as after a reload: otherwise the old ones stay until there
    /// are more than 64, and those that it [installed](Self::install) for good.
    /// Chunks stay, commands already recorded are valid, and the next pass
    /// compiles what it draws with.
    pub fn forget_programs(&mut self) {
        self.forget_layer_programs();
        self.pass_programs.forget();
        self.pass_binder = ProgramBinder::new(self.pass_programs.layouts());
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
    /// No render pass may be open on `encoder`. It also gets copies of what
    /// changed since the last pass ([`VoxelStats::upload_bytes`]), so submit
    /// it before anything that is prepared later. Between render passes such
    /// copies make the graphics card wait. A frame that draws voxels several
    /// times is faster with [`prepare_draws`](Self::prepare_draws) for all of
    /// them before its first render pass. After an error, `encoder` may hold
    /// part of the pass: drop it. Validation errors in recorded commands surface when the caller
    /// finishes the encoder.
    pub fn encode_pass(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<EncodedVoxels> {
        self.prepare_with(gpu, |this| this.encode_pass_inner(gpu, encoder, pass))
    }

    /// [`encode_pass`](Self::encode_pass) in two halves, for voxels that share
    /// a render pass with other things. This one does all that has to come
    /// before the render pass; [`PreparedDraws::draw`] draws into it. Its
    /// attachments have `formats`, and `pass.targets` and `pass.depth` count
    /// for nothing.
    ///
    /// Prepare as many as the render pass gets, each with its camera, and draw
    /// them in any order. Don't upload or remove chunks until the last of them
    /// is drawn. `encoder` gets copies of what changed since the last pass, so
    /// submit it no later than the render pass, and before anything that is
    /// prepared later. Best prepare the voxels of all render passes of a frame
    /// ahead of the first one: copies between them make the graphics card
    /// wait. Those with the same camera and shading share what they read.
    /// Quads of translucent chunks are sorted for the camera of
    /// the pass that was prepared last.
    pub fn prepare_draws(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &VoxelGeometryPass,
        formats: &PassFormats,
    ) -> GraphicsResult<PreparedDraws> {
        self.prepare_with(gpu, |this| {
            this.prepare_draws_inner(gpu, encoder, pass, formats)
        })
    }

    fn encode_pass_inner(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &VoxelGeometryPass,
    ) -> GraphicsResult<EncodedVoxels> {
        let formats = PassFormats {
            colors: pass.targets.iter().map(|t| t.format).collect(),
            depth: pass.depth.is_some().then_some(DEPTH_FORMAT),
            samples: 1,
        };
        let draws = self.prepare_draws_inner(gpu, encoder, pass, &formats)?;
        let encoded = EncodedVoxels {
            stats: draws.stats,
            submission: draws.submission,
        };
        let colors: Vec<_> = pass.targets.iter().map(|t| Some(t.attachment())).collect();
        draws.draw(&mut encoder.begin_render_pass(&RenderPassDescriptor {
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
        }));
        Ok(encoded)
    }

    fn prepare_draws_inner(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        pass: &VoxelGeometryPass,
        formats: &PassFormats,
    ) -> GraphicsResult<PreparedDraws> {
        check_pass(gpu, pass.bind_groups.len(), formats)?;
        let in_use = self.start_pass();
        let origin = pass.camera.position;
        let vp = pass.camera.relative_view_projection();
        if !vp.is_finite() {
            return Err(error("invalid voxel camera"));
        }
        if pass.order.is_some() && pass.sequence.is_some() {
            return Err(error("VoxelGeometryPass: set order or sequence, not both"));
        }
        let mut stats = VoxelStats::default();
        let depth_only = formats.colors.is_empty();
        let programs = Programs::new(pass, depth_only, self.gpu_cull);
        let ordered = pass.order.is_some() || pass.sequence.is_some();
        let sorts = pass.sort_translucent && !ordered;
        if sorts && programs.all.iter().any(|p| p.layer == Layer::Translucent) {
            stats.resorted_chunks = self.resort(origin, None);
        }
        // Everything that the pass uploads, in one staging buffer.
        let mut uploads = StagingBatch::new(gpu);
        self.upload_orders(&mut uploads);
        self.write_frame(gpu, &mut uploads, origin, vp, None, &pass.shading)?;
        let mut listed = ordered.then(|| self.take_listed(&pass.label));
        let mut new;
        let runs = if let Some(listed) = &mut listed {
            self.list(gpu, &mut uploads, pass, &programs, listed, &mut stats);
            &mut listed.runs
        } else {
            new =
                Arc::new(self.culled_draws(pass, &programs, origin, &Frustum::new(vp), &mut stats));
            &mut new
        };
        let mut culling = None;
        let runs = if programs.culls.is_some() {
            let mut sight = Sight::new(&pass.camera, true);
            if let Some(occluders) = &pass.occluders {
                sight = sight.behind(&pass.camera, occluders);
            }
            let culls_back = |program: usize| programs.turns_away[program];
            let culled = self.cull(gpu, &mut uploads, runs, &sight, culls_back, &mut stats)?;
            culling = culled.1;
            culled.0
        } else {
            runs.clone()
        };
        let quads = pass.quad_indices;
        // Modules and pipelines for every (program, stream) drawn.
        let modules = &programs.modules;
        let to_compile = programs.all.iter().map(|p| p.program);
        let to_compile = to_compile.zip(modules.iter().copied());
        self.pass_programs.compile(gpu, to_compile, depth_only)?;
        // What the pass gives each program, by index.
        let mut bound: Vec<Option<usize>> = vec![None; programs.all.len()];
        self.pass_binder.start();
        if !pass.bindings.is_empty() {
            let first = 1 + pass.bind_groups.len() as u32;
            for ((key, p), bound) in modules.iter().zip(&programs.all).zip(&mut bound) {
                let interface = self.pass_programs.interface(p.program, *key)?;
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
            let given = pass.bind_groups.iter().map(|(layout, _)| layout);
            let own = bound[run.program].map(|i| &self.pass_binder.bound(i).layouts.groups);
            let groups = given.chain(own.into_iter().flatten()).cloned().collect();
            let program = program.program;
            let (pipeline, made) = self
                .pass_programs
                .pipeline(gpu, run.stream, layer, program, modules, formats, groups)?;
            stats.pipelines_created += usize::from(made);
            pipelines.insert((run.program, run.stream), pipeline);
        }
        self.grow_quad_indices(gpu, quads, &runs)?;
        let args = match &culling {
            Some((_, args)) => Some(args.clone()),
            None => self.upload_runs(gpu, &mut uploads, &runs)?,
        };
        stats.upload_bytes = self.encode_pass_uploads(&mut uploads, encoder);
        if let Some((culling, _)) = &culling {
            self.culler.record(encoder, culling);
        }
        let groups = self.run_groups(gpu, &runs);
        runs.count(args.as_ref(), &mut stats);
        let bound = bound.iter();
        let bound = bound.map(|at| Some(self.pass_binder.bound((*at)?).clone()));
        let draws = PreparedDraws {
            stats,
            submission: self.frame,
            args,
            groups,
            pipelines,
            given: pass.bind_groups.iter().map(|(_, g)| g.clone()).collect(),
            bound: bound.collect(),
            quads: self.index_buffer(STREAM_PACKED, 0, quads).clone(),
            smooth: self.streams[STREAM_SMOOTH as usize].buffers.clone(),
            blocks,
            in_use,
            _view: self.views.now().in_use.clone(),
            runs,
        };
        if let Some(listed) = listed {
            self.keep_listed(listed);
        }
        Ok(draws)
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
        let mut runs = Runs::culled(programs.culls);
        let eye = pass.camera.eye();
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
                } else if skips_facing(pass, programs.all[program].program) && !faces(model, eye, r)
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
                    if programs.only_facing[program]
                        && let Some(chunk) = self.chunks.get(&chunk_of(r))
                    {
                        runs.push(program, &chunk.facing(r));
                    } else {
                        runs.push(program, r);
                    }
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
        let Some(t) = self.translucent(key, variant) else {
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
        let counted = t.facing.take().is_some();
        if counted {
            self.changes.push(key);
        }
        self.stale_orders.push(key);
        Ok(true)
    }
}
