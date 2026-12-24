//! Making the programs and pipelines of a [`RecordRenderer`], on the drawing
//! thread or apart from it.
use super::records::{PassFormats, RecordProgram, RecordProgramId, RecordVertices};
use super::*;
use quasar_frame::{LayoutCache, ProgramBindings, ProgramInterface};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// A program and its shader modules.
pub(crate) struct Compiled {
    pub program: RecordProgram,
    vertex: ShaderModule,
    fragment: ShaderModule,
    interface: OnceLock<GraphicsResult<ProgramInterface>>,
}

impl Compiled {
    /// Checks a program and compiles its modules.
    pub fn new(gpu: &Gpu, program: RecordProgram) -> GraphicsResult<Self> {
        use PrimitiveTopology::{LineStrip, TriangleStrip};
        match program.vertices {
            RecordVertices::Run(0) | RecordVertices::Instanced(0) => {
                return Err(error("a record program needs at least one vertex"));
            }
            RecordVertices::Model if matches!(program.topology, LineStrip | TriangleStrip) => {
                return Err(error("a model program's topology must be a list"));
            }
            RecordVertices::Run(_) | RecordVertices::Instanced(_)
                if !program.vertex_buffers.is_empty() =>
            {
                return Err(error(
                    "only a RecordVertices::Model program has vertex buffers",
                ));
            }
            _ => {}
        }
        let (vertex, fragment) = quasar_frame::validation_scope(gpu, || {
            program.source.compile(gpu, "record program", &[])
        })??;
        Ok(Self {
            program,
            vertex,
            fragment,
            interface: OnceLock::new(),
        })
    }

    /// What the program uses of the game's own groups.
    pub fn interface(&self) -> GraphicsResult<&ProgramInterface> {
        let find = || {
            let program = &self.program;
            program.source.interface(&[], |entry| {
                entry == program.vertex_entry || Some(entry) == program.fragment_entry.as_deref()
            })
        };
        self.interface
            .get_or_init(find)
            .as_ref()
            .map_err(Clone::clone)
    }
}

/// What every pipeline of a renderer has in common.
#[derive(Clone)]
pub(crate) struct PipelineMaker {
    /// Group 0: the batch.
    pub layout: BindGroupLayout,
    pub cache: Option<PipelineCache>,
    /// Of the groups made from [`ProgramBindings`].
    pub layouts: LayoutCache,
    next: Arc<AtomicU64>,
}

impl PipelineMaker {
    pub fn new(layout: BindGroupLayout) -> Self {
        Self {
            layout,
            cache: None,
            layouts: LayoutCache::default(),
            next: Arc::new(AtomicU64::new(1)),
        }
    }

    /// An id no program of the renderer or its builds has.
    pub fn id(&self) -> RecordProgramId {
        RecordProgramId(self.next.fetch_add(1, Ordering::Relaxed))
    }

    pub fn make(
        &self,
        gpu: &Gpu,
        compiled: &Compiled,
        formats: &PassFormats,
        own: &[BindGroupLayout],
    ) -> GraphicsResult<RenderPipeline> {
        let program = &compiled.program;
        let stencil = program.stencil.clone().unwrap_or_default();
        if stencil.is_enabled() && !formats.depth.is_some_and(|f| f.has_stencil_aspect()) {
            return Err(error(format!(
                "the program uses the stencil, but the pass has none (depth format {:?}): \
                 use one such as Depth24PlusStencil8",
                formats.depth
            )));
        }
        quasar_frame::validation_scope(gpu, || {
            let groups: Vec<_> = std::iter::once(&self.layout).chain(own).map(Some).collect();
            let layout = gpu
                .device
                .create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("records"),
                    bind_group_layouts: &groups,
                    immediate_size: 0,
                });
            let targets: Vec<_> = formats
                .colors
                .iter()
                .enumerate()
                .map(|(i, &format)| {
                    Some(ColorTargetState {
                        format,
                        blend: program.blend.get(i).copied().flatten(),
                        write_mask: program.color_writes.get(i).copied().unwrap_or_default(),
                    })
                })
                .collect();
            let buffers: Vec<_> = program
                .vertex_buffers
                .iter()
                .map(|buffer| {
                    Some(VertexBufferLayout {
                        array_stride: buffer.stride,
                        step_mode: buffer.step,
                        attributes: &buffer.attributes,
                    })
                })
                .collect();
            let depth_stencil = formats.depth.map(|format| {
                // A stencil-only format has no depth to test or write.
                let depth = format.has_depth_aspect();
                DepthStencilState {
                    format,
                    depth_write_enabled: Some(depth && program.depth_write),
                    depth_compare: Some(if depth {
                        program.depth_compare
                    } else {
                        CompareFunction::Always
                    }),
                    stencil,
                    bias: if depth {
                        program.depth_bias
                    } else {
                        Default::default()
                    },
                }
            });
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("records"),
                    layout: Some(&layout),
                    vertex: VertexState {
                        module: &compiled.vertex,
                        entry_point: Some(&program.vertex_entry),
                        compilation_options: Default::default(),
                        buffers: &buffers,
                    },
                    primitive: PrimitiveState {
                        topology: program.topology,
                        cull_mode: program.cull,
                        front_face: program.front_face,
                        ..Default::default()
                    },
                    depth_stencil,
                    multisample: MultisampleState {
                        count: formats.samples,
                        ..Default::default()
                    },
                    fragment: program.fragment_entry.as_ref().map(|name| FragmentState {
                        module: &compiled.fragment,
                        entry_point: Some(name),
                        compilation_options: Default::default(),
                        targets: &targets,
                    }),
                    multiview_mask: None,
                    cache: self.cache.as_ref(),
                })
        })
    }
}

/// `work` on every item, on up to `threads` threads (`None`: one per
/// processor). Results keep the items' order. With one thread it runs on the
/// caller's.
pub(crate) fn parallel<T: Send, R: Send>(
    threads: Option<usize>,
    items: Vec<T>,
    work: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let threads =
        threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    let threads = threads.min(items.len());
    if threads < 2 {
        return items.into_iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let items: Vec<_> = items
        .into_iter()
        .map(|item| std::sync::Mutex::new(Some(item)))
        .collect();
    let run = || {
        let mut results = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(slot) = items.get(i) else {
                return results;
            };
            let item = slot.lock().expect("taken once").take();
            results.push((i, work(item.expect("taken once"))));
        }
    };
    let mut results = std::thread::scope(|scope| {
        // The caller works too: its thread would only wait.
        let workers: Vec<_> = (1..threads).map(|_| scope.spawn(run)).collect();
        let mut results = run();
        for worker in workers {
            match worker.join() {
                Ok(more) => results.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        results
    });
    results.sort_unstable_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, result)| result).collect()
}

/// A pipeline to make ahead of time ([`RecordRenderer::warm_up_all`],
/// [`PipelineBuild::add_pipeline`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PipelineRequest {
    pub program: RecordProgramId,
    pub formats: PassFormats,
    /// Layouts of the draw's own bind groups (groups 1, 2, ...).
    pub layouts: Vec<BindGroupLayout>,
    /// What the draw gives as [`RecordDraw::bindings`]. For what isn't there
    /// yet, give a [`placeholder`](ProgramBindings::placeholder).
    pub bindings: ProgramBindings,
}

impl PipelineRequest {
    /// For a program that needs no more than its batch.
    pub fn new(program: RecordProgramId, formats: PassFormats) -> Self {
        Self {
            program,
            formats,
            layouts: Vec::new(),
            bindings: ProgramBindings::new(),
        }
    }

    /// Puts the layouts that follow from the bindings after the others.
    fn resolve(
        &mut self,
        gpu: &Gpu,
        maker: &PipelineMaker,
        program: &Compiled,
    ) -> GraphicsResult<()> {
        let bindings = std::mem::take(&mut self.bindings);
        if !bindings.is_empty() {
            let first = 1 + self.layouts.len() as u32;
            let interface = program.interface()?;
            let own = interface.layouts(gpu, &maker.layouts, &bindings, first)?;
            self.layouts.extend(own.groups.iter().cloned());
        }
        Ok(())
    }
}

/// Programs and pipelines to compile while the renderer keeps drawing
/// ([`RecordRenderer::pipeline_build`]).
///
/// It holds all it needs, so it can go to another thread. [`Self::run`] does
/// the work there, and [`RecordRenderer::install`] takes the results in.
#[must_use = "nothing is compiled before `run`"]
pub struct PipelineBuild {
    gpu: Gpu,
    maker: PipelineMaker,
    /// The renderer's programs when the build was made.
    known: HashMap<RecordProgramId, Arc<Compiled>>,
    /// And the pipelines it had.
    made: Vec<PipelineRequest>,
    programs: Vec<(RecordProgramId, RecordProgram)>,
    requests: Vec<PipelineRequest>,
    threads: Option<usize>,
}

impl PipelineBuild {
    pub(crate) fn new(
        gpu: &Gpu,
        maker: PipelineMaker,
        known: HashMap<RecordProgramId, Arc<Compiled>>,
        made: Vec<PipelineRequest>,
    ) -> Self {
        Self {
            gpu: Gpu::from_parts(
                gpu.instance.clone(),
                gpu.adapter.clone(),
                gpu.device.clone(),
                gpu.queue.clone(),
            ),
            maker,
            known,
            made,
            programs: Vec::new(),
            requests: Vec::new(),
            threads: None,
        }
    }

    /// Compiles `program`. The id is for [`Self::add_pipeline`] now, and for
    /// draws once the build is installed.
    pub fn add_program(&mut self, program: RecordProgram) -> RecordProgramId {
        let id = self.maker.id();
        self.programs.push((id, program));
        id
    }

    /// Makes a pipeline, for a program of this build or one the renderer had
    /// when the build was made. Those that exist already are skipped.
    pub fn add_pipeline(&mut self, request: PipelineRequest) {
        if !self.made.contains(&request) && !self.requests.contains(&request) {
            self.requests.push(request);
        }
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
    pub fn run(self) -> BuiltPipelines {
        let gpu = &self.gpu;
        let mut built = BuiltPipelines::default();
        let mut known = self.known;
        let mut failed = Vec::new();
        let compiled = parallel(self.threads, self.programs, |(id, program)| {
            (id, Compiled::new(gpu, program))
        });
        for (id, compiled) in compiled {
            match compiled {
                Ok(compiled) => {
                    let compiled = Arc::new(compiled);
                    known.insert(id, compiled.clone());
                    built.programs.push((id, compiled));
                }
                Err(error) => {
                    failed.push(id);
                    built.failures.push(BuildFailure { program: id, error });
                }
            }
        }
        let mut requests = self.requests;
        // One failure each is enough.
        requests.retain(|request| !failed.contains(&request.program));
        let mut resolved: Vec<PipelineRequest> = Vec::new();
        for (request, done) in parallel(self.threads, requests, |mut request| {
            let program = known.get(&request.program).ok_or_else(unknown_program);
            let done = program.and_then(|p| request.resolve(gpu, &self.maker, p));
            (request, done)
        }) {
            match done {
                Ok(()) if self.made.contains(&request) || resolved.contains(&request) => {}
                Ok(()) => resolved.push(request),
                Err(error) => built.failures.push(BuildFailure {
                    program: request.program,
                    error,
                }),
            }
        }
        let pipelines = parallel(self.threads, resolved, |request| {
            let program = &known[&request.program];
            let pipeline = self
                .maker
                .make(gpu, program, &request.formats, &request.layouts);
            (request, pipeline)
        });
        for (request, pipeline) in pipelines {
            match pipeline {
                Ok(pipeline) => built.pipelines.push((request, pipeline)),
                Err(error) => built.failures.push(BuildFailure {
                    program: request.program,
                    error,
                }),
            }
        }
        built
    }
}

pub(crate) fn unknown_program() -> quasar_frame::GraphicsError {
    error("unknown or removed record program")
}

/// What a [`PipelineBuild`] made, for [`RecordRenderer::install`].
#[derive(Default)]
#[must_use = "install it in the renderer it was built for"]
pub struct BuiltPipelines {
    pub(crate) programs: Vec<(RecordProgramId, Arc<Compiled>)>,
    pub(crate) pipelines: Vec<(PipelineRequest, RenderPipeline)>,
    pub(crate) failures: Vec<BuildFailure>,
}

impl BuiltPipelines {
    /// What did not compile.
    pub fn failures(&self) -> &[BuildFailure] {
        &self.failures
    }
}

/// A program of a [`PipelineBuild`] that did not compile, or one of whose
/// pipelines could not be made.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildFailure {
    pub program: RecordProgramId,
    pub error: quasar_frame::GraphicsError,
}

/// What [`RecordRenderer::install`] took in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Installed {
    /// New programs that can be drawn with.
    pub programs: usize,
    /// New pipelines.
    pub pipelines: usize,
    /// Programs that failed to compile are unknown to the renderer. One that
    /// compiled but failed with a pipeline is there, and fails again when a
    /// draw needs that pipeline.
    pub failures: Vec<BuildFailure>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_work_keeps_its_order_and_its_limit() {
        for threads in [None, Some(1), Some(3), Some(100)] {
            let busy = AtomicUsize::new(0);
            let results = parallel(threads, (0..200).collect(), |i: usize| {
                let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
                assert!(threads.is_none_or(|most| now <= most));
                std::thread::yield_now();
                busy.fetch_sub(1, Ordering::SeqCst);
                i * 2
            });
            assert!(results.into_iter().eq((0..200).map(|i| i * 2)));
        }
        let caller = std::thread::current().id();
        let on = parallel(Some(1), vec![(); 4], |()| std::thread::current().id());
        assert!(on.into_iter().all(|thread| thread == caller));
    }

    #[test]
    fn builds_can_go_to_another_thread() {
        fn send<T: Send + 'static>() {}
        send::<PipelineBuild>();
        send::<BuiltPipelines>();
    }
}
