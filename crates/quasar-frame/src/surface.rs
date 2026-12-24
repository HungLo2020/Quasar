//! Drawing into a window: its surface, acquiring frames and presenting them.
use crate::error::no_device;
use crate::{
    FrameReport, Gpu, GpuOptions, GpuTiming, GraphicsResult, RenderTarget, error, nanos,
    texture_2d, timing,
};
use std::{fmt, sync::Arc, time::Instant};
use vulkanic_gal::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionPolicy {
    Wait,
    Poll,
}

pub struct SurfaceFrame {
    pub target: RenderTarget,
    texture: SurfaceTexture,
    started: Instant,
    acquire_nanos: u64,
    _lease: Arc<()>,
}
type SurfaceFactory = Box<dyn Fn(&Instance) -> GraphicsResult<Surface<'static>> + Send + Sync>;
/// Native surface lifecycle with safe window retention and explicit recovery.
pub struct FrameSurface {
    pub surface: Surface<'static>,
    pub config: SurfaceConfiguration,
    recreate: SurfaceFactory,
    size: (u32, u32),
    dirty: bool,
    /// Whether frames get a depth texture, and the one they get.
    with_depth: bool,
    depth: Option<Texture>,
    lease: std::sync::Weak<()>,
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
        config.present_mode = PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 3;
        let mut result = Self {
            surface,
            config,
            recreate: Box::new(move |instance| {
                instance.create_surface(window.clone()).map_err(error)
            }),
            size: (width, height),
            dirty: true,
            with_depth: true,
            depth: None,
            lease: std::sync::Weak::new(),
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
        self.config.width = self.size.0;
        self.config.height = self.size.1;
        self.surface.configure(&gpu.device, &self.config);
        self.depth = None;
        self.dirty = false;
        Ok(())
    }
    pub fn reconfigure(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.dirty = true;
        self.configure(gpu)
    }
    /// Presents with `PresentMode::AutoVsync` when `vsync` is true, otherwise
    /// `AutoNoVsync` (benchmarks), and reconfigures the surface.
    pub fn set_vsync(&mut self, gpu: &Gpu, vsync: bool) -> GraphicsResult<()> {
        self.config.present_mode = if vsync {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        };
        self.reconfigure(gpu)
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
        let start = Instant::now();
        let commands = prepare(gpu, &frame.target)?;
        let prepare_nanos = nanos(start.elapsed());
        let mut report = self.present(gpu, frame, commands, policy)?;
        report.prepare_nanos = prepare_nanos;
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
    pub fn acquire(&mut self, gpu: &Gpu) -> GraphicsResult<Option<SurfaceFrame>> {
        if self.size.0 == 0 || self.size.1 == 0 {
            return Ok(None);
        }
        if self.lease.strong_count() != 0 {
            return Err(error("a surface frame is already acquired"));
        }
        if self.dirty {
            self.configure(gpu)?;
        }
        let depth = self.depth_view(gpu)?;
        let start = Instant::now();
        let texture = match self.surface.get_current_texture() {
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
                self.surface = (self.recreate)(&gpu.instance)?;
                self.dirty = true;
                return Ok(None);
            }
            CurrentSurfaceTexture::Validation => {
                return Err(error("surface acquisition validation failure"));
            }
        };
        let mut target = RenderTarget::from_texture(&texture.texture);
        target.depth = depth;
        let lease = Arc::new(());
        self.lease = Arc::downgrade(&lease);
        Ok(Some(SurfaceFrame {
            target,
            texture,
            started: start,
            acquire_nanos: nanos(start.elapsed()),
            _lease: lease,
        }))
    }
    pub fn present(
        &mut self,
        gpu: &Gpu,
        frame: SurfaceFrame,
        mut commands: Vec<CommandBuffer>,
        policy: CompletionPolicy,
    ) -> GraphicsResult<FrameReport> {
        let gpu_timing = timing::time_frame(gpu, &mut commands);
        let started = Instant::now();
        let index = gpu.queue.submit(commands);
        let submit_nanos = nanos(started.elapsed());
        let present = Instant::now();
        gpu.queue.present(frame.texture);
        let present_nanos = nanos(present.elapsed());
        let wait = Instant::now();
        match policy {
            CompletionPolicy::Wait => {
                gpu.device
                    .poll(PollType::Wait {
                        submission_index: Some(index),
                        timeout: Some(std::time::Duration::from_secs(30)),
                    })
                    .map_err(error)?;
            }
            CompletionPolicy::Poll => {
                gpu.device.poll(PollType::Poll).map_err(error)?;
            }
        }
        let gpu_frame_nanos = gpu_timing.as_ref().and_then(GpuTiming::nanos);
        Ok(FrameReport {
            gpu_timing,
            gpu_frame_nanos,
            blocking_waits: u64::from(policy == CompletionPolicy::Wait),
            submit_nanos,
            present_nanos,
            acquire_nanos: frame.acquire_nanos,
            wait_nanos: nanos(wait.elapsed()),
            cpu_frame_nanos: nanos(frame.started.elapsed()),
            ..Default::default()
        })
    }
    pub fn cancel(&mut self, frame: SurfaceFrame) {
        drop(frame);
    }
    pub fn finish(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        gpu.wait()
    }
}
