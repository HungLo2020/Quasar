# Graphics profiling

The measurement foundation of issue #18 is implemented by the independently
usable `quasar-profile` crate and the shared GAL/frame measurements exposed by
VulkanicGAL and `quasar-frame`. Live benchmark integration with configured
regression thresholds is available through `BenchmarkSession`, demonstrated by
Nightwatch; see [submission benchmarks](render-submission.md). Profiling does not require a custom
build system or editor.

## Pipeline

1. `quasar-frame::FrameReport` measures CPU prepare, submit, acquire, present and
   poll/wait cost around native operations. It counts requested blocking waits.
2. Enable `gpu.set_gpu_timestamps(true)` for native query-set timing. GPU timing
   is absent when unsupported. Each asynchronous `gpu_timing` handle belongs to
   its originating frame and resolves after native device polling.
3. `FrameSample::from_frame_report` preserves that handle; `FrameProfiler`
   resolves completed handles at summary time. Wait/poll outstanding work before
   final reports and threshold checks. Add renderer draw/upload statistics with
   `with_renderer_stats`.
4. `FrameProfiler` retains a bounded sample window and computes percentiles;
   `BenchmarkSession` adds warmup, metadata, configured thresholds and JSON output.

VulkanicGAL supplies no private SubmitProfile or synthetic resource/validation
counters. Backend-internal measurements unavailable through upstream API remain
unsupplied. Native allocator reports are optional and distinguish allocated from
reserved bytes. `FrameSample` also takes the GPU time of [each step](#gpu-time-of-each-step).

## Integration benchmark

`examples/starfall` is the representative game integration benchmark. It runs
one GAL, one `FrameSurface`, 3D world rendering and a 2D HUD with frame GPU timestamps when enabled:

```sh
cargo run -p starfall -- --benchmark --benchmark-frames 120 \
  --benchmark-file /tmp/starfall-profile.json
```

The artifact includes frame CPU/GPU distributions, draws,
geometry/texture/uniform uploads, host writes, resource creates/destroys,
blocking waits and device-idle waits. The existing composition fixture remains
available for detailed device/backends comparisons:

```sh
cargo run -p quasar-composition -- --frames 200 --benchmark /tmp/composition.json
```

Existing composition benchmark artifacts under
`examples/composition/benchmarks/` remain historical fixtures; run them on the
same device/driver and compare distributions, not absolute numbers across hosts.

## Correctness and regression coverage

- `FrameProfiler`, percentile, ring-window, optional GPU, threshold and JSON tests.
- `quasar-frame::OffscreenTarget` render/readback is exercised by Starfall's
  ignored Vulkan render test (`.png` headless screenshot is also supported).
- Starfall tests assert non-uniform 3D+HUD pixels, >10 draws, exact replay and
  deterministic state hashes.
- The Check workflow runs formatting and the ordinary workspace tests on Linux,
  plus selected compile checks on Windows/macOS. The Full checks workflow runs
  the ignored GPU tests and the native rendering/benchmark matrix on Mesa's
  software Vulkan and GL for every commit on `main` ([checks and
  releases](releasing.md)); they also run locally through
  `tools/full_checks.py` or individual test commands. Software rendering proves
  correctness, not GPU performance.
- `ProfileThresholds::check` remains opt-in. `BenchmarkSession` applies configured
  limits in live Nightwatch runs; native validation verifies a threshold failure
  writes its artifact, releases resources and exits unsuccessfully. Other example
  integrations that use `FrameProfiler` directly still emit measurements without
  applying those limits. The
  stored composition fixture test checks metric shape and statistical
  consistency, not a new run's performance against the historical artifact.
- CI does not claim GPU performance from compile-only runs or compare
  thresholds across different GPUs/drivers.

## Historical sample measurements (before native migration)

Starfall release, RTX 2070/Linux X11, 1280x720, 120 frames:

| Metric | p50 | p95 | p99 |
|---|---:|---:|---:|
| CPU frame | 14.38 ms | 15.90 ms | 16.81 ms |
| GPU frame | 65.5 µs | 68.1 µs | 75.8 µs |
| CPU submit | 91.7 µs | 131.6 µs | 155.5 µs |
| Acquire | 4.4 µs | 6.9 µs | 18.5 µs |
| Present/retire | 14.22 ms | 15.73 ms | 16.67 ms |
| 3D GPU scope | 40.96 µs | — | 45.66 µs |
| HUD GPU scope | 8.58 µs | — | 10.27 µs |
| Draws | 145 | 145 | 145 |
| Host writes | 18,368 B | 18,368 B | 18,368 B |

This Xephyr run was presentation-bound at approximately the 60 Hz display
cadence; CPU submission and GPU work remained sub-millisecond. A native
non-vsync surface can produce much lower CPU-frame numbers. Report both the
submit/GPU distributions and the presentation policy rather than treating the
CPU frame as a GPU benchmark.

Single-host observations. Acquire/present variation reflects swapchain and
compositor behavior, not simulation time.

## Implemented coverage

- Independent profiling crate, no mandatory runner/renderer/GPU ownership.
- CPU frame, GPU frame when supported, scope, upload, resource, draw and
  synchronization measurements.
- Bounded sampling with p50/p95/p99 and machine-readable artifacts.
- Optional threshold checks with explicit violations.
- Correct sample mapping from `FrameReport`; no fake GPU numbers when timestamps
  are unavailable.
- Headless offscreen correctness/readback coverage.
- Representative Starfall integration benchmark plus existing composition
  fixture compatibility.
- Documented hardware limits, unsupported capabilities and non-portable claims.

## Limitations

- GPU timestamps depend on Vulkan/backend support and timestamp validity; no
  steps or samples mean unavailable, not zero GPU cost.
- CPU/GPU event timing is not input-to-photon or display latency.
- No automatic cross-machine threshold calibration; thresholds must be tuned per
  device class and run in a stable performance environment.
- Device memory allocation bytes are not exposed by every backend; the profiler
  reports resource counts and upload bytes rather than fabricating allocation
  byte totals.
- The composition benchmark's historical files are not silently rewritten.

Native frame samples mark backend-private counters unavailable. Their summary
distributions contain zero samples, rather than fake zero-cost measurements.
Configured resource-create/host-write thresholds fail explicitly when those
measurements are unavailable; draw/upload and CPU/GPU frame thresholds remain
available through renderer statistics and native timing.

## GPU time

GPU timing is opt-in: `Gpu::set_gpu_timestamps(true)` enables per-frame
timestamp queries (when `Gpu::gpu_timestamps_supported`), after which
`FrameReport::gpu_frame_nanos` is filled for surface frames and for
headless `OffscreenTarget::render` benchmarks alike. `OffscreenTarget`
reuses one readback buffer across frames and copies rows whole.

## GPU time of each step

With GPU timing on, a frame also tells how long each of its steps took:
shadows, solid things, bloom. In a game that Quasar draws:

```rust
app.world_mut().resource_mut::<RenderRequests>().gpu_times = true;

fn show_times(last: Res<LastFrame>) {
    let Some(steps) = last.compose.gpu_steps.as_ref().and_then(|s| s.get()) else {
        return; // off, not supported, or the GPU is not done yet
    };
    for step in steps {
        println!("{}: {:.2} ms", step.name, step.nanos as f64 / 1e6);
    }
}
```

The times arrive when the GPU is done, often some frames later. Keep the
`gpu_steps` of a few frames and read them then, or give them to a
`FrameProfiler`, which does so: set `FrameSample::gpu_steps`, and
`ProfileSummary::gpu_steps` has the p50, p95 and p99 of each step.
`voxel-blocks --benchmark` writes them to its file.

| Step | What it is |
|---|---|
| `shadows` | meshes into the shadow maps |
| `solid: objects`, `after solid: ambient occlusion`, ... | what one [part](render-graph.md#standard-renderer) draws in one `Step`, a game's own parts included |
| `post: bloom`, `post: colors`, `post: smooth edges` | the `Look` of the scene |
| `post: NAME` | a pass of a shader pack or another `DataPipeline` |
| `surroundings`, `bounced light`, `reflections`, `screen reflections` | [realistic light](realistic-lighting.md) |
| the name of a `RenderFeature` | everything a feature of the game's own `Composer` draws |

Only steps that did something are listed, and steps of the same name are added
up. `reflections` are sent to the GPU ahead of the rest of the frame, so the
frame's own time doesn't include them.

**Splitting a step.** A feature or a part can end steps of its own through
`ctx.steps`: `end_in(&mut encoder, "name")` after each group of passes. It then
does so for all of its work.

**Without the composer.** `GpuSteps` in `quasar-frame` times any list of command
buffers: `begin`, then `start` and `end` around each step, then `finish`.

While timing is off, or on a GPU that can't time, nothing is recorded or
allocated for it, and `gpu_steps` is `None`. While it is on, each step adds one
timestamp. A GPU can work on two steps at once, so read the times as where the
time goes, not as exact costs.
