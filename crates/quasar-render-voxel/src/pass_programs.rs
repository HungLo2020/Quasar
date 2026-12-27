//! The compiled programs and pipelines of [`VoxelGeometryPass`]es, made when a
//! pass draws with them or ahead of that ([`VoxelRenderer::pipeline_build`]).

use crate::pass::VoxelProgram;
use crate::{
    PassFormats, ProgramBindings, ProgramSource, STREAM_CUSTOM, STREAM_MODEL, STREAM_PACKED,
    VoxelGeometryPass, VoxelRenderer,
};
use quasar_frame::{
    Gpu, GraphicsError, GraphicsResult, LayoutCache, ProgramInterface, error, parallel,
    validation_scope as checked,
};
use quasar_voxel::Layer;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use vulkanic_gal::*;

/// Programs that passes compiled are forgotten when there are more.
const MOST_PROGRAMS: usize = 64;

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
    interface: OnceLock<GraphicsResult<ProgramInterface>>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct PipelineKey {
    /// Always the same for programs that aren't WGSL: they have one vertex
    /// stage for all streams.
    stream: u8,
    layer: u8,
    program: u64,
    blend: Vec<Option<BlendState>>,
    depth_write: bool,
    depth_compare: CompareFunction,
    cull: Option<Face>,
    front_face: FrontFace,
    formats: PassFormats,
    groups: Vec<BindGroupLayout>,
}

/// Identifies a program's compiled modules.
pub(crate) fn module_key(program: &VoxelProgram, depth_only: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    program.source.key().hash(&mut hasher);
    program.alpha_cutoff.map(f32::to_bits).hash(&mut hasher);
    hasher.finish() ^ u64::from(depth_only)
}

/// Whether a render pass of `formats` can have a voxel pass with `groups` bind
/// groups of the game's.
pub(crate) fn check_pass(gpu: &Gpu, groups: usize, formats: &PassFormats) -> GraphicsResult<()> {
    if formats.colors.len() > 8 {
        return Err(error("VoxelGeometryPass: at most 8 colour targets"));
    }
    if formats.colors.is_empty() && formats.depth.is_none() {
        return Err(error("VoxelGeometryPass: needs a colour or depth target"));
    }
    let most = gpu.device.limits().max_bind_groups as usize - 1;
    if groups > most {
        return Err(error(format!(
            "VoxelGeometryPass: at most {most} bind groups on this device"
        )));
    }
    Ok(())
}

/// What every program and pipeline of a renderer has in common.
#[derive(Clone)]
struct Maker {
    /// The voxel shader, which goes in front of WGSL programs.
    source: Arc<str>,
    /// Group 0: the renderer's own.
    layout: BindGroupLayout,
    /// Of the groups made from [`ProgramBindings`].
    layouts: LayoutCache,
}

impl Maker {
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

    /// What a compiled program uses of the pass's own groups.
    fn interface<'a>(
        &self,
        program: &VoxelProgram,
        modules: &'a ProgramModules,
    ) -> GraphicsResult<&'a ProgramInterface> {
        let find = || {
            let cutoff = program.alpha_cutoff.unwrap_or(-1.0);
            match program.source.get() {
                ProgramSource::Wgsl(source) => {
                    let (full, ..) = self.full_source(source, cutoff);
                    // The renderer's own stages only read group 0, and what
                    // one of the wrappers uses, all do.
                    let own = |entry: &str| entry == "fs_program" || entry == "vs_packed_program";
                    ProgramSource::Wgsl(full).interface(&[], own)
                }
                source => {
                    let cutoff = format!("{cutoff:?}");
                    source.interface(&[("ALPHA_CUTOFF", &cutoff)], |_| true)
                }
            }
        };
        let interface = modules.interface.get_or_init(find);
        interface.as_ref().map_err(Clone::clone)
    }

    fn compile(
        &self,
        gpu: &Gpu,
        program: &VoxelProgram,
        depth_only: bool,
    ) -> GraphicsResult<ProgramModules> {
        let cutoff = program.alpha_cutoff.unwrap_or(-1.0);
        let label = "voxel pass program";
        let modules = checked(gpu, || match program.source.get() {
            ProgramSource::Wgsl(source) => {
                let (full, vs_program, fs_program) = self.full_source(source, cutoff);
                // SAFETY: the choice of who made the program, who vouches
                // for it together with the voxel shader.
                #[allow(unsafe_code)]
                let full =
                    unsafe { ProgramSource::Wgsl(full).with_checks(program.source.checks()) };
                let (module, _) = full.compile(gpu, label, &[])?;
                Ok(ProgramModules {
                    vertex: module.clone(),
                    fragment: (!depth_only || fs_program).then_some(module),
                    wgsl: true,
                    vs_program,
                    fs_program,
                    interface: OnceLock::new(),
                })
            }
            _ => {
                let cutoff = format!("{cutoff:?}");
                let defines = [("ALPHA_CUTOFF", cutoff.as_str())];
                let (vertex, fragment) = program.source.compile(gpu, label, &defines)?;
                Ok(ProgramModules {
                    vertex,
                    fragment: Some(fragment),
                    wgsl: false,
                    vs_program: true,
                    fs_program: true,
                    interface: OnceLock::new(),
                })
            }
        });
        modules
            .and_then(|modules| modules)
            .map_err(|e| error(format!("{label}: {e}")))
    }

    fn pipeline(
        &self,
        gpu: &Gpu,
        modules: &ProgramModules,
        key: &PipelineKey,
    ) -> GraphicsResult<RenderPipeline> {
        let formats = &key.formats;
        if modules.wgsl && !modules.fs_program && formats.colors.len() > 1 {
            return Err(error(
                "VoxelProgram: extra colour targets need a fs_program to write them",
            ));
        }
        let base = match key.stream {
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
        let targets: Vec<Option<ColorTargetState>> = formats
            .colors
            .iter()
            .enumerate()
            .map(|(i, format)| {
                Some(ColorTargetState {
                    format: *format,
                    blend: key.blend.get(i).copied().flatten(),
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect();
        let layer_constant = [("LAYER", f64::from(key.layer))];
        let constants: &[(&str, f64)] = if modules.wgsl { &layer_constant } else { &[] };
        let mut layouts = vec![Some(&self.layout)];
        layouts.extend(key.groups.iter().map(Some));
        checked(gpu, || {
            let layout = gpu
                .device
                .create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("voxel pass program"),
                    bind_group_layouts: &layouts,
                    immediate_size: 0,
                });
            gpu.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("voxel pass program"),
                layout: Some(&layout),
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
                    cull_mode: key.cull,
                    front_face: key.front_face,
                    ..Default::default()
                },
                depth_stencil: formats.depth.map(|format| DepthStencilState {
                    format,
                    depth_write_enabled: Some(key.depth_write),
                    depth_compare: Some(key.depth_compare),
                    stencil: Default::default(),
                    bias: DepthBiasState::default(),
                }),
                multisample: MultisampleState {
                    count: formats.samples,
                    ..Default::default()
                },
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
            })
        })
    }
}

type Modules = HashMap<u64, Arc<ProgramModules>>;
type Pipelines = HashMap<PipelineKey, RenderPipeline>;

/// What a renderer's passes draw with.
pub(crate) struct PassPrograms {
    maker: Maker,
    modules: Modules,
    pipelines: Pipelines,
    /// Those that the game installed. They stay until it forgets them.
    installed: HashSet<u64>,
}

impl PassPrograms {
    pub fn new(source: Arc<str>, layout: BindGroupLayout) -> Self {
        Self {
            maker: Maker {
                source,
                layout,
                layouts: LayoutCache::default(),
            },
            modules: HashMap::new(),
            pipelines: HashMap::new(),
            installed: HashSet::new(),
        }
    }

    /// The layouts that pipelines are made with. What is bound needs the same.
    pub fn layouts(&self) -> LayoutCache {
        self.maker.layouts.clone()
    }

    /// Compiles what is missing of a pass's programs, given with their
    /// [`module_key`]s.
    pub fn compile<'a>(
        &mut self,
        gpu: &Gpu,
        programs: impl Iterator<Item = (&'a VoxelProgram, u64)> + Clone,
        depth_only: bool,
    ) -> GraphicsResult<()> {
        let missing = |(_, key): &(_, u64)| !self.modules.contains_key(key);
        let missing = programs.clone().filter(missing).count();
        if missing == 0 {
            return Ok(());
        }
        // Makes room before the first program: all of this pass's stay.
        if self.modules.len() - self.installed.len() + missing > MOST_PROGRAMS {
            let installed = &self.installed;
            self.modules.retain(|key, _| installed.contains(key));
            self.pipelines
                .retain(|key, _| installed.contains(&key.program));
        }
        for (program, key) in programs {
            if !self.modules.contains_key(&key) {
                let modules = self.maker.compile(gpu, program, depth_only)?;
                self.modules.insert(key, Arc::new(modules));
            }
        }
        Ok(())
    }

    /// What a [compiled](Self::compile) program uses of the pass's own groups.
    pub fn interface(
        &self,
        program: &VoxelProgram,
        module_key: u64,
    ) -> GraphicsResult<&ProgramInterface> {
        self.maker.interface(program, &self.modules[&module_key])
    }

    /// The pipeline of a [compiled](Self::compile) program, and whether it had
    /// to be made.
    #[allow(clippy::too_many_arguments)]
    pub fn pipeline(
        &mut self,
        gpu: &Gpu,
        stream: u8,
        layer: u8,
        program: &VoxelProgram,
        module_key: u64,
        formats: &PassFormats,
        groups: Vec<BindGroupLayout>,
    ) -> GraphicsResult<(RenderPipeline, bool)> {
        let modules = &self.modules[&module_key];
        let key = PipelineKey::new(layer, program, module_key, formats, groups);
        let key = key.for_stream(stream, modules);
        if let Some(pipeline) = self.pipelines.get(&key) {
            return Ok((pipeline.clone(), false));
        }
        let pipeline = self.maker.pipeline(gpu, modules, &key)?;
        self.pipelines.insert(key, pipeline.clone());
        Ok((pipeline, true))
    }

    pub fn forget(&mut self) {
        self.modules.clear();
        self.pipelines.clear();
        self.installed.clear();
    }
}

impl PipelineKey {
    fn new(
        layer: u8,
        program: &VoxelProgram,
        module_key: u64,
        formats: &PassFormats,
        groups: Vec<BindGroupLayout>,
    ) -> Self {
        Self {
            stream: STREAM_PACKED,
            layer,
            program: module_key,
            blend: program.blend.clone(),
            depth_write: program.depth_write,
            depth_compare: program.depth_compare,
            cull: program.cull,
            front_face: program.front_face,
            formats: formats.clone(),
            groups,
        }
    }

    fn for_stream(mut self, stream: u8, modules: &ProgramModules) -> Self {
        if modules.wgsl {
            self.stream = stream;
        }
        self
    }
}

/// One program of a pass in a [`VoxelPipelineBuild`].
struct Request {
    label: Arc<str>,
    layer: Layer,
    variant: Option<u8>,
    layer_code: u8,
    program: VoxelProgram,
    module_key: u64,
    formats: PassFormats,
    given: Vec<BindGroupLayout>,
    bindings: Arc<ProgramBindings>,
}

impl Request {
    /// Finds the layouts that the pipelines need.
    fn key(&self, gpu: &Gpu, maker: &Maker, modules: &Modules) -> GraphicsResult<PipelineKey> {
        check_pass(gpu, self.given.len(), &self.formats)?;
        let mut groups = self.given.clone();
        if !self.bindings.is_empty() {
            let interface = maker.interface(&self.program, &modules[&self.module_key])?;
            let first = 1 + self.given.len() as u32;
            let own = interface.layouts(gpu, &maker.layouts, &self.bindings, first)?;
            groups.extend(own.groups.iter().cloned());
        }
        Ok(PipelineKey::new(
            self.layer_code,
            &self.program,
            self.module_key,
            &self.formats,
            groups,
        ))
    }

    fn failure(&self, error: GraphicsError) -> VoxelBuildFailure {
        VoxelBuildFailure {
            label: self.label.to_string(),
            layer: self.layer,
            variant: self.variant,
            error,
        }
    }
}

/// The programs and pipelines of [`VoxelGeometryPass`]es, to compile while the
/// renderer keeps drawing ([`VoxelRenderer::pipeline_build`]).
///
/// It holds all it needs, so it can go to another thread. [`Self::run`] does
/// the work there, and [`VoxelRenderer::install`] takes the results in.
#[must_use = "nothing is compiled before `run`"]
pub struct VoxelPipelineBuild {
    gpu: Gpu,
    maker: Maker,
    /// The kinds of geometry that the renderer draws.
    streams: &'static [u8],
    /// What the renderer had when the build was made.
    modules: Modules,
    pipelines: Pipelines,
    requests: Vec<Request>,
    threads: Option<usize>,
}

impl VoxelPipelineBuild {
    /// Compiles what `pass` draws with into a render pass of `formats`: the
    /// programs of all its layers and variants, for every kind of geometry
    /// that the renderer can have. What the renderer already has, or another
    /// pass of this build needs too, is made once.
    ///
    /// Give the pass as it will be drawn, except that camera, shading, targets
    /// and draw order don't matter. For textures and buffers that aren't there
    /// yet, its bindings can have [placeholders](ProgramBindings::placeholder).
    /// For [`VoxelRenderer::prepare_pass`] and
    /// [`encode_pass`](VoxelRenderer::encode_pass), `formats` has the formats
    /// of the targets, `Depth32Float` if there is a depth target, and one
    /// sample.
    pub fn add_pass(&mut self, pass: &VoxelGeometryPass, formats: &PassFormats) {
        let label: Arc<str> = pass.label.as_str().into();
        let bindings = Arc::new(pass.bindings.clone());
        let layouts = pass.bind_groups.iter().map(|(layout, _)| layout);
        let given: Vec<_> = layouts.cloned().collect();
        let programs = pass.programs().into_iter().map(|p| Request {
            label: label.clone(),
            layer: p.layer,
            variant: p.variant,
            layer_code: p.layer_code(),
            program: p.program.clone(),
            module_key: module_key(p.program, formats.colors.is_empty()),
            formats: formats.clone(),
            given: given.clone(),
            bindings: bindings.clone(),
        });
        self.requests.extend(programs);
    }

    /// Uses at most this many threads, the one that calls [`Self::run`]
    /// included. Without a limit it uses every processor, which leaves less
    /// for the frames drawn meanwhile. With 1 all work happens on the
    /// caller's thread, at that thread's priority.
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = Some(threads.max(1));
        self
    }

    /// Compiles everything. This takes as long as the driver needs: call it
    /// on a thread that does not draw. What fails does not stop the rest.
    #[allow(
        clippy::mutable_key_type,
        reason = "bind group layouts hash by identity"
    )]
    pub fn run(self) -> BuiltVoxelPipelines {
        let (gpu, maker, requests) = (&self.gpu, &self.maker, &self.requests);
        let mut failures: Vec<Option<GraphicsError>> = vec![None; requests.len()];

        let mut modules = Modules::new();
        let mut wanted = HashSet::new();
        let mut missing = Vec::new();
        for request in requests {
            let key = request.module_key;
            if !wanted.insert(key) {
                continue;
            }
            match self.modules.get(&key) {
                Some(known) => _ = modules.insert(key, known.clone()),
                None => missing.push(request),
            }
        }
        let mut broken = HashMap::new();
        for (key, compiled) in parallel(self.threads, missing, |r| {
            let depth_only = r.formats.colors.is_empty();
            (r.module_key, maker.compile(gpu, &r.program, depth_only))
        }) {
            match compiled {
                Ok(compiled) => _ = modules.insert(key, Arc::new(compiled)),
                Err(error) => _ = broken.insert(key, error),
            }
        }

        let all = (0..requests.len()).collect();
        let keys = parallel(self.threads, all, |i: usize| {
            let request = &requests[i];
            match broken.get(&request.module_key) {
                Some(error) => Err(error.clone()),
                None => request.key(gpu, maker, &modules),
            }
        });
        let mut pipelines = Pipelines::new();
        let mut missing = Vec::new();
        // Who needs each pipeline that is missing.
        let mut users: HashMap<PipelineKey, Vec<usize>> = HashMap::new();
        for (i, key) in keys.into_iter().enumerate() {
            let key = match key {
                Ok(key) => key,
                Err(error) => {
                    failures[i] = Some(error);
                    continue;
                }
            };
            for &stream in self.streams {
                let key = key.clone().for_stream(stream, &modules[&key.program]);
                if let Some(known) = self.pipelines.get(&key) {
                    pipelines.insert(key, known.clone());
                    continue;
                }
                let users = users.entry(key.clone()).or_default();
                if users.is_empty() {
                    missing.push(key);
                }
                users.push(i);
            }
        }
        for (key, pipeline) in parallel(self.threads, missing, |key| {
            let pipeline = maker.pipeline(gpu, &modules[&key.program], &key);
            (key, pipeline)
        }) {
            match pipeline {
                Ok(pipeline) => _ = pipelines.insert(key, pipeline),
                // One failure of each program is enough.
                Err(error) => users[&key].iter().for_each(|&i| {
                    failures[i].get_or_insert_with(|| error.clone());
                }),
            }
        }
        let failures = requests.iter().zip(failures);
        BuiltVoxelPipelines {
            modules,
            pipelines,
            failures: failures
                .filter_map(|(request, error)| Some(request.failure(error?)))
                .collect(),
        }
    }
}

/// What a [`VoxelPipelineBuild`] made, for [`VoxelRenderer::install`].
#[must_use = "install it in the renderer it was built for"]
pub struct BuiltVoxelPipelines {
    /// With those that the renderer had, in case it forgets them meanwhile.
    modules: Modules,
    pipelines: Pipelines,
    failures: Vec<VoxelBuildFailure>,
}

impl BuiltVoxelPipelines {
    /// What did not compile.
    pub fn failures(&self) -> &[VoxelBuildFailure] {
        &self.failures
    }
}

/// A program of a [`VoxelPipelineBuild`] that did not compile, or one of whose
/// pipelines could not be made.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelBuildFailure {
    /// The [label](VoxelGeometryPass::label) of the pass.
    pub label: String,
    pub layer: Layer,
    /// `None` for the layer's own program, else the one of this
    /// [variant](crate::LayerVariant).
    pub variant: Option<u8>,
    pub error: GraphicsError,
}

/// What [`VoxelRenderer::install`] took in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstalledVoxelPipelines {
    /// Pipelines that the renderer did not have.
    pub pipelines: usize,
    /// These fail again in a pass that draws with them.
    pub failures: Vec<VoxelBuildFailure>,
}

impl VoxelRenderer {
    /// Starts a list of passes whose programs and pipelines are compiled on
    /// another thread while this renderer keeps drawing. Otherwise the first
    /// pass that draws with a program compiles it, which can be in the middle
    /// of the game, when the first water comes into view. No chunk has to
    /// exist.
    ///
    /// ```no_run
    /// # use quasar_render_voxel::*;
    /// # fn frame(gpu: &quasar_frame::Gpu, renderer: &mut VoxelRenderer, water: VoxelGeometryPass, formats: PassFormats) {
    /// let mut build = renderer.pipeline_build(gpu).with_threads(2);
    /// build.add_pass(&water, &formats);
    /// let worker = std::thread::spawn(|| build.run());
    /// // Draw as usual, and in a later frame:
    /// if worker.is_finished() {
    ///     let installed = renderer.install(worker.join().unwrap());
    ///     for failure in &installed.failures {
    ///         eprintln!("{} {:?}: {}", failure.label, failure.layer, failure.error);
    ///     }
    /// }
    /// # }
    /// ```
    pub fn pipeline_build(&self, gpu: &Gpu) -> VoxelPipelineBuild {
        VoxelPipelineBuild {
            gpu: gpu.clone(),
            maker: self.pass_programs.maker.clone(),
            streams: self.streams_in_use(),
            modules: self.pass_programs.modules.clone(),
            pipelines: self.pass_programs.pipelines.clone(),
            requests: Vec::new(),
            threads: None,
        }
    }

    /// Takes in what a build of [`Self::pipeline_build`] made. It compiles
    /// nothing, so it fits between two frames. Until then, and if something is
    /// missing, passes compile what they draw with themselves.
    ///
    /// Installed programs stay until [`Self::forget_programs`]. To switch to
    /// another set of shaders, call that just before this: a build also holds
    /// what its passes share with the old set.
    pub fn install(&mut self, built: BuiltVoxelPipelines) -> InstalledVoxelPipelines {
        let programs = &mut self.pass_programs;
        for (key, modules) in built.modules {
            programs.installed.insert(key);
            programs.modules.entry(key).or_insert(modules);
        }
        let before = programs.pipelines.len();
        for (key, pipeline) in built.pipelines {
            programs.pipelines.entry(key).or_insert(pipeline);
        }
        InstalledVoxelPipelines {
            pipelines: programs.pipelines.len() - before,
            failures: built.failures,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_can_go_to_another_thread() {
        fn send<T: Send + 'static>() {}
        send::<VoxelPipelineBuild>();
        send::<BuiltVoxelPipelines>();
    }
}
