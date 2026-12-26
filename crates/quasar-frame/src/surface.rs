//! Drawing into a window: its surface, acquiring frames and presenting them.
use crate::error::no_device;
use crate::{
    FrameReport, Gpu, GpuOptions, GpuTiming, GraphicsResult, RenderTarget, TargetInfo, error,
    nanos, texture_2d, timing,
};
use std::{
    collections::VecDeque,
    fmt,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::Instant,
};
use vulkanic_gal::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionPolicy {
    Wait,
    Poll,
}

/// How finished frames get to the screen. Games offer both in their settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presentation {
    /// Whether a frame waits for the screen. A mode that the surface doesn't
    /// have becomes `AutoVsync` or `AutoNoVsync`, whichever is closer;
    /// [`FrameSurface::present_modes`] lists what it has.
    pub mode: PresentMode,
    /// How many frames may wait to be shown, at least 1. More of them help
    /// when the graphics card is the slow part, fewer make the game answer
    /// sooner.
    pub latency: u32,
    /// Whether another thread hands the frames to the system and waits for
    /// the next image, while the next frame is already recorded. That gives
    /// more frames a second where the CPU limits them, if a frame draws into
    /// textures of its own first: with [`FrameSurface::submit_early`], or in
    /// a composer with a post-process. It is no use with vsync, or when the
    /// graphics card is the slow part.
    pub own_thread: bool,
    /// How many frames the graphics card may still have to finish when the
    /// game goes on to its next one; `None` for no limit. Where the graphics
    /// card is the slow part, a limit of 1 or 2 keeps the frames evenly spaced
    /// and the game quick to answer. 0 costs frames a second.
    /// [`Self::latency`] only counts frames that wait to be shown.
    ///
    /// [`FrameSurface::present`] waits for that after it has submitted a
    /// frame, so read the player's input after it. With a submit thread, its
    /// `submit` waits instead, in the thread that makes the frames.
    pub unfinished: Option<u32>,
}
impl Default for Presentation {
    fn default() -> Self {
        Self {
            mode: PresentMode::AutoVsync,
            latency: 3,
            own_thread: false,
            unfinished: None,
        }
    }
}
impl Presentation {
    /// With `AutoVsync` when `vsync` is true, otherwise `AutoNoVsync`.
    pub fn with_vsync(self, vsync: bool) -> Self {
        let mode = match vsync {
            true => PresentMode::AutoVsync,
            false => PresentMode::AutoNoVsync,
        };
        Self { mode, ..self }
    }
}

/// Waits until the graphics card has finished a submission, such as
/// [`FrameReport::submission`], and all before it. Fails after 30 seconds.
pub fn wait_until_done(device: &Device, submission: SubmissionIndex) -> GraphicsResult<()> {
    let wait = PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(std::time::Duration::from_secs(30)),
    };
    device.poll(wait).map(|_| ()).map_err(error)
}

/// `mode`, or the closest that a surface with `modes` always takes.
fn closest(mode: PresentMode, modes: &[PresentMode]) -> PresentMode {
    match mode {
        _ if modes.contains(&mode) => mode,
        PresentMode::AutoNoVsync | PresentMode::Immediate | PresentMode::Mailbox => {
            PresentMode::AutoNoVsync
        }
        _ => PresentMode::AutoVsync,
    }
}

/// What of a frame was submitted before its image was there.
struct Early {
    started: Instant,
    /// How long it waited for the frame before it to be presented.
    wait_nanos: u64,
    submitted: Submitted,
}

struct Submitted {
    queries: Option<QuerySet>,
    submit_nanos: u64,
}

pub struct SurfaceFrame {
    pub target: RenderTarget,
    texture: SurfaceTexture,
    started: Instant,
    acquired: Instant,
    early: Option<Submitted>,
    acquire_nanos: u64,
    /// How long presenting and polling took for the frame before, if another
    /// thread did that.
    before: (u64, u64),
    _lease: Arc<()>,
}
impl SurfaceFrame {
    /// How long the frame waited: for its image, and for work of it that was
    /// [submitted early](FrameSurface::submit_early).
    pub fn waited_nanos(&self) -> u64 {
        self.acquire_nanos + self.early.as_ref().map_or(0, |early| early.submit_nanos)
    }
}
/// Presents frames on a thread of its own, and gets the image of the next
/// one. Work is submitted before that and never there: what a feature writes
/// with `Queue::write_buffer` goes with the next submission, so a frame may
/// only be recorded once the one before it is submitted. And work of the next
/// frame is only submitted once this one is presented: a card that gets both
/// the other way round may show this frame after that work, and frames come in
/// groups.
struct Presenter {
    frames: Option<Sender<(Arc<Surface<'static>>, SurfaceTexture)>>,
    images: Receiver<NextImage>,
    /// Told when a frame is presented, before the next image is there.
    presented: Receiver<()>,
    /// A frame is there that is not presented yet, as far as known.
    is_presenting: bool,
    /// A frame is there whose [`NextImage`] did not come back yet.
    is_busy: bool,
    thread: Option<JoinHandle<()>>,
}

struct NextImage {
    image: CurrentSurfaceTexture,
    /// How the frame before it was presented.
    polled: Result<PollStatus, PollError>,
    present_nanos: u64,
    poll_nanos: u64,
}

impl Presenter {
    fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let (frames, to_present) = channel::<(Arc<Surface<'static>>, SurfaceTexture)>();
        let (done, images) = channel();
        let (tell, presented) = channel();
        let (device, queue) = (gpu.device.clone(), gpu.queue.clone());
        let thread = std::thread::Builder::new()
            .name("quasar-present".into())
            .spawn(move || {
                for (surface, texture) in to_present {
                    let started = Instant::now();
                    queue.present(texture);
                    let presented = Instant::now();
                    let _ = tell.send(());
                    let polled = device.poll(PollType::Poll);
                    let poll_nanos = nanos(presented.elapsed());
                    let image = surface.get_current_texture();
                    drop(surface);
                    let next = NextImage {
                        image,
                        polled,
                        present_nanos: nanos(presented - started),
                        poll_nanos,
                    };
                    if done.send(next).is_err() {
                        break;
                    }
                }
            })
            .map_err(error)?;
        Ok(Self {
            frames: Some(frames),
            images,
            presented,
            is_presenting: false,
            is_busy: false,
            thread: Some(thread),
        })
    }

    fn present(&mut self, surface: &Arc<Surface<'static>>, texture: SurfaceTexture) {
        let frames = self.frames.as_ref().expect("there until it is dropped");
        // If the thread is gone, `wait` says so.
        let _ = frames.send((surface.clone(), texture));
        self.is_busy = true;
        self.is_presenting = true;
    }

    /// Waits until the last frame is presented.
    fn wait_presented(&mut self) {
        if std::mem::take(&mut self.is_presenting) {
            // If the thread is gone, `wait` says so.
            let _ = self.presented.recv();
        }
    }

    /// Waits until the frame is presented and the next image is there. `None`
    /// if there was no frame.
    fn wait(&mut self) -> GraphicsResult<Option<NextImage>> {
        if !std::mem::take(&mut self.is_busy) {
            return Ok(None);
        }
        self.wait_presented();
        let next = self.images.recv();
        next.map(Some)
            .map_err(|_| error("the thread that presents frames stopped"))
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.frames = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type SurfaceFactory = Box<dyn Fn(&Instance) -> GraphicsResult<Surface<'static>> + Send + Sync>;
/// Native surface lifecycle with safe window retention and explicit recovery.
pub struct FrameSurface {
    // The images have to go before their surface: these fields stay first.
    presenter: Option<Presenter>,
    /// What the presenter gave back that no frame has used yet.
    next: Option<NextImage>,
    pub surface: Arc<Surface<'static>>,
    pub config: SurfaceConfiguration,
    recreate: SurfaceFactory,
    size: (u32, u32),
    own_thread: bool,
    unfinished: Option<u32>,
    /// The last frames, oldest first, while `unfinished` limits them.
    submitted: VecDeque<SubmissionIndex>,
    dirty: bool,
    /// Whether frames get a depth texture, and the one they get.
    with_depth: bool,
    depth: Option<Texture>,
    lease: std::sync::Weak<()>,
    /// Whether an image was acquired that is not presented yet.
    holds_image: bool,
    early: Option<Early>,
}
impl FrameSurface {
    pub fn for_window<W>(window: Arc<W>, width: u32, height: u32) -> GraphicsResult<(Gpu, Self)>
    where
        W: DisplayAndWindowHandle + fmt::Debug + Send + Sync + 'static,
    {
        Self::for_window_with(
            window,
            width,
            height,
            InstanceDescriptor::new_without_display_handle_from_env(),
            &GpuOptions::default(),
        )
    }
    /// With the backends and flags of `descriptor` (its display is filled
    /// in) and a device of the game's choice.
    pub fn for_window_with<W>(
        window: Arc<W>,
        width: u32,
        height: u32,
        mut descriptor: InstanceDescriptor,
        options: &GpuOptions,
    ) -> GraphicsResult<(Gpu, Self)>
    where
        W: DisplayAndWindowHandle + fmt::Debug + Send + Sync + 'static,
    {
        descriptor.display = Some(Box::new(window.clone()));
        let instance = Instance::new(descriptor);
        let surface = instance.create_surface(window.clone()).map_err(no_device)?;
        let gpu = Gpu::request_with(instance, Some(&surface), options)?;
        let result = Self::configured(&gpu, surface, window, width, height)?;
        Ok((gpu, result))
    }

    /// A surface for another window (a second OS window of the same
    /// application) on a device made earlier, such as by
    /// [`FrameSurface::for_window`]. Fails if that device's adapter can't
    /// present to the window.
    pub fn for_window_on<W>(
        gpu: &Gpu,
        window: Arc<W>,
        width: u32,
        height: u32,
    ) -> GraphicsResult<Self>
    where
        W: DisplayAndWindowHandle + fmt::Debug + Send + Sync + 'static,
    {
        let surface = gpu.instance.create_surface(window.clone()).map_err(error)?;
        if !gpu.adapter.is_surface_supported(&surface) {
            return Err(error("the device can't present to this window"));
        }
        Self::configured(gpu, surface, window, width, height)
    }

    fn configured<W>(
        gpu: &Gpu,
        surface: Surface<'static>,
        window: Arc<W>,
        width: u32,
        height: u32,
    ) -> GraphicsResult<Self>
    where
        W: DisplayAndWindowHandle + fmt::Debug + Send + Sync + 'static,
    {
        let mut config = surface
            .get_default_config(&gpu.adapter, width.max(1), height.max(1))
            .ok_or_else(|| error("surface has no supported configuration"))?;
        let caps = surface.get_capabilities(&gpu.adapter);
        config.format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f, TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm))
            .unwrap_or(config.format);
        let Presentation {
            mode,
            latency,
            own_thread,
            unfinished,
        } = Presentation::default();
        config.present_mode = mode;
        config.desired_maximum_frame_latency = latency;
        let mut result = Self {
            presenter: None,
            next: None,
            surface: Arc::new(surface),
            config,
            recreate: Box::new(move |instance| {
                instance.create_surface(window.clone()).map_err(error)
            }),
            size: (width, height),
            own_thread,
            unfinished,
            submitted: VecDeque::new(),
            dirty: true,
            with_depth: true,
            depth: None,
            lease: std::sync::Weak::new(),
            holds_image: false,
            early: None,
        };
        result.configure(gpu)?;
        Ok(result)
    }
    fn configure(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        if self.lease.strong_count() != 0 {
            return Err(error(
                "drop or present the acquired frame before reconfiguring",
            ));
        }
        if self.size.0 == 0 || self.size.1 == 0 {
            return Ok(());
        }
        // An image that waits for the next frame has the old configuration.
        self.collect()?;
        self.next = None;
        self.config.width = self.size.0;
        self.config.height = self.size.1;
        self.surface.configure(&gpu.device, &self.config);
        self.depth = None;
        self.dirty = false;
        self.holds_image = false;
        Ok(())
    }
    /// Waits for the presenter, if it has a frame.
    fn collect(&mut self) -> GraphicsResult<()> {
        if let Some(presenter) = &mut self.presenter
            && let Some(next) = presenter.wait()?
        {
            self.next = Some(next);
        }
        Ok(())
    }
    pub fn reconfigure(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.dirty = true;
        self.configure(gpu)
    }
    /// Changes how frames get to the screen. This makes the window's images
    /// anew, which can take the time of a frame, unless nothing but
    /// [`Presentation::unfinished`] changes: a game can choose that one from
    /// the length of its frames, as often as it likes.
    pub fn set_presentation(&mut self, gpu: &Gpu, wanted: Presentation) -> GraphicsResult<()> {
        self.unfinished = wanted.unfinished;
        let mode = closest(wanted.mode, &self.present_modes(gpu));
        let latency = wanted.latency.max(1);
        let config = &mut self.config;
        if !self.dirty
            && (mode, latency, wanted.own_thread)
                == (
                    config.present_mode,
                    config.desired_maximum_frame_latency,
                    self.own_thread,
                )
        {
            return Ok(());
        }
        config.present_mode = mode;
        config.desired_maximum_frame_latency = latency;
        self.own_thread = wanted.own_thread;
        self.reconfigure(gpu)?;
        if !self.own_thread {
            self.presenter = None;
        }
        Ok(())
    }
    /// How frames get to the screen.
    pub fn presentation(&self) -> Presentation {
        Presentation {
            mode: self.config.present_mode,
            latency: self.config.desired_maximum_frame_latency,
            own_thread: self.own_thread,
            unfinished: self.unfinished,
        }
    }
    /// The modes that the surface has, for a settings menu. The two automatic
    /// ones always work and aren't in it.
    pub fn present_modes(&self, gpu: &Gpu) -> Vec<PresentMode> {
        self.surface.get_capabilities(&gpu.adapter).present_modes
    }
    /// Changes only the mode, as [`Presentation::with_vsync`] does.
    pub fn set_vsync(&mut self, gpu: &Gpu, vsync: bool) -> GraphicsResult<()> {
        self.set_presentation(gpu, self.presentation().with_vsync(vsync))
    }
    /// Whether frames come with a depth texture ([`RenderTarget::depth`]) in
    /// the size of the window, as they do at first. A game that draws its
    /// scene into textures of its own saves its memory without: 8 MB at
    /// 1920 x 1080, 33 MB at 3840 x 2160. Turned off before the first frame
    /// it is never made.
    pub fn set_depth(&mut self, enabled: bool) {
        self.with_depth = enabled;
        if !enabled {
            self.depth = None;
        }
    }
    fn depth_view(&mut self, gpu: &Gpu) -> GraphicsResult<Option<TextureView>> {
        if self.with_depth && self.depth.is_none() {
            self.depth = Some(texture_2d(
                &gpu.device,
                "surface depth",
                self.config.width,
                self.config.height,
                TextureFormat::Depth32Float,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )?);
        }
        let depth = self.depth.as_ref();
        Ok(depth.map(|t| t.create_view(&Default::default())))
    }
    /// Counts a frame that was submitted, and returns the one that the
    /// graphics card has to finish before the next.
    fn limit_unfinished(&mut self, frame: &SubmissionIndex) -> Option<SubmissionIndex> {
        let Some(limit) = self.unfinished else {
            self.submitted.clear();
            return None;
        };
        self.submitted.push_back(frame.clone());
        let over = self.submitted.len().checked_sub(limit as usize)?;
        self.submitted.drain(..over).next_back()
    }
    /// Whether it waits for the screen.
    pub fn vsync(&self) -> bool {
        self.config.present_mode == PresentMode::AutoVsync
    }
    pub fn render(
        &mut self,
        gpu: &Gpu,
        policy: CompletionPolicy,
        prepare: impl FnOnce(&Gpu, &RenderTarget) -> GraphicsResult<Vec<CommandBuffer>>,
    ) -> GraphicsResult<Option<FrameReport>> {
        let Some(frame) = self.acquire(gpu)? else {
            return Ok(None);
        };
        let acquired = frame.acquired;
        let commands = prepare(gpu, &frame.target)?;
        let prepared = Instant::now();
        let mut report = self.present_from(gpu, frame, commands, policy, prepared)?;
        report.prepare_nanos = nanos(prepared - acquired);
        Ok(Some(report))
    }
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.size != (width, height) {
            self.size = (width, height);
            self.dirty = true;
        }
    }
    pub fn size(&self) -> (u32, u32) {
        self.size
    }
    pub fn needs_resize(&self) -> bool {
        self.dirty
    }
    /// What the next frame's target will be, before there is an image for
    /// it. `None` while the window has no size.
    ///
    /// [`acquire`](Self::acquire) waits when the screen still shows or holds
    /// all images. A frame that draws into textures of its own first can
    /// record that before the wait, and keep the graphics card busy
    /// meanwhile: call this, [`submit_early`](Self::submit_early), then
    /// `acquire` and [`present`](Self::present) with the rest.
    pub fn next_target(&mut self, gpu: &Gpu) -> GraphicsResult<Option<TargetInfo>> {
        if self.size.0 == 0 || self.size.1 == 0 {
            return Ok(None);
        }
        // A frame that was dropped instead of presented keeps its image on
        // Vulkan, until the surface is configured again.
        let is_dropped = self.holds_image && self.lease.strong_count() == 0;
        if self.dirty || is_dropped {
            self.configure(gpu)?;
        }
        Ok(Some(TargetInfo {
            depth: self.depth_view(gpu)?,
            format: self.config.format,
            usage: self.config.usage,
            width: self.config.width,
            height: self.config.height,
        }))
    }
    /// Submits work of the frame that will be [acquired](Self::acquire) next
    /// and doesn't touch its image. The frame, which began at `started`,
    /// counts it in its report. With [`Presentation::own_thread`] it waits
    /// until the frame before is presented, so that the graphics card gets both
    /// in order. Do the same with work that you submit yourself: hand it over
    /// here.
    pub fn submit_early(&mut self, gpu: &Gpu, mut commands: Vec<CommandBuffer>, started: Instant) {
        let queries = timing::start_frame(gpu, &mut commands);
        let wait = Instant::now();
        if let Some(presenter) = &mut self.presenter {
            presenter.wait_presented();
        }
        let submit = Instant::now();
        gpu.queue.submit(commands);
        self.early = Some(Early {
            started,
            wait_nanos: nanos(submit - wait),
            submitted: Submitted {
                queries,
                submit_nanos: nanos(submit.elapsed()),
            },
        });
    }
    pub fn acquire(&mut self, gpu: &Gpu) -> GraphicsResult<Option<SurfaceFrame>> {
        let early = self.early.take();
        if self.lease.strong_count() != 0 {
            return Err(error("a surface frame is already acquired"));
        }
        let Some(info) = self.next_target(gpu)? else {
            return Ok(None);
        };
        let start = Instant::now();
        self.collect()?;
        let mut before = (0, 0);
        let image = match self.next.take() {
            Some(next) => {
                next.polled.map_err(error)?;
                before = (next.present_nanos, next.poll_nanos);
                next.image
            }
            None => self.surface.get_current_texture(),
        };
        let texture = match image {
            CurrentSurfaceTexture::Success(t) => t,
            CurrentSurfaceTexture::Suboptimal(t) => {
                self.dirty = true;
                t
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(None),
            CurrentSurfaceTexture::Outdated => {
                self.dirty = true;
                return Ok(None);
            }
            CurrentSurfaceTexture::Lost => {
                self.surface = Arc::new((self.recreate)(&gpu.instance)?);
                self.dirty = true;
                return Ok(None);
            }
            CurrentSurfaceTexture::Validation => {
                return Err(error("surface acquisition validation failure"));
            }
        };
        let mut target = RenderTarget::from_texture(&texture.texture);
        target.depth = info.depth;
        let lease = Arc::new(());
        self.lease = Arc::downgrade(&lease);
        self.holds_image = true;
        let acquired = Instant::now();
        let waited = early.as_ref().map_or(0, |early| early.wait_nanos);
        Ok(Some(SurfaceFrame {
            target,
            texture,
            started: early.as_ref().map_or(start, |early| early.started),
            acquired,
            early: early.map(|early| early.submitted),
            acquire_nanos: nanos(acquired - start) + waited,
            before,
            _lease: lease,
        }))
    }
    pub fn present(
        &mut self,
        gpu: &Gpu,
        frame: SurfaceFrame,
        commands: Vec<CommandBuffer>,
        policy: CompletionPolicy,
    ) -> GraphicsResult<FrameReport> {
        self.present_from(gpu, frame, commands, policy, Instant::now())
    }
    /// Presents what was ready at `started`. The end of each step is the start
    /// of the next: reading the clock takes microseconds on some machines.
    fn present_from(
        &mut self,
        gpu: &Gpu,
        frame: SurfaceFrame,
        mut commands: Vec<CommandBuffer>,
        policy: CompletionPolicy,
        started: Instant,
    ) -> GraphicsResult<FrameReport> {
        let (queries, early_nanos) = match frame.early {
            Some(early) => (early.queries, early.submit_nanos),
            None => (timing::start_frame(gpu, &mut commands), 0),
        };
        let gpu_timing = timing::end_frame(gpu, queries, &mut commands);
        let index = gpu.queue.submit(commands);
        let submitted = Instant::now();
        self.holds_image = false;
        let has_presenter = self.own_thread && policy == CompletionPolicy::Poll;
        if has_presenter {
            let presenter = match &mut self.presenter {
                Some(presenter) => presenter,
                None => self.presenter.insert(Presenter::new(gpu)?),
            };
            presenter.present(&self.surface, frame.texture);
        } else {
            gpu.queue.present(frame.texture);
        }
        let presented = Instant::now();
        let wait_for = match policy {
            CompletionPolicy::Wait => Some(index.clone()),
            CompletionPolicy::Poll => self.limit_unfinished(&index),
        };
        let blocking_waits = u64::from(wait_for.is_some());
        match wait_for {
            Some(frame) => wait_until_done(&gpu.device, frame)?,
            None if has_presenter => {}
            None => {
                gpu.device.poll(PollType::Poll).map_err(error)?;
            }
        }
        let done = Instant::now();
        let (present_nanos, wait_nanos) = match has_presenter {
            true => frame.before,
            false => (nanos(presented - submitted), nanos(done - presented)),
        };
        let gpu_frame_nanos = gpu_timing.as_ref().and_then(GpuTiming::nanos);
        Ok(FrameReport {
            gpu_timing,
            gpu_frame_nanos,
            blocking_waits,
            submission: Some(index),
            submit_nanos: nanos(submitted - started) + early_nanos,
            present_nanos,
            acquire_nanos: frame.acquire_nanos,
            wait_nanos,
            cpu_frame_nanos: nanos(done - frame.started),
            ..Default::default()
        })
    }
    /// Doesn't show a frame. Dropping it, as an error does, is the same.
    ///
    /// The next frame configures the surface again, which waits for the
    /// graphics card. If there is nothing new to show, don't
    /// [`acquire`](Self::acquire) a frame in the first place.
    pub fn cancel(&mut self, frame: SurfaceFrame) {
        drop(frame);
    }
    pub fn finish(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.collect()?;
        gpu.wait()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_that_a_surface_does_not_have_becomes_the_closest_one() {
        use PresentMode::*;
        let some = [Fifo, Mailbox];
        for (wanted, closest_one) in [
            (Fifo, Fifo),
            (Mailbox, Mailbox),
            (Immediate, AutoNoVsync),
            (AutoNoVsync, AutoNoVsync),
            (FifoRelaxed, AutoVsync),
            (AutoVsync, AutoVsync),
        ] {
            assert_eq!(closest(wanted, &some), closest_one);
        }
    }
}
