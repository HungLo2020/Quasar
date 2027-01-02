# Background jobs

Work that takes longer than a frame, such as generating a level or reading a large file,
belongs on another thread. `quasar-jobs` is a pool of threads for this: you submit a
function and collect its result in a later frame. A job can also depend on others, report
its progress and be canceled. In `quasar`, turn on the feature `jobs`.

The systems of a component game already run in parallel. Use jobs for work that lasts
several frames, and [scopes](#splitting-work-within-a-frame) to split one heavy
calculation. For a rare one that takes several milliseconds, `quasar_jobs::parallel` works on
each item of a list on all processors, without a pool.

## In a component game

Component games share one pool, the `EngineJobs` resource. The plugins for scenes, navigation,
tile maps, terrain and saved games add it. To make sure it is there, add `JobsPlugin` yourself:

```rust
use quasar::jobs::JobHandle;
use quasar::runtime::{EngineJobs, JobWorkers, JobsPlugin};

struct Level(Vec<u8>);

#[derive(Resource)]
struct Loading(JobHandle<Level>);

fn start(jobs: Res<EngineJobs>, mut commands: Commands) {
    let job = jobs.spawn(|_| -> Result<Level, std::io::Error> {
        Ok(Level(std::fs::read("assets/level.bin")?))
    });
    match job {
        Ok(job) => commands.insert_resource(Loading(job)),
        Err(error) => eprintln!("level: {error}"),
    }
}

fn finish(loading: Option<Res<Loading>>, mut commands: Commands) {
    let Some(result) = loading.and_then(|loading| loading.0.try_take()) else {
        return;
    };
    commands.remove_resource::<Loading>();
    match result {
        Ok(level) => println!("{} bytes", level.0.len()),
        Err(error) => eprintln!("level: {error}"),
    }
}

app.add_plugins(JobsPlugin { workers: JobWorkers::Shared });
app.add_systems(Startup, start);
app.add_systems(Frame, finish);
```

`Shared`, the default, divides the processor cores between the systems and the jobs.
`Count(4)` starts four threads. With `Manual`, jobs only run when a scope or `run_all` runs
them, which makes tests predictable.

A job can't use the `World`. Give it copies of what it needs, or an `Arc`, and put its
result into the world when it is done. The order in which jobs finish differs from run to
run, so a game that needs [exact replays](simulation.md) should apply results at a fixed
tick and not as soon as they arrive.

## Submitting jobs

The function gets a `JobContext` and returns a `Result` with any error type:

```rust
use quasar_jobs::{JobError, JobPool, JobPoolConfig, JobPriority};

let pool = JobPool::new(JobPoolConfig::new(4, 1024))?;

let map = pool.spawn(|_| Ok::<_, JobError>(vec![0_u8; 1024]))?;
let nearby = pool.spawn_with_priority(JobPriority::HIGH, |_| Ok::<_, JobError>("chunk 0"))?;
let paths = pool.spawn_with_dependencies(&[map.dependency()], |_| Ok::<_, JobError>("paths"))?;

println!("{} {}", nearby.wait()?, paths.wait()?);
```

- `try_take` returns the result once it is there, and never waits. `wait` and
  `wait_timeout` block, so don't call them in a frame. Several threads may wait on one
  handle, but only one of them gets the result.
- Jobs with a higher priority start first. Among equals, the one submitted first does.
- A job starts after all of its dependencies have finished. If one fails or is canceled, it
  fails too. Dependencies only order the jobs; pass data between them through an `Arc`.
- The second number of `JobPoolConfig` is how many unfinished jobs there may be. After
  that, `spawn` returns a `QueueFull` error. `spawn_wait` waits for room instead.
  `EngineJobs` accepts 65,536.
- Jobs that recurse deeply may need more than the 2 MB of stack that a thread has:
  `JobPoolConfig::new(4, 1024).stack_size(16 << 20)`. `.name("import")` is what a debugger
  or profiler calls the threads. To give the pool of a component game such settings, insert
  `EngineJobs(Arc::new(pool))` before you add plugins.
- If a job panics, its handle returns an error and the pool goes on.
- A job must not wait for another job of the same pool. This returns a `NestedBlocking`
  error instead of a deadlock. Use dependencies or a scope.
- Dropping the pool cancels its jobs and doesn't wait for them. Call `shutdown` first if they
  must finish, or `shutdown_cancelling` to cancel them and wait until its threads are gone.
  Finished workers of dropped pools are joined when another pool is created or dropped;
  their thread resources may remain reserved until then. Use explicit shutdown at a
  lifecycle boundary when those resources need to be reclaimed before continuing.

## Long work in the background

A priority only orders the jobs of one pool. A pool that is busy for seconds still takes
processor time from the threads that draw frames, most of all on a computer with few cores.
Give such work a pool of its own whose threads run after all others:

```rust
use quasar_jobs::{JobPool, JobPoolConfig};

let pool = JobPool::new(JobPoolConfig::new(2, 256).name("pipelines").background(true))?;
```

That suits making pipelines ahead of time, baking or compressing. Don't wait for these jobs in
a frame, also not with a scope: they may be slow to finish while the computer is busy. For the
same reason, keep `EngineJobs` a normal pool. In a component game, put the
second pool into a resource of your own. This works on Linux, Windows and macOS; elsewhere the
threads are normal ones.

`with_start` lets each worker run a function of yours before its first job. Use it to lower the
threads by another amount, from 0 to 19, or for a setting that only one system has:

```rust
use quasar_jobs::{JobPool, JobPoolConfig, lower_this_thread};

let config = JobPoolConfig::new(2, 256).name("far-terrain");
let pool = JobPool::with_start(config, |worker| {
    if let Err(error) = lower_this_thread(4) {
        eprintln!("worker {worker} stays a normal thread: {error}");
    }
})?;
```

On Linux the number is the niceness; Windows and macOS only have a few steps and take the nearest.
A thread can't be raised again, so don't call it in a job.

## Splitting work within a frame

`scope` runs several functions on the pool and waits for all of them. They can borrow local
variables, and the results come back in the order you started them:

```rust
fn total(jobs: &quasar::jobs::JobPool, heights: &[f32]) -> f32 {
    let parts = jobs.scope(|scope| {
        for part in heights.chunks(10_000) {
            scope.spawn(move || part.iter().sum::<f32>());
        }
    });
    parts.expect("a part panicked").iter().sum()
}
```

The thread that waits runs jobs too, so scopes also work inside a job and on a pool without
threads. Give each part enough to do, at least some tens of microseconds. Handing out a
smaller one costs more than it saves.

## Progress

A job can say what it is doing and how far it is:

```rust
use quasar_jobs::{JobError, JobPool, ProgressUnit};

fn install(pool: &JobPool, files: Vec<String>) -> Result<(), JobError> {
    let job = pool.spawn(move |context| {
        context.step("Preparing");
        context.step_of("Copying", files.len() as u64, ProgressUnit::Items);
        for file in &files {
            context.check_cancelled()?;
            println!("copying {file}");
            context.advance(1);
        }
        context.uncancellable(|| println!("switching to the new version"));
        Ok::<_, JobError>(())
    })?;

    // Each frame, for a progress bar and a cancel button:
    if let Some(progress) = job.progress() {
        println!("{} {:?}", progress.message, progress.fraction());
    }
    println!("can cancel: {}", job.can_cancel());
    Ok(())
}
```

`fraction` is `None` while the total isn't known. `ProgressUnit::Bytes` is for counting
bytes, and `describe` changes the message and keeps the numbers. Reporting is cheap enough
to do for every item.

A program that sleeps until something happens can use
`job.on_update(Duration::from_millis(100), function)`. The function is called at each new
step, at most that often in between, and at the end. It runs on the job's thread, so keep
it short.

## Canceling

`job.cancel()` removes a job that hasn't started. A running one has to cooperate: call
`context.check_cancelled()?` now and then. Wrap a part that must not stop halfway in
`context.uncancellable(...)`. Dropping a handle doesn't cancel its job.

`pool.shutdown()` waits for all jobs, and `pool.shutdown_cancelling()` cancels them first.

## Tests

`JobPool::manual()` has no threads. `run_next` runs one job on the calling thread and
`run_all` runs all that are ready. `metrics()` counts jobs that are queued, running,
finished and failed. The `diagnostics` feature logs them ([logging](diagnostics.md)).

A successful `spawn` on a manual pool only queues work; it does not start an executor.
When worker creation fails, return the error or choose a deliberately driven fallback.
Do not substitute a manual pool for a background service that only polls results, such
as a file loader or network task. Nor should a frame drain slow or unbounded I/O jobs just
to make that fallback progress. Scoped or bounded deterministic work can use a manual
pool explicitly.
