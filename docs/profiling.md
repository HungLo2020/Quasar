# Profiling

Quasar measures how long each frame takes on the CPU and the GPU, and how much
of that each step costs, such as shadows or bloom. You can print the numbers in
your game, collect percentiles over many frames, and fail a test when the game
gets too slow.

To time and log your own code, see [Diagnostics](diagnostics.md). For memory, see [Memory](memory.md).

Always profile with `--release`. A debug build can be many times slower, and in
different places.

## What a frame spends its time on

Turn on GPU times and read them from `LastFrame`:

```rust
use quasar::render_graph::runtime::{LastFrame, RenderRequests};

fn measure(mut requests: ResMut<RenderRequests>) {
    requests.gpu_times = true;
}

fn show_times(last: Res<LastFrame>) {
    println!("CPU: {:.2} ms", last.report.cpu_frame_nanos as f64 / 1e6);
    let Some(steps) = last.compose.gpu_steps.as_ref().and_then(|s| s.get()) else {
        return; // Not supported, or the GPU isn't done yet.
    };
    for step in steps {
        println!("{}: {:.2} ms", step.name, step.nanos as f64 / 1e6);
    }
}

app.add_systems(Startup, measure).add_systems(Frame, show_times);
```

With vertical sync on, the CPU time includes waiting for the display.
[Turn it off](render-graph.md#vertical-sync-and-frame-latency) while you measure.

GPU times often arrive a few frames late. If the numbers are missing, keep a
clone of `gpu_steps` and ask again later, or use a
[`FrameProfiler`](#collecting-many-frames), which does this for you.

Only steps that did something are listed:

| Step | What it measures |
|---|---|
| `shadows` | Drawing meshes into shadow maps. Missing when nothing moved and all maps were [kept](rendering-3d.md#shadows) |
| `solid: objects`, `after solid: ambient occlusion`, ... | One [part of the renderer](render-graph.md) in one step, including your own parts |
| `post: bloom`, `post: colors`, `post: smooth edges` | The scene's [`Look`](rendering-3d.md) |
| `post: fit to the window` | [`EdgeSmoothing::Temporal` and `RenderScale`](rendering-3d.md#smooth-edges) |
| `post: NAME` | A pass of a shader pack |
| `surroundings`, `bounced light`, `reflections`, `screen reflections` | [Realistic lighting](realistic-lighting.md) |
| Any other name | A feature you added to the composer |

`reflections` runs ahead of the frame and isn't part of the frame's total. A GPU can
work on two steps at once, so use the numbers to compare steps, not as
exact costs.

### Times of single passes

A feature of yours is one step. To see which of its passes is slow, end a step after each:

<!-- sample: use quasar::frame::{GraphicsResult, RenderTarget}; use quasar::render_graph::{FeatureStats, FrameRecorder, RenderFeature}; use quasar::render_graph::passes::GamePasses; use quasar::render_voxel::{VoxelGeometryPass, VoxelRenderer}; -->
```rust
struct World {
    voxels: VoxelRenderer,
    terrain: VoxelGeometryPass,
    water: VoxelGeometryPass,
    effects: GamePasses,
}

impl RenderFeature for World {
    fn name(&self) -> &str {
        "world"
    }
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        for pass in [&self.terrain, &self.water] {
            self.voxels.encode_pass(frame.gpu, frame.encoder(), pass)?;
            frame.end_step(&pass.label);
        }
        // One step for each of its passes, such as `effects: blur`.
        let (gpu, steps, size) = (frame.gpu, frame.steps, frame.info().size());
        self.effects.record_steps(gpu, frame.encoder(), size, &[], &[], steps)?;
        Ok(FeatureStats::default())
    }
}
```

`end_step` also works after draws into `frame.pass()` or `frame.pass_into(...)`. While the GPU
isn't timed it does nothing, and features go on sharing passes, so you can leave the calls in.
Steps of the same name are added up, and a frame can have 511.

Parts of the standard renderer and features with `prepare` have an encoder of their own. There,
call `ctx.steps.end_in(&mut encoder, "name")` between two passes.

The same steps can also show [what they drew](render-graph.md#finding-the-step-that-draws-it-wrong).

`gpu_times` also works on a [submit thread](render-graph.md#rendering-on-another-thread).
Without components, call `set_gpu_timestamps` on any clone of its `Gpu`.

## Collecting many frames

Averages hide stutters. `FrameProfiler` keeps the last frames and reports the
median, 95th and 99th percentile:

```rust
use quasar::profile::{FrameProfiler, FrameSample};
use quasar::render_graph::runtime::LastFrame;

#[derive(Resource)]
struct Profile(FrameProfiler);

fn collect(last: Res<LastFrame>, mut profile: ResMut<Profile>) {
    let mut sample = FrameSample::from_frame_report(last.frame, &last.report);
    sample.gpu_steps = last.compose.gpu_steps.clone();
    profile.0.record(sample);

    if profile.0.total_frames() == 600 {
        let summary = profile.0.summary();
        println!("99% of frames took under {:.2} ms", summary.cpu_frame.p99 as f64 / 1e6);
        let _ = profile.0.write_json("profile.json");
    }
}

app.insert_resource(Profile(FrameProfiler::new(600))).add_systems(Frame, collect);
```

The summary has separate numbers for CPU and GPU time, waiting for the display,
draws and uploaded bytes, and the time of each GPU step by name.

## Benchmarks with limits

`BenchmarkSession` ignores the first frames, collects the rest and compares
them with limits. Use it in a benchmark mode of your game that plays a fixed
scene:

<!-- sample: use quasar_profile::FrameSample; let frames: Vec<FrameSample> = vec![]; -->
```rust
use quasar::profile::{BenchmarkConfig, BenchmarkSession, ProfileThresholds};

let mut session = BenchmarkSession::new(BenchmarkConfig {
    warmup_frames: 30,
    sample_capacity: 600,
    thresholds: ProfileThresholds {
        max_cpu_frame_p99_nanos: Some(8_000_000),
        max_draws_p99: Some(2_000),
        ..ProfileThresholds::default()
    },
})?;
for frame in frames {
    session.record(frame);
}
session.write_json("benchmark.json")?;
session.check()?;
```

`check` returns an error when a limit is exceeded, and also when nothing was
measured. A GPU limit needs a GPU time for every frame, so it fails on hardware
without GPU timers. Draw counts come from your own numbers through
`FrameSample::with_renderer_stats`. Time limits only make sense on the machine
they were set on.

Voxel Blocks has such a mode:

```sh
cargo run --release -p voxel-blocks -- --benchmark --benchmark-frames 240 \
  --benchmark-file voxel-blocks.json
```

## Timing one function

`quasar::profile::micro` helps to test that a function stays fast on a machine
that is also doing other work. `best_batch_micros` runs a closure in batches and
keeps the fastest, and `MicroGate` measures again before it reports a missed
target.

## Without the standard renderer

If you draw through [`quasar-frame`](render-3d-library.md) yourself, call
`gpu.set_gpu_timestamps(true)`. Every `FrameReport` then has the GPU time of its
frame. To time single steps, use `GpuSteps`: call `begin`, then `start` and
`end` around each step, and `finish`.
