# quasar-profile

Optional bounded graphics measurements and performance-regression summaries. It
does not create a GAL, renderer, window or global profiler.

```rust
use quasar_profile::{FrameProfiler, FrameSample};

let mut profiler = FrameProfiler::new(240);
profiler.record(FrameSample {
    frame: 1,
    cpu_frame_nanos: 2_000_000,
    gpu_frame_nanos: Some(1_500_000),
    ..FrameSample::default()
});
let summary = profiler.summary();
assert_eq!(summary.cpu_frame.p99, 2_000_000);
```

With the default `frame` feature, `FrameSample::from_frame_report` maps
`quasar_frame::FrameReport` CPU measurements and optional frame-correlated native
GPU timing handles. Poll/wait before final summaries to resolve asynchronous GPU
queries. Add renderer draw/upload counters with `with_renderer_stats`.

- `FrameProfiler`: bounded ring, total frame count, min/mean/p50/p95/p99/max.
- `ProfileThresholds`: opt-in p99 limits for CPU/GPU frame, acquire, present
  and draws.
- `ProfileSummary`: machine-readable JSON with the GPU time of
  each step of a frame, by name, where there is one.
- `micro`: CPU microbenchmark gates that tolerate a busy machine.
  `best_batch_micros` keeps the best of several batches, and `MicroGate`
  re-measures passes while a target is missed. It divides timings by the
  slowdown of a fixed reference workload timed in the same pass, so load is
  forgiven but regressions are not.
- **Features:** `json` (default), `frame` (default). The core sample/summary
  types work without either feature.

```sh
cargo test -p quasar-profile
cargo test -p quasar-profile --no-default-features
cargo clippy -p quasar-profile --all-targets -- -D warnings
cargo run --release -p nightwatch -- --autoplay --no-audio --frames 180 \
  --benchmark-file /tmp/nightwatch-profile.json
```

GPU numbers are reported only when the backend provides valid timestamps.
Thresholds and measurements are single-machine observations, not portable
performance guarantees. See [`docs/profiling.md`](../../docs/profiling.md).

## Live benchmark sessions

`BenchmarkSession` adds configurable warmup, bounded sample retention, live
`ProfileThresholds` checks and bounded caller-provided metadata. Empty runs and
missing GPU measurements fail explicit budgets. Optional `config` and
`diagnostics` features provide prefix-based Quasar Config adapters and structured
completion/failure records without installing global state. Session JSON keeps
existing summary keys and adds a `benchmark` context object.

Frame samples tell renderer preparation, visible and culled instances and
instance uploads apart. These fields have defaults, so older artifacts load.

See [submission benchmarks](../../docs/render-submission.md) for configuration,
Nightwatch integration and the generic repeated-command benchmark runner.
