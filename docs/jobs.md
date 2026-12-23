# Background job scheduling

Issue #39 is implemented by the independently importable `quasar-jobs` crate.
It is a bounded, caller-owned executor for CPU/file work. It is not a global
service, async runtime, ECS scheduler, renderer dependency, or replacement for
`quasar-app`.

## Why a small pool instead of Rayon?

Rayon is mature and excellent for data-parallel fork/join work, but this issue
requires properties Rayon does not expose directly:

- a hard bound on outstanding submissions with explicit backpressure;
- per-job cancellation and dependency failure propagation;
- total FIFO ordering within equal priorities;
- deterministic single-thread/manual execution for headless tests;
- shutdown and metrics owned by the caller's pool rather than a global runtime.

The implementation therefore uses `std` threads, `Mutex`/`Condvar`, and
per-job `mpsc` result channels. It has no runtime dependency and no global
singleton. Callers are free to use Rayon inside a `quasar-jobs` task when
data-parallel algorithms are a better fit.

## Architecture

- `JobPool` owns a bounded worker set and a shared scheduler state.
- `State` holds waiting/ready/running jobs, an ordered ready set, counters and
  dependency edges.
- Closures and results are dropped, and watchers and diagnostics sinks called,
  with the pool unlocked, so they may use the pool.
- `JobPriority` is ordered high-to-low; equal priorities use submission sequence.
- `JobHandle<T>` receives one erased typed result, exposes status/cancellation and
  can be used as a `JobDependency`.
- `JobContext` exposes the job id, a cooperative cancellation flag and
  [progress reports](#progress).
- `JobError` preserves task errors as `Error::source` and classifies queue,
  dependency, cancellation, panic and shutdown failures.
- A manual pool uses the same scheduler but executes with `run_next`/`run_all`
  on the caller thread. This is the deterministic test path.

### Dependencies

A dependency token is obtained from a submitted handle. The scheduler keeps a
count of unresolved dependencies; a job becomes ready when all dependencies
complete successfully. Any failed/cancelled dependency marks the dependent as
`DependencyFailed` and propagates to its dependents. When the whole pool is
cancelled or shut down, each queued job gets that error itself instead. Dependency tokens carry the
owning pool identity, so a token from another pool is rejected.

### Progress

A job says what it is doing and how far it is. Whoever holds the handle reads
that when it draws.

```rust
let job = pool.spawn(move |context| {
    context.step("Looking for files");                       // no known total
    let files = find()?;
    context.step_of("Copying", files.len() as u64, ProgressUnit::Items);
    for file in &files {
        context.check_cancelled()?;
        copy(file)?;
        context.advance(1);
    }
    context.uncancellable(|| swap_in_the_new_version())
})?;

let wake = window_wake.clone();
job.on_update(Duration::from_millis(100), move |_| wake.wake());

// Each frame:
if let Some(progress) = job.progress() {
    ui.set_progress(bar, progress.fraction())?;              // None: moves to and fro
    ui.set_text(label, UiText::literal(progress.message))?;
}
ui.set_enabled(cancel_button, job.can_cancel())?;
```

- Reporting writes to a few shared numbers, so it is cheap enough for every item
  and may come from several threads. `describe` changes the message and keeps the
  numbers. Count bytes with `ProgressUnit::Bytes`.
- `on_update` is for a window that sleeps or a command-line program that prints.
  It is told at once when a step begins and when the job ends, and in between at
  most as often as you say. The function holds the job up, so it should be quick.
- `uncancellable` marks work that must not stop halfway, such as swapping an old
  installation for a new one. A cancel that arrives meanwhile waits for the next
  check. A job that finishes without another check has completed, not been
  cancelled.
- A job that reports nothing has no progress (`None`) and works as before.

### Cancellation and shutdown

Queued cancellation is immediate and observable through the handle. Running
cancellation is cooperative: tasks poll `JobContext::is_cancelled` (or use
`check_cancelled`). A running job whose flag was set before completion is
reported as `Cancelled`, even if its closure returned success, unless it went
through an [uncancellable stretch](#progress). Current tasks
cannot be forcibly pre-empted.

`shutdown()` stops new submissions, lets queued/running work finish and joins
workers. A manual pool cancels queued work because no worker exists to run it.
`shutdown_cancelling()` requests cancellation first. `Drop` only signals
cancellation and detaches workers; this avoids a self-join deadlock when a task
holds the last `Arc<JobPool>`. Call `shutdown()` explicitly for deterministic
teardown. A permanently blocked task can still delay that explicit shutdown.

## Memory

Memory use is dominated by the outstanding-job bound. Each outstanding job keeps
one closure, one result slot and dependency metadata; choose `max_outstanding`
from the largest acceptable burst, not from the total lifetime number of jobs.

## One engine pool

ECS systems run on the executor's own worker pool
(`quasar_runtime::init_worker_pool`), because Bevy's parallel executor
schedules onto `bevy_tasks`. All other engine background work (assets,
streaming, generation, meshing, lighting) shares one `quasar-jobs` pool, the
runtime's `EngineJobs` resource (`JobsPlugin`), so subsystems do not start
threads of their own. Systems use it with `jobs.scope(...)` and borrow straight
from resources and queries.

## Read-only game audit

- MissileCommand: gameplay is a 120 Hz pure state update; audio synthesis,
  record/preferences JSON and framebuffer presentation are small and currently
  main-thread. A job pool is not needed for its hot path. If a future wave or
  audio asset becomes expensive, decode/generate it in a task and apply the
  owned result at a tick boundary.
- MicroMages: startup asset decoding (PNG/Ogg/JSON), audio setup and level data
  are plausible CPU/file workloads. They can run in a caller-owned pool while
  the main thread keeps the simulation and VulkanicGAL presenter. No game
  mutation belongs in a worker, and the game remains responsible for applying
  returned assets.
- Neither repository was modified. `quasar-jobs` does not impose a job graph or
  runner on either game.

## Interoperability

- Asset loading: move an `Arc<AssetServer>` clone into a task and return typed
  handles. The asset server remains caller-owned.
- Procgen/nav/physics: return owned results; use `quasar-sim` for deterministic
  tick/replay coordination rather than scheduling simulation state from workers.
- Diagnostics: enable the `diagnostics` feature and pass an explicit
  `Diagnostics` handle to `JobPool::with_diagnostics`.
- No mandatory `quasar-app`, window, ECS, renderer or network dependency.

## Acceptance criteria

- Independently usable in ordinary Cargo builds without Quasar-specific tooling.
- Bounded outstanding work with explicit backpressure and optional blocking wait.
- Configurable worker count, including deterministic manual execution.
- Cancellation of queued jobs and cooperative cancellation of running jobs.
- Panic isolation, task error source preservation and dependency failure
  propagation.
- Graceful and cancelling shutdown paths with no orphaned result handles.
- Priority and FIFO ordering with deterministic manual results.
- Metrics and optional diagnostics.
- No global mandatory thread pool, audio-callback work or async runtime.
- Tests for cancellation, failures, deadlocks/shutdown, dependency order, bounds,
  concurrent submission, threaded dependency chains, nested submission/wait
  rejection, self-join avoidance, stress and property-based ordering.

## Limitations

- Cooperative cancellation cannot stop a task that ignores the flag or blocks
  forever; graceful shutdown then waits indefinitely by design.
- No work stealing, priorities across pools, NUMA/affinity policy or bulk graph
  cycle validation.
- One queue per pool; callers choose worker counts and must avoid accidental
  oversubscription. On `quasar-runtime`, `JobsPlugin::default()` splits the
  cores between the ECS executor and the engine job pool
  (`quasar_runtime::split_workers`), so the two pools together run about one
  thread per core; `JobWorkers::Count(n)` asks for another number.
- Nested blocking submission, same-pool handle waits and worker self-shutdown
  are detected and rejected. A task that blocks on unrelated synchronization
  still requires caller care.
- Not intended for async I/O; use an async runtime for non-blocking network/file
  protocols.
