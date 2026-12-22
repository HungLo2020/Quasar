# quasar-frame

Optional setup, presentation, frame timing and explicit GPU readback helpers
using native wgpu types imported through VulkanicGAL. `Gpu` owns public native
`instance`, `adapter`, `device` and `queue` fields. `Gpu::headless()` uses upstream
adapter selection and `WGPU_BACKEND`/`WGPU_ADAPTER_NAME`; `Gpu::request` accepts a
caller-created native instance and optional compatible surface. `Gpu::from_parts`
adopts an existing native instance, adapter, device and queue, preserving any
features requested by the application. Default setup requests only optional
features beyond ordinary device functionality: timestamps, indirect draws and
the pipeline cache, where the device has them. No global device
lock exists. Multiple devices/instances can coexist.

`gpu.load_pipeline_cache(directory)` gives the device's pipeline cache with the
pipelines an earlier run left there, and `gpu.save_pipeline_cache(&cache,
directory)` keeps them for the next, so the driver compiles each shader once per
machine. Only Vulkan has one (`None` elsewhere). A damaged file, or one from
another driver, is ignored. Use a directory in the user's own cache folder.

`split_combined_samplers(&words, place)` rewrites SPIR-V from GLSL so that each
`sampler2D` is a texture and a sampler, which wgpu needs. The texture keeps its
binding number and `place` says where the sampler goes.

`RenderTarget` contains native color/depth views, format and dimensions. Both
renderers accept the same target and device. Prepare native command buffers,
order them with application-created buffers, and submit with `gpu.queue.submit`.
`record_and_submit` is optional convenience; encoding can also be fully manual.
`bind_entries([(0, buffer.as_entire_binding()), (2, view)])` builds
bind group entries from `(binding, resource)` pairs.

`FrameSurface::for_window(Arc<Window>, width, height)` returns `(Gpu, FrameSurface)`.
`for_window_with_descriptor` additionally accepts native instance options.
`set_vsync(&gpu, false)` switches to `AutoNoVsync` presentation (benchmarks) and
reconfigures. The owned window stays alive through surface recreation. `render` acquires,
prepares and presents; `acquire`/`present` exposes each step. Drop an unpresented
`SurfaceFrame` to abandon it. Resize/reconfiguration rejects a still-acquired
frame. Zero size and timeout/occlusion defer presentation; outdated/lost surfaces
recover on a later frame. Suboptimal images are presented before reconfiguration.

`CompletionPolicy::Poll` submits without waiting for GPU completion.
`CompletionPolicy::Wait` waits for the specific submitted work, with a 30 second
timeout. The native queue and reference-counted resources govern lifetime.
`finish` waits for outstanding work; dropping owners releases their references.
Native command buffers are single-use and are not cloned or reused.

`OffscreenTarget::new` owns an RGBA8 color texture and a Depth32Float attachment.
`render` invokes the same renderer APIs and returns real GPU pixels. `read_rgba`
handles 256-byte copy-row alignment and BGRA conversion, bounds readback to
256 MiB, and waits explicitly. Live presentation never reads pixels back.

`FrameReport` separates CPU preparation, submit, acquire, present and poll/wait
costs. `blocking_waits` counts actual requested waits, not poll calls. GPU queries
are opt-in with `gpu.set_gpu_timestamps(true)` and require upstream timestamp
features. The `gpu_timing` handle stays associated with its frame and resolves
when the native device is polled; synchronous reports also expose
`gpu_frame_nanos`. `quasar-profile` resolves asynchronous handles when computing
summaries. The interval covers the submitted command buffers, including explicit
staging copies; implicit `Queue::write_*` transfers precede it and are excluded.
`GpuSteps` times the steps within a frame, by name ([guide](../../docs/profiling.md#gpu-time-of-each-step)).
Unsupported timings remain absent. Backend-private validation and
allocator counters are not invented; native allocator reports are optional.
