//! The device and its queue: opening, submitting work and catching errors.
use crate::error::no_device;
use crate::{FrameReport, GraphicsResult, error, nanos, timing};
use std::{
    future::Future,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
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

/// The device and what goes with it. The fields are wgpu's own objects.
///
/// A clone is another handle to the same device, for a thread that makes
/// textures or pipelines on the side. All of them share the pipelines of
/// [`keep_pipelines`](Self::keep_pipelines), whether frames are timed and the
/// memory for uploads, no matter which one changes that.
#[derive(Clone)]
pub struct Gpu {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
    timestamps: Arc<AtomicBool>,
    pub(crate) pictures: crate::step_pictures::Requested,
    pub(crate) staging: Arc<crate::upload::StagingPool>,
    pub(crate) pipelines: Arc<RwLock<Option<crate::pipeline_cache::KeptPipelines>>>,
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
    /// Tests can have one each at the same time. It has the features that
    /// [`headless`](Self::headless) asks for, and textures as large as on a
    /// desktop graphics card, so it can't tell what a player's computer is
    /// able to do. `headless` never chooses it.
    #[cfg(feature = "noop")]
    pub fn without_card() -> GraphicsResult<Self> {
        Self::without_card_with(&GpuOptions::default())
    }
    /// [`without_card`](Self::without_card) with the features that the game
    /// asks a real device for. It has all but
    /// `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES` and experimental ones.
    ///
    /// So a texture can only be used as WebGPU promises for its format and
    /// these features: `Rg11b10Ufloat` can be drawn to with
    /// `RG11B10UFLOAT_RENDERABLE`, but nothing makes `R8Uint` a storage
    /// texture, although desktop cards can do that. wgpu's `noop` backend knows
    /// no more. Ask [`format_features`](Self::format_features) what
    /// a format can do, not the adapter, which answers "nothing" here.
    #[cfg(feature = "noop")]
    pub fn without_card_with(options: &GpuOptions) -> GraphicsResult<Self> {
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
        // With it, the adapter decides about formats, and this one allows none.
        let unusable = Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let options = GpuOptions {
            features: options.features - unusable,
            ..options.clone()
        };
        Self::with_adapter(instance, adapter, &options)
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
            | Features::TEXTURE_COMPRESSION_BC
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
    /// Takes a device that the caller made. All four belong together. For
    /// another handle to the device of a `Gpu`, clone that instead.
    pub fn from_parts(instance: Instance, adapter: Adapter, device: Device, queue: Queue) -> Self {
        Self {
            instance,
            adapter,
            device,
            queue,
            timestamps: Arc::default(),
            pictures: Arc::default(),
            staging: Arc::default(),
            pipelines: Arc::default(),
        }
    }
    /// Enable optional per-frame native timestamp queries. Disabled for
    /// ordinary rendering. When on (and the adapter supports timestamp
    /// queries inside encoders, see [`Self::gpu_timestamps_supported`]),
    /// [`FrameReport::gpu_frame_nanos`] is filled for every frame, including
    /// headless [`OffscreenTarget::render`](crate::OffscreenTarget::render) benchmarks.
    pub fn set_gpu_timestamps(&self, enabled: bool) {
        self.timestamps.store(enabled, Ordering::Relaxed);
    }
    /// Whether the device can time frames (see [`Self::set_gpu_timestamps`]).
    pub fn gpu_timestamps_supported(&self) -> bool {
        self.device
            .features()
            .contains(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
    }
    /// Whether frames are currently timed.
    pub fn gpu_timestamps_enabled(&self) -> bool {
        self.timestamps.load(Ordering::Relaxed)
    }
    /// What this device allows for textures of `format`. The adapter's own
    /// answer only holds with `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`.
    pub fn format_features(&self, format: TextureFormat) -> TextureFormatFeatures {
        let features = self.device.features();
        if features.contains(Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES) {
            self.adapter.get_texture_format_features(format)
        } else {
            format.guaranteed_format_features(features)
        }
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
