# quasar-profile

Frame-time statistics for [Quasar](../../README.md). `FrameProfiler` keeps the
last frames and reports the median, 95th and 99th percentile of CPU time, GPU
time, draws and uploads.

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

```toml
quasar-profile = { git = "https://github.com/HungLo2020/Quasar" }
```

`BenchmarkSession` adds warm-up frames and limits that fail a benchmark. The
`micro` module times single functions.

| Feature | Adds |
|---|---|
| `json` (default) | Writing results as JSON |
| `frame` (default) | Samples from the frame reports of `quasar-frame` |
| `config` | Limits from `quasar-config` |
| `diagnostics` | Results as `quasar-diagnostics` events |

In the `quasar` crate, use the `profile` feature.

Guide: [Profiling](../../docs/profiling.md)
