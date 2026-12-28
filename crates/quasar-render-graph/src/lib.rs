//! The frame composer: one frame on one GPU device, drawn by ordered
//! features from any renderer, from one extracted snapshot.
//!
//! * [`RenderSnapshot`]: per-frame data extracted from the simulation,
//!   keyed by type. Features read only the snapshot, never the game state,
//!   so the next tick can run while the GPU work is recorded.
//! * [`RenderFeature`]: one step of the frame (a 3D world pass, a voxel
//!   terrain pass, a 2D HUD, a raw wgpu pass via [`RawPass`]). Features run
//!   in `(order, insertion)` order. They return command buffers, or record
//!   into a [`FrameRecorder`] that neighbours share.
//! * [`Composer`]: the ordered features, with a per-feature report of
//!   command buffers, CPU time and stats.
//! * [`SubmitThread`]: an optional thread that owns the GPU, the composer
//!   and the output and does every GPU call, one frame in flight. The
//!   composer is built on that thread, so features need not be `Send`.
//! * [`pipeline`]: data-defined full-screen pass pipelines (shader packs)
//!   loaded from JSON and WGSL, run after the features.
//! * [`passes`]: full-screen passes with the game's own programs (SPIR-V, a
//!   naga module or WGSL), binding numbers and uniform layouts.
//! * `runtime` (feature): `Extract` systems fill `runtime::Extracted`,
//!   the `Render` schedule composes it inline or on the submit thread.

use quasar_frame::{
    CompletionPolicy, FrameReport, FrameSurface, Gpu, GpuStepTimes, GpuSteps, GraphicsResult,
    OffscreenTarget, Presentation, RenderTarget, record_and_submit,
};
use std::any::{Any, TypeId};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;
use vulkanic_gal::{CommandBuffer, SubmissionIndex};

pub mod passes;
pub mod pipeline;
mod record;
#[cfg(feature = "runtime")]
pub mod runtime;
mod targets;

pub use record::{FrameRecorder, RecordedWork};

enum Entry<'a> {
    Owned(Box<dyn Any + Send + Sync>),
    Borrowed(&'a dyn Any),
}

/// Data extracted for one frame, keyed by type. Values are owned (and can
/// cross to the submit thread) or borrowed for an inline frame.
#[derive(Default)]
pub struct RenderSnapshot<'a> {
    entries: Vec<(TypeId, Entry<'a>)>,
    /// The frame number, set by whoever builds the snapshot.
    pub frame: u64,
}

impl<'a> RenderSnapshot<'a> {
    pub fn new(frame: u64) -> Self {
        Self {
            entries: Vec::new(),
            frame,
        }
    }

    fn put(&mut self, id: TypeId, entry: Entry<'a>) {
        match self.entries.iter_mut().find(|(t, _)| *t == id) {
            Some(slot) => slot.1 = entry,
            None => self.entries.push((id, entry)),
        }
    }

    /// Adds (or replaces) an owned value.
    pub fn insert<T: Any + Send + Sync>(&mut self, value: T) -> &mut Self {
        self.put(TypeId::of::<T>(), Entry::Owned(Box::new(value)));
        self
    }

    /// Adds (or replaces) a borrowed value, for inline frames only.
    pub fn borrow<T: Any>(&mut self, value: &'a T) -> &mut Self {
        self.put(TypeId::of::<T>(), Entry::Borrowed(value));
        self
    }

    pub fn get<T: Any>(&self) -> Option<&T> {
        self.entries
            .iter()
            .find(|(t, _)| *t == TypeId::of::<T>())
            .and_then(|(_, e)| match e {
                Entry::Owned(b) => b.downcast_ref::<T>(),
                Entry::Borrowed(r) => r.downcast_ref::<T>(),
            })
    }

    pub fn contains<T: Any>(&self) -> bool {
        self.get::<T>().is_some()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether every value is owned (so the snapshot can be sent).
    pub fn is_owned(&self) -> bool {
        self.entries
            .iter()
            .all(|(_, e)| matches!(e, Entry::Owned(_)))
    }

    /// Converts to a snapshot that can cross threads, if nothing is
    /// borrowed.
    pub fn into_owned(self) -> Option<OwnedSnapshot> {
        let mut entries = Vec::with_capacity(self.entries.len());
        for (t, e) in self.entries {
            match e {
                Entry::Owned(b) => entries.push((t, b)),
                Entry::Borrowed(_) => return None,
            }
        }
        Some(OwnedSnapshot {
            entries,
            frame: self.frame,
        })
    }
}

/// A snapshot with only owned values: it can be sent to the submit thread
/// and kept in an ECS resource.
#[derive(Default)]
pub struct OwnedSnapshot {
    entries: Vec<(TypeId, Box<dyn Any + Send + Sync>)>,
    pub frame: u64,
}

impl OwnedSnapshot {
    pub fn new(frame: u64) -> Self {
        Self {
            entries: Vec::new(),
            frame,
        }
    }

    pub fn insert<T: Any + Send + Sync>(&mut self, value: T) -> &mut Self {
        let id = TypeId::of::<T>();
        match self.entries.iter_mut().find(|(t, _)| *t == id) {
            Some(slot) => slot.1 = Box::new(value),
            None => self.entries.push((id, Box::new(value))),
        }
        self
    }

    pub fn get<T: Any>(&self) -> Option<&T> {
        self.entries
            .iter()
            .find(|(t, _)| *t == TypeId::of::<T>())
            .and_then(|(_, b)| b.downcast_ref::<T>())
    }

    /// Takes a value out.
    pub fn remove<T: Any>(&mut self) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(t, _)| *t != TypeId::of::<T>());
        self.entries.len() != before
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// A borrowed view for composing.
    pub fn view(&self) -> RenderSnapshot<'_> {
        RenderSnapshot {
            entries: self
                .entries
                .iter()
                .map(|(t, b)| (*t, Entry::Borrowed(&**b as &dyn Any)))
                .collect(),
            frame: self.frame,
        }
    }
}

/// A camera chosen outside the game for this frame: an editor viewport, a
/// debug fly camera, a picture-in-picture view. Put it in the snapshot
/// (`snapshot.insert(camera)`); a feature that draws a camera view should
/// draw from it when the snapshot has one, and from the game's own camera
/// otherwise. Right-handed, `[0, 1]` clip depth (as `quasar-render-3d`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraOverride {
    /// World to view space.
    pub view: quasar_math::Mat4,
    /// View to clip space.
    pub projection: quasar_math::Mat4,
    /// Where the camera is, in world space.
    pub eye: quasar_math::Vec3,
    /// The output size in pixels this camera was made for.
    pub size: (u32, u32),
}

impl CameraOverride {
    /// `projection * view`.
    pub fn view_projection(&self) -> quasar_math::Mat4 {
        self.projection * self.view
    }

    /// The override in `snapshot`, if any.
    pub fn of(snapshot: &RenderSnapshot<'_>) -> Option<Self> {
        snapshot.get::<Self>().copied()
    }
}

/// What a feature sees while it records.
pub struct FeatureContext<'f> {
    pub gpu: &'f Gpu,
    pub target: &'f RenderTarget,
    pub snapshot: &'f RenderSnapshot<'f>,
    /// Frames composed before this one.
    pub frame: u64,
    /// Times this frame's steps on the GPU. A feature is one step, unless it
    /// ends steps of its own here; then it does so for all of its work.
    pub steps: &'f GpuSteps,
}

/// Counters a feature reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FeatureStats {
    pub draws: u64,
    /// The triangles in them, as far as the feature counts them.
    pub triangles: u64,
    pub upload_bytes: u64,
}

/// A feature's work for one frame.
#[derive(Default)]
pub struct FeatureOutput {
    pub commands: Vec<CommandBuffer>,
    pub stats: FeatureStats,
}

impl FeatureOutput {
    pub fn new(commands: Vec<CommandBuffer>) -> Self {
        Self {
            commands,
            stats: FeatureStats::default(),
        }
    }

    pub fn with_stats(mut self, stats: FeatureStats) -> Self {
        self.stats = stats;
        self
    }
}

/// One ordered step of a frame.
pub trait RenderFeature: Any {
    fn name(&self) -> &str;
    /// Records this frame's commands from the snapshot into command buffers
    /// of its own. A feature with nothing to draw returns none. A feature has
    /// this or [`record`](Self::record).
    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let _ = ctx;
        Ok(FeatureOutput::default())
    }
    /// Records this frame's work into `frame`, where it can share an encoder
    /// and a render pass with its neighbours, and draw into textures of its
    /// own before the window's image is there. Otherwise that is what
    /// [`prepare`](Self::prepare) returns.
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        let Some(target) = frame.target()? else {
            return Ok(FeatureStats::default());
        };
        let out = self.prepare(&FeatureContext {
            gpu: frame.gpu,
            target: &target,
            snapshot: frame.snapshot,
            frame: frame.frame,
            steps: frame.steps,
        })?;
        frame.push(out.commands);
        Ok(out.stats)
    }
    /// What it could not draw and why (a missing image), for people:
    /// the editor shows it over the viewport.
    fn problems(&self) -> &[String] {
        &[]
    }
    /// Whether something it should draw is still on its way, so that the
    /// next frame may show more.
    fn is_loading(&self) -> bool {
        false
    }
    /// Called when the output size changes.
    fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<()> {
        let _ = (gpu, width, height);
        Ok(())
    }
    /// Frees GPU resources.
    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let _ = gpu;
        Ok(())
    }
}

/// A feature from a closure that records its own wgpu passes.
pub struct RawPass<F> {
    name: String,
    record: F,
}

impl<F> RawPass<F>
where
    F: FnMut(&FeatureContext<'_>) -> GraphicsResult<Vec<CommandBuffer>> + 'static,
{
    pub fn new(name: impl Into<String>, record: F) -> Self {
        Self {
            name: name.into(),
            record,
        }
    }
}

impl<F> RenderFeature for RawPass<F>
where
    F: FnMut(&FeatureContext<'_>) -> GraphicsResult<Vec<CommandBuffer>> + 'static,
{
    fn name(&self) -> &str {
        &self.name
    }

    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        (self.record)(ctx).map(FeatureOutput::new)
    }
}

/// One feature's share of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureReport {
    pub name: String,
    /// Command buffers of its own. Encoders it shares with others don't
    /// count.
    pub command_buffers: usize,
    pub cpu_nanos: u64,
    pub stats: FeatureStats,
}

/// What the last composed frame did, feature by feature.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComposeReport {
    pub frame: u64,
    pub features: Vec<FeatureReport>,
    /// How long the GPU takes for each step of the frame, some frames later.
    /// `None` unless [`Gpu::set_gpu_timestamps`] is on and the GPU can.
    pub gpu_steps: Option<GpuStepTimes>,
}

impl ComposeReport {
    /// Stats summed over features.
    pub fn totals(&self) -> FeatureStats {
        self.features
            .iter()
            .fold(FeatureStats::default(), |a, f| FeatureStats {
                draws: a.draws + f.stats.draws,
                triangles: a.triangles + f.stats.triangles,
                upload_bytes: a.upload_bytes + f.stats.upload_bytes,
            })
    }
}

struct Slot {
    order: i32,
    seq: u64,
    enabled: bool,
    feature: Box<dyn RenderFeature>,
}

/// Ordered render features.
#[derive(Default)]
pub struct Composer {
    slots: Vec<Slot>,
    next_seq: u64,
    frame: u64,
    last: ComposeReport,
    post: Option<Box<dyn pipeline::PostProcess>>,
}

impl Composer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a feature at `order` (lower runs first; ties keep insertion
    /// order).
    pub fn add(&mut self, order: i32, feature: impl RenderFeature) -> &mut Self {
        self.slots.push(Slot {
            order,
            seq: self.next_seq,
            enabled: true,
            feature: Box::new(feature),
        });
        self.next_seq += 1;
        self.slots.sort_by_key(|s| (s.order, s.seq));
        self
    }

    /// Routes every feature into the post-process's scene target and runs
    /// it last, into the frame (for example a [`pipeline::DataPipeline`]).
    /// `None` draws features straight into the frame again.
    pub fn set_post(&mut self, post: Option<Box<dyn pipeline::PostProcess>>) {
        self.post = post;
    }

    /// Whether a post-process is set.
    pub fn has_post(&self) -> bool {
        self.post.is_some()
    }

    /// The post-process, to change its parameters.
    pub fn post_mut(&mut self) -> Option<&mut (dyn pipeline::PostProcess + 'static)> {
        self.post.as_deref_mut()
    }

    /// Whether a feature still [loads](RenderFeature::is_loading)
    /// something.
    pub fn is_loading(&self) -> bool {
        let mut on = self.slots.iter().filter(|s| s.enabled);
        on.any(|s| s.feature.is_loading())
    }

    /// Feature names in run order.
    pub fn names(&self) -> Vec<&str> {
        self.slots.iter().map(|s| s.feature.name()).collect()
    }

    /// Turns a feature on or off; returns whether it exists.
    pub fn set_enabled(&mut self, name: &str, enabled: bool) -> bool {
        let mut found = false;
        for s in self.slots.iter_mut().filter(|s| s.feature.name() == name) {
            s.enabled = enabled;
            found = true;
        }
        found
    }

    /// Moves a feature to a new order.
    pub fn set_order(&mut self, name: &str, order: i32) -> bool {
        let mut found = false;
        for s in self.slots.iter_mut().filter(|s| s.feature.name() == name) {
            s.order = order;
            found = true;
        }
        self.slots.sort_by_key(|s| (s.order, s.seq));
        found
    }

    /// The first feature of type `T`.
    pub fn feature_mut<T: RenderFeature>(&mut self) -> Option<&mut T> {
        self.slots.iter_mut().find_map(|s| {
            let any: &mut dyn Any = s.feature.as_mut();
            any.downcast_mut::<T>()
        })
    }

    pub fn feature<T: RenderFeature>(&self) -> Option<&T> {
        self.slots.iter().find_map(|s| {
            let any: &dyn Any = s.feature.as_ref();
            any.downcast_ref::<T>()
        })
    }

    /// What the enabled features could not draw and why.
    pub fn problems(&self) -> impl Iterator<Item = &str> {
        self.slots
            .iter()
            .filter(|s| s.enabled)
            .flat_map(|s| s.feature.problems())
            .map(String::as_str)
    }

    /// Frames composed so far.
    pub fn frames(&self) -> u64 {
        self.frame
    }

    pub fn last_report(&self) -> &ComposeReport {
        &self.last
    }

    /// Records every enabled feature in order and returns the command
    /// buffers in that order. For a window there is
    /// [`render_window`](Self::render_window).
    pub fn compose(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        snapshot: &RenderSnapshot<'_>,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        let mut commands = Vec::new();
        let steps = GpuSteps::begin(gpu, &mut commands);
        let snapshot = shorten(snapshot);
        let mut frame =
            FrameRecorder::into_target(gpu, target, snapshot, self.frame, &steps, commands);
        let mut report = self.record(&mut frame)?;
        let (commands, times) = frame.finish();
        report.gpu_steps = times;
        self.last = report;
        Ok(commands)
    }

    /// Composes one frame into a window and shows it. `None` if the window
    /// has no image for it, such as while it is minimized.
    ///
    /// What doesn't touch the window's image is submitted before the wait
    /// for it: with a [post-process](Self::set_post) everything else, and
    /// without one what the first features [record](FrameRecorder) before
    /// they ask for the target.
    pub fn render_window(
        &mut self,
        gpu: &Gpu,
        surface: &mut FrameSurface,
        snapshot: &RenderSnapshot<'_>,
        policy: CompletionPolicy,
    ) -> GraphicsResult<Option<FrameReport>> {
        let Some(info) = surface.next_target(gpu)? else {
            return Ok(None);
        };
        let mut commands = Vec::new();
        let steps = GpuSteps::begin(gpu, &mut commands);
        let (window, snapshot) = ((surface, info), shorten(snapshot));
        let mut frame =
            FrameRecorder::into_window(gpu, window, snapshot, self.frame, &steps, commands);
        let mut report = self.record(&mut frame)?;
        let (shown, times) = frame.present(policy)?;
        report.gpu_steps = times;
        self.last = report;
        Ok(shown)
    }

    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<ComposeReport> {
        let mut features = Vec::with_capacity(self.slots.len() + 1);
        if let Some(post) = &mut self.post {
            let scene = post.scene_target(frame.gpu, &frame.info())?;
            frame.set_scene(Some(scene));
        }
        // Each step starts when the last one ends: one clock reading a step.
        let mut last = Instant::now();
        let mut feature =
            |frame: &mut FrameRecorder<'_>,
             name: &str,
             record: &mut dyn FnMut(&mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats>|
             -> GraphicsResult<()> {
                let pushed = frame.pushed;
                frame.start_step();
                let stats = record(frame)?;
                frame.end_feature(name);
                let started = std::mem::replace(&mut last, Instant::now());
                features.push(FeatureReport {
                    name: name.to_owned(),
                    command_buffers: frame.pushed - pushed,
                    cpu_nanos: quasar_frame::nanos(last - started),
                    stats,
                });
                Ok(())
            };
        for slot in self.slots.iter_mut().filter(|s| s.enabled) {
            let name = slot.feature.name().to_owned();
            feature(frame, &name, &mut |frame| slot.feature.record(frame))?;
        }
        if let Some(post) = &mut self.post {
            frame.set_scene(None);
            feature(frame, "post", &mut |frame| {
                let Some(target) = frame.target()? else {
                    return Ok(FeatureStats::default());
                };
                let out = post.run(&FeatureContext {
                    gpu: frame.gpu,
                    target: &target,
                    snapshot: frame.snapshot,
                    frame: frame.frame,
                    steps: frame.steps,
                })?;
                frame.push(out.commands);
                Ok(out.stats)
            })?;
        }
        let report = ComposeReport {
            frame: self.frame,
            features,
            gpu_steps: None,
        };
        self.frame += 1;
        Ok(report)
    }

    /// Tells features the output size changed.
    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<()> {
        for s in &mut self.slots {
            s.feature.resize(gpu, width, height)?;
        }
        Ok(())
    }

    /// Frees every feature's GPU resources.
    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for s in &mut self.slots {
            s.feature.release(gpu)?;
        }
        Ok(())
    }

    /// Composes one frame into an offscreen target, waits and reads it back.
    pub fn render_offscreen(
        &mut self,
        gpu: &Gpu,
        target: &OffscreenTarget,
        snapshot: &RenderSnapshot<'_>,
    ) -> GraphicsResult<quasar_frame::OffscreenReport> {
        target.render(gpu, |gpu, t| self.compose(gpu, t, snapshot))
    }
}

/// `RenderSnapshot<'a>` is covariant in `'a`; this names the shorter
/// lifetime the feature context needs.
fn shorten<'s>(snapshot: &'s RenderSnapshot<'_>) -> &'s RenderSnapshot<'s> {
    snapshot
}

/// Where the submit thread draws.
pub enum Output {
    /// An offscreen target; frames can be read back.
    Offscreen(OffscreenTarget),
    /// A window surface; frames are presented.
    Surface(FrameSurface),
}

type Edit = Box<dyn FnOnce(&Gpu, &mut Composer) + Send>;

enum Job {
    Frame {
        snapshot: OwnedSnapshot,
        readback: bool,
    },
    Resize(u32, u32),
    Present(Presentation),
    Edit(Edit),
}

/// One frame finished by the submit thread.
#[derive(Debug, Clone)]
pub struct FrameResult {
    pub frame: u64,
    pub report: FrameReport,
    pub compose: ComposeReport,
    /// Pixels, when requested from an offscreen output.
    pub rgba: Option<Vec<u8>>,
    /// Whether a surface frame was presented (false when the surface was
    /// unavailable, for example while minimized).
    pub presented: bool,
}

type Owned = GraphicsResult<(Gpu, Output)>;

/// A thread that owns the GPU, the composer and the output, and does every
/// GPU call. At most one frame waits while another is recorded, so the
/// simulation runs ahead by at most one frame.
pub struct SubmitThread {
    jobs: Option<SyncSender<Job>>,
    results: Receiver<GraphicsResult<FrameResult>>,
    /// The submission of each frame, `None` if it failed or wasn't shown.
    submissions: Receiver<Option<SubmissionIndex>>,
    /// Frames whose submission wasn't received yet.
    not_received: usize,
    handle: Option<JoinHandle<Owned>>,
    pending: usize,
    gpu: Gpu,
    /// What a surface was last asked for.
    surface: Option<((u32, u32), Presentation)>,
    /// [`Presentation::unfinished`], for either output.
    unfinished: Option<u32>,
}

impl SubmitThread {
    /// Starts the thread. `build` runs on it and creates the composer, so
    /// features never cross threads and need not be `Send` (a text engine
    /// behind `Rc` is fine). Returns once the composer is built.
    pub fn spawn<B>(gpu: Gpu, output: Output, build: B) -> GraphicsResult<Self>
    where
        B: FnOnce(&Gpu) -> GraphicsResult<Composer> + Send + 'static,
    {
        let (jobs, job_rx) = sync_channel::<Job>(1);
        // Without a limit: the thread must never wait for someone to look at
        // the results, who may be waiting for it in `submit`.
        let (result_tx, results) = channel();
        let (submission_tx, submissions) = channel();
        let (ready_tx, ready_rx) = sync_channel::<GraphicsResult<()>>(1);
        let shared = gpu.clone();
        let surface = match &output {
            Output::Surface(surface) => Some((surface.size(), surface.presentation())),
            Output::Offscreen(_) => None,
        };
        let handle = std::thread::Builder::new()
            .name("quasar-submit".into())
            .spawn(move || -> Owned {
                let (gpu, mut output) = (gpu, output);
                let mut composer = match build(&gpu) {
                    Ok(c) => {
                        let _ = ready_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(quasar_frame::error(e.to_string())));
                        return Err(e);
                    }
                };
                // What went wrong between two frames is the next one's error.
                let mut between = Ok(());
                while let Ok(job) = job_rx.recv() {
                    match job {
                        Job::Resize(w, h) => {
                            let resized = match &mut output {
                                Output::Surface(surface) => {
                                    surface.resize(w, h);
                                    Ok(())
                                }
                                Output::Offscreen(_) if w == 0 || h == 0 => continue,
                                Output::Offscreen(target) => target.resize(&gpu, w, h),
                            };
                            let told = resized.and_then(|()| composer.resize(&gpu, w, h));
                            between = between.and(told);
                        }
                        Job::Present(wanted) => {
                            if let Output::Surface(surface) = &mut output {
                                between = between.and(surface.set_presentation(&gpu, wanted));
                            }
                        }
                        Job::Edit(edit) => edit(&gpu, &mut composer),
                        Job::Frame { snapshot, readback } => {
                            let result = std::mem::replace(&mut between, Ok(())).and_then(|()| {
                                run_frame(&gpu, &mut composer, &mut output, &snapshot, readback)
                            });
                            let submission = result.as_ref().ok();
                            let submission = submission.and_then(|r| r.report.submission.clone());
                            // First the result: it is there once `submit`
                            // has waited for the submission.
                            if result_tx.send(result).is_err() {
                                break;
                            }
                            let _ = submission_tx.send(submission);
                        }
                    }
                }
                composer.release(&gpu)?;
                Ok((gpu, output))
            })
            .map_err(|e| quasar_frame::error(format!("spawn submit thread: {e}")))?;
        let mut thread = Self {
            jobs: Some(jobs),
            results,
            submissions,
            not_received: 0,
            handle: Some(handle),
            pending: 0,
            gpu: shared,
            unfinished: surface.and_then(|(_, shown)| shown.unfinished),
            surface,
        };
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(thread),
            Ok(Err(e)) => {
                thread.handle.take().map(|h| h.join());
                Err(e)
            }
            Err(_) => Err(quasar_frame::error("submit thread stopped while building")),
        }
    }

    /// Runs `edit` on the submit thread between frames, for example to
    /// enable or reorder features.
    pub fn edit(
        &mut self,
        edit: impl FnOnce(&Gpu, &mut Composer) + Send + 'static,
    ) -> GraphicsResult<()> {
        self.jobs
            .as_ref()
            .expect("submit thread running")
            .send(Job::Edit(Box::new(edit)))
            .map_err(|_| quasar_frame::error("submit thread stopped"))
    }

    /// Queues a frame. Blocks while another frame is already queued, and
    /// then until the graphics card has no more frames left than
    /// [`Presentation::unfinished`] allows. So make the next frame, and read
    /// the player's input for it, after this.
    pub fn submit(&mut self, snapshot: OwnedSnapshot, readback: bool) -> GraphicsResult<()> {
        self.jobs
            .as_ref()
            .expect("submit thread running")
            .send(Job::Frame { snapshot, readback })
            .map_err(|_| quasar_frame::error("submit thread stopped"))?;
        self.pending += 1;
        self.not_received += 1;
        self.limit_unfinished()
    }

    fn limit_unfinished(&mut self) -> GraphicsResult<()> {
        let limit = self.unfinished;
        let mut wait_for = None;
        while self.not_received > 0 {
            let submission = match limit {
                Some(limit) if self.not_received > limit as usize => {
                    let stopped = |_| quasar_frame::error("submit thread stopped");
                    self.submissions.recv().map_err(stopped)?
                }
                Some(_) => break,
                None => match self.submissions.try_recv() {
                    Ok(submission) => submission,
                    Err(_) => break,
                },
            };
            self.not_received -= 1;
            wait_for = submission.or(wait_for);
        }
        match wait_for {
            Some(submission) if limit.is_some() => {
                quasar_frame::wait_until_done(&self.gpu.device, submission)
            }
            _ => Ok(()),
        }
    }

    /// Resizes the output for the frames submitted after this, and tells the
    /// features. An offscreen target keeps its size when this one is 0, as that
    /// of a minimized window.
    pub fn resize(&mut self, width: u32, height: u32) -> GraphicsResult<()> {
        self.jobs
            .as_ref()
            .expect("submit thread running")
            .send(Job::Resize(width, height))
            .map_err(|_| quasar_frame::error("submit thread stopped"))?;
        if let Some((size, _)) = &mut self.surface {
            *size = (width, height);
        }
        Ok(())
    }

    /// Changes how a surface shows the frames submitted after this. For an
    /// offscreen target only [`Presentation::unfinished`] counts, which it has
    /// no limit for at first.
    pub fn set_presentation(&mut self, wanted: Presentation) -> GraphicsResult<()> {
        self.unfinished = wanted.unfinished;
        let Some((_, last)) = &mut self.surface else {
            return Ok(());
        };
        *last = wanted;
        self.jobs
            .as_ref()
            .expect("submit thread running")
            .send(Job::Present(wanted))
            .map_err(|_| quasar_frame::error("submit thread stopped"))
    }

    /// The size and presentation that the surface was last asked for; `None`
    /// for an offscreen target.
    pub fn surface(&self) -> Option<((u32, u32), Presentation)> {
        self.surface
    }

    /// What the thread draws with, to create resources on other threads.
    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// Frames submitted but not yet collected.
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// A finished frame, if one is ready.
    pub fn try_result(&mut self) -> Option<GraphicsResult<FrameResult>> {
        match self.results.try_recv() {
            Ok(r) => {
                self.pending -= 1;
                Some(r)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                let lost = std::mem::take(&mut self.pending) > 0;
                lost.then(|| Err(quasar_frame::error("submit thread stopped")))
            }
        }
    }

    /// Waits for the next finished frame.
    pub fn wait_result(&mut self) -> GraphicsResult<FrameResult> {
        match self.results.recv() {
            Ok(r) => {
                self.pending -= 1;
                r
            }
            Err(_) => {
                self.pending = 0;
                Err(quasar_frame::error("submit thread stopped"))
            }
        }
    }

    /// Waits for every pending frame, stops the thread (which releases the
    /// composer's features) and returns the GPU and output so they can be
    /// released.
    pub fn finish(mut self) -> GraphicsResult<(Gpu, Output, Vec<FrameResult>)> {
        let mut rest = Vec::new();
        while self.pending > 0 {
            rest.push(self.wait_result()?);
        }
        drop(self.jobs.take());
        let (gpu, output) = self
            .handle
            .take()
            .expect("submit thread")
            .join()
            .map_err(|_| quasar_frame::error("submit thread panicked"))??;
        Ok((gpu, output, rest))
    }
}

impl Drop for SubmitThread {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run_frame(
    gpu: &Gpu,
    composer: &mut Composer,
    output: &mut Output,
    snapshot: &OwnedSnapshot,
    readback: bool,
) -> GraphicsResult<FrameResult> {
    let view = snapshot.view();
    match output {
        Output::Offscreen(target) => {
            if readback {
                let report = composer.render_offscreen(gpu, target, &view)?;
                Ok(FrameResult {
                    frame: snapshot.frame,
                    report: report.profile,
                    compose: composer.last_report().clone(),
                    rgba: Some(report.rgba),
                    presented: false,
                })
            } else {
                let started = Instant::now();
                let target_ref = target.target();
                let (_, mut report) =
                    record_and_submit(gpu, |gpu| composer.compose(gpu, target_ref, &view))?;
                report.cpu_frame_nanos = quasar_frame::nanos(started.elapsed());
                Ok(FrameResult {
                    frame: snapshot.frame,
                    report,
                    compose: composer.last_report().clone(),
                    rgba: None,
                    presented: false,
                })
            }
        }
        Output::Surface(surface) => {
            let report = composer.render_window(gpu, surface, &view, CompletionPolicy::Poll)?;
            Ok(FrameResult {
                frame: snapshot.frame,
                presented: report.is_some(),
                report: report.unwrap_or_default(),
                compose: composer.last_report().clone(),
                rgba: None,
            })
        }
    }
}
