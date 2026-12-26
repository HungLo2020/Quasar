//! The device and its queue: opening, submitting work and catching errors.
use crate::error::no_device;
use crate::{FrameReport, GraphicsResult, error, nanos, timing};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    time::Instant,
};
use vulkanic_gal::*;

/// Native startup helper. It parks instead of spinning while asynchronous initialization wakes it.
pub fn block_on<T>(future: impl Future<Output = T>) -> T {
    struct Thread(std::thread::Thread);
    impl Wake for Thread {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Thread(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// What a game chooses about its device ([`Gpu::request_with`],
/// [`FrameSurface::for_window_with`](crate::FrameSurface::for_window_with)).
#[derive(Clone, Debug)]
pub struct GpuOptions {
    /// Features the game's own shaders and textures use, on top of those
    /// that Quasar's renderers do. The device gets the ones that the
    /// graphics card has: look at `device.features()` before using one.
    /// Experimental features are left out.
    pub features: Features,
    /// How the device allocates memory. [`MemoryHints::Performance`] takes
    /// it in large blocks; [`MemoryHints::MemoryUsage`] in small ones, which
    /// suits a small game on a computer that shares its memory with the
    /// graphics card.
    pub memory_hints: MemoryHints,
}
impl Default for GpuOptions {
    fn default() -> Self {
        Self {
            features: Features::empty(),
            memory_hints: MemoryHints::Performance,
        }
    }
}

/// Convenience owner only. Fields are unmodified upstream objects and may be shared directly.
pub struct Gpu {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
    timestamps: std::sync::atomic::AtomicBool,
    pub(crate) staging: std::sync::Arc<crate::upload::StagingPool>,
    pub(crate) pipelines: Option<crate::pipeline_cache::KeptPipelines>,
}
impl Gpu {
    pub fn headless() -> GraphicsResult<Self> {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle_from_env());
        Self::request(instance, None)
    }
    /// A device that needs no graphics card and draws nothing, for a game's own
    /// tests. The code that draws runs as ever: textures, pipelines and passes
    /// are made and checked, and frames are reported. But no shader runs, and
    /// a texture that is read back is all zeros.
    ///
    /// Tests can have one each at the same time. It has every feature, and
    /// textures as large as on a desktop graphics card, so it can't tell what a
    /// player's computer is able to do. [`headless`](Self::headless) never
    /// chooses it.
    #[cfg(feature = "noop")]
    pub fn without_card() -> GraphicsResult<Self> {
        let mut choice = InstanceDescriptor::new_without_display_handle();
        choice.backends = Backends::NOOP;
        choice.backend_options.noop = NoopBackendOptions {
            enable: true,
            // Without limits, wgpu itself runs out of room.
            limits: Some(Limits {
                max_texture_dimension_1d: 16384,
                max_texture_dimension_2d: 16384,
                max_texture_dimension_3d: 2048,
                max_texture_array_layers: 2048,
                max_bind_groups: 8,
                max_bind_groups_plus_vertex_buffers: 24,
                max_vertex_buffers: 16,
                max_color_attachments: 8,
                min_uniform_buffer_offset_alignment: 256,
                min_storage_buffer_offset_alignment: 256,
                ..Limits::unlimited()
            }),
            ..NoopBackendOptions::default()
        };
        let instance = Instance::new(choice);
        let adapter = block_on(instance.request_adapter(&RequestAdapterOptions::default()));
        let adapter = adapter.map_err(error)?;
        Self::with_adapter(instance, adapter, &GpuOptions::default())
    }
    pub fn request(instance: Instance, surface: Option<&Surface<'_>>) -> GraphicsResult<Self> {
        Self::request_with(instance, surface, &GpuOptions::default())
    }
    /// A device with what the game chooses.
    pub fn request_with(
        instance: Instance,
        surface: Option<&Surface<'_>>,
        options: &GpuOptions,
    ) -> GraphicsResult<Self> {
        let adapter = block_on(util::initialize_adapter_from_env_or_default(
            &instance, surface,
        ))
        .map_err(no_device)?;
        Self::with_adapter(instance, adapter, options)
    }
    fn with_adapter(
        instance: Instance,
        adapter: Adapter,
        options: &GpuOptions,
    ) -> GraphicsResult<Self> {
        // Optional capabilities are requested only when the adapter has them;
        // renderers check `device.features()` and fall back otherwise.
        let optional = Features::TIMESTAMP_QUERY
            | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
            | Features::INDIRECT_FIRST_INSTANCE
            | Features::MULTI_DRAW_INDIRECT_COUNT
            | Features::PIPELINE_CACHE
            | options.features;
        let optional = optional - Features::all_experimental_mask();
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
            label: Some("Quasar shared device"),
            required_features: adapter.features() & optional,
            required_limits: adapter.limits(),
            experimental_features: ExperimentalFeatures::disabled(),
            memory_hints: options.memory_hints.clone(),
            trace: Trace::Off,
        }))
        .map_err(|e| {
            error(format!(
                "requesting device on {} ({:?}): {e}",
                adapter.get_info().name,
                adapter.get_info().backend
            ))
        })?;
        Ok(Self::from_parts(instance, adapter, device, queue))
    }
    /// Adopt caller-created native objects without creating or translating a device.
    /// All four objects must belong to the same upstream instance/adapter/device.
    pub fn from_parts(instance: Instance, adapter: Adapter, device: Device, queue: Queue) -> Self {
        Self {
            instance,
            adapter,
            device,
            queue,
            timestamps: std::sync::atomic::AtomicBool::new(false),
            staging: std::sync::Arc::default(),
            pipelines: None,
        }
    }
    /// Enable optional per-frame native timestamp queries. Disabled for
    /// ordinary rendering. When on (and the adapter supports timestamp
    /// queries inside encoders, see [`Self::gpu_timestamps_supported`]),
    /// [`FrameReport::gpu_frame_nanos`] is filled for every frame, including
    /// headless [`OffscreenTarget::render`](crate::OffscreenTarget::render) benchmarks.
    pub fn set_gpu_timestamps(&self, enabled: bool) {
        self.timestamps
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }
    /// Whether the device can time frames (see [`Self::set_gpu_timestamps`]).
    pub fn gpu_timestamps_supported(&self) -> bool {
        self.device
            .features()
            .contains(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
    }
    /// Whether frames are currently timed.
    pub fn gpu_timestamps_enabled(&self) -> bool {
        self.timestamps.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn wait(&self) -> GraphicsResult<()> {
        self.device
            .poll(PollType::wait_indefinitely())
            .map(|_| ())
            .map_err(error)
    }
    /// Frees the buffers that [`StagingBatch`](crate::StagingBatch) keeps for
    /// later frames, at most 8 MiB. New uploads make new ones.
    pub fn free_uploads(&self) {
        self.staging.clear();
    }
    pub fn encoder(&self, label: &str) -> CommandEncoder {
        self.device
            .create_command_encoder(&CommandEncoderDescriptor { label: Some(label) })
    }
}

/// Return upstream validation, internal and allocation errors through native scopes.
pub fn validation_scope<T>(gpu: &Gpu, operation: impl FnOnce() -> T) -> GraphicsResult<T> {
    let validation = gpu.device.push_error_scope(ErrorFilter::Validation);
    let internal = gpu.device.push_error_scope(ErrorFilter::Internal);
    let allocation = gpu.device.push_error_scope(ErrorFilter::OutOfMemory);
    let value = operation();
    let allocation_error = block_on(allocation.pop());
    let internal_error = block_on(internal.pop());
    let validation_error = block_on(validation.pop());
    if let Some(e) = allocation_error.or(internal_error).or(validation_error) {
        Err(error(e))
    } else {
        Ok(value)
    }
}

/// Bind group entries from `(binding, resource)` pairs, for
/// `BindGroupDescriptor::entries`.
pub fn bind_entries<'a, const N: usize>(
    entries: [(u32, BindingResource<'a>); N],
) -> [BindGroupEntry<'a>; N] {
    entries.map(|(binding, resource)| BindGroupEntry { binding, resource })
}

pub fn record_and_submit(
    gpu: &Gpu,
    prepare: impl FnOnce(&Gpu) -> GraphicsResult<Vec<CommandBuffer>>,
) -> GraphicsResult<(SubmissionIndex, FrameReport)> {
    let started = Instant::now();
    let mut commands = prepare(gpu)?;
    let gpu_timing = timing::time_frame(gpu, &mut commands);
    let prepared = Instant::now();
    let index = gpu.queue.submit(commands);
    let submitted = Instant::now();
    Ok((
        index.clone(),
        FrameReport {
            gpu_timing,
            submission: Some(index),
            prepare_nanos: nanos(prepared - started),
            submit_nanos: nanos(submitted - prepared),
            cpu_frame_nanos: nanos(submitted - started),
            ..Default::default()
        },
    ))
}
