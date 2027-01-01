#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, Field};

use crate::{
    JobContext, JobDependency, JobError, JobHandle, JobId, JobPriority, JobStatus,
    background::{BACKGROUND, lower_this_thread},
    ended, ending,
    progress::Control,
    state::{Inner, Job, State, Task, worker_loop},
};
use std::{
    any::Any,
    cmp::Reverse,
    error::Error,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};

/// What each worker calls first, with its number.
type Start = Arc<dyn Fn(usize) + Send + Sync>;

static NEXT_POOL_ID: AtomicU64 = AtomicU64::new(1);

/// Snapshot of pool counters. `queued` includes dependency-waiting jobs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct JobMetrics {
    pub workers: usize,
    pub max_outstanding: usize,
    pub outstanding: usize,
    pub queued: usize,
    pub running: usize,
    pub submitted: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub panicked: u64,
    pub peak_outstanding: usize,
}

/// Pool configuration. `workers == 0` creates a deterministic manual pool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JobPoolConfig {
    pub workers: usize,
    pub max_outstanding: usize,
    /// Bytes of stack for each worker, for jobs that recurse deeply. `None`
    /// is Rust's standard, 2 MB.
    pub stack_size: Option<usize>,
    /// What debuggers and profilers call the workers, followed by a number.
    /// Linux shows the first 15 letters.
    pub name: &'static str,
    /// Whether the operating system runs the workers after the other threads
    /// of the game, for long work that only gets the time that frames leave
    /// over. Don't wait for such jobs in a frame, also not with a
    /// [`scope`](JobPool::scope). Where it can't be done, they are normal
    /// threads. For another amount, see [`JobPool::with_start`].
    pub background: bool,
}
impl JobPoolConfig {
    pub fn new(workers: usize, max_outstanding: usize) -> Self {
        Self {
            workers,
            max_outstanding,
            stack_size: None,
            name: "quasar-jobs",
            background: false,
        }
    }
    /// Sets [`stack_size`](Self::stack_size).
    pub fn stack_size(mut self, bytes: usize) -> Self {
        self.stack_size = Some(bytes);
        self
    }
    /// Sets [`name`](Self::name).
    pub fn name(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }
    /// Sets [`background`](Self::background).
    pub fn background(mut self, background: bool) -> Self {
        self.background = background;
        self
    }
    pub fn manual() -> Self {
        Self::new(0, 1024)
    }
}
impl Default for JobPoolConfig {
    fn default() -> Self {
        let workers = thread::available_parallelism().map_or(1, |value| value.get());
        Self::new(workers, 1024)
    }
}

/// Owns a bounded worker set. Create one per subsystem/world; no pool is global.
pub struct JobPool {
    pub(crate) inner: Arc<Inner>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}
impl JobPool {
    /// Starts a threaded pool. With `workers == 0`, jobs are executed only by
    /// [`Self::run_next`]/[`Self::run_all`] on the caller thread.
    pub fn new(config: JobPoolConfig) -> Result<Self, JobError> {
        Self::start(config, None, None)
    }
    /// Like [`Self::new`], and each new worker calls `start` once before its
    /// first job, with its number from 0. That is the place for
    /// [`lower_this_thread`], or for what only your operating system has. A
    /// [`background`](JobPoolConfig::background) pool is lowered before that.
    ///
    /// The pool doesn't wait for it. If it panics, the worker goes on with its
    /// jobs. A pool without workers never calls it, and neither does a thread
    /// that helps in a [`scope`](Self::scope).
    ///
    /// ```
    /// use quasar_jobs::{JobPool, JobPoolConfig, lower_this_thread};
    ///
    /// let config = JobPoolConfig::new(2, 64).name("far-terrain");
    /// let pool = JobPool::with_start(config, |worker| {
    ///     if let Err(error) = lower_this_thread(12) {
    ///         eprintln!("worker {worker} stays a normal thread: {error}");
    ///     }
    /// })?;
    /// # Ok::<(), quasar_jobs::JobError>(())
    /// ```
    pub fn with_start(
        config: JobPoolConfig,
        start: impl Fn(usize) + Send + Sync + 'static,
    ) -> Result<Self, JobError> {
        Self::start(config, None, Some(Arc::new(start)))
    }
    /// Deterministic single-threaded pool for headless tests and diagnostics.
    pub fn manual() -> Self {
        Self::new(JobPoolConfig::manual()).expect("manual job pool config is valid")
    }
    #[cfg(feature = "diagnostics")]
    pub fn with_diagnostics(
        config: JobPoolConfig,
        diagnostics: Diagnostics,
    ) -> Result<Self, JobError> {
        Self::start(config, Some(diagnostics), None)
    }
    fn start(
        config: JobPoolConfig,
        #[cfg(feature = "diagnostics")] diagnostics: Option<Diagnostics>,
        #[cfg(not(feature = "diagnostics"))] _diagnostics: Option<()>,
        start: Option<Start>,
    ) -> Result<Self, JobError> {
        if config.max_outstanding == 0 {
            return Err(JobError::invalid_config(
                "max_outstanding must be greater than zero",
            ));
        }
        let inner = Arc::new(Inner {
            id: NEXT_POOL_ID.fetch_add(1, Ordering::Relaxed),
            config,
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            #[cfg(feature = "diagnostics")]
            diagnostics,
        });
        ended::leave(Vec::new());
        let mut workers = Vec::with_capacity(config.workers);
        for index in 0..config.workers {
            let worker_inner = Arc::clone(&inner);
            let mut builder = thread::Builder::new().name(format!("{}-{index}", config.name));
            if let Some(bytes) = config.stack_size {
                builder = builder.stack_size(bytes);
            }
            let start = start.clone();
            let run = move || {
                if config.background {
                    // Where it can't be done, it is a normal thread.
                    let _ = lower_this_thread(BACKGROUND);
                }
                if let Some(start) = start {
                    // Without this worker, jobs could wait forever.
                    let _ = catch_unwind(AssertUnwindSafe(|| start(index)));
                }
                worker_loop(worker_inner);
            };
            match builder.spawn(run) {
                Ok(worker) => workers.push(worker),
                Err(error) => {
                    inner.begin_shutdown(false);
                    for worker in workers {
                        let _ = worker.join();
                    }
                    return Err(JobError::internal(format!(
                        "failed to spawn job worker: {error}"
                    )));
                }
            }
        }
        Ok(Self {
            inner,
            workers: Mutex::new(workers),
        })
    }
    pub fn is_manual(&self) -> bool {
        self.inner.config.workers == 0
    }
    pub fn worker_count(&self) -> usize {
        self.inner.config.workers
    }
    pub fn max_outstanding(&self) -> usize {
        self.inner.config.max_outstanding
    }
    pub fn metrics(&self) -> JobMetrics {
        let state = self.inner.lock();
        state.metrics(self.inner.config)
    }
    /// Submits a job without blocking. Returns [`JobErrorKind::QueueFull`](crate::JobErrorKind::QueueFull) when
    /// the configured outstanding limit is reached.
    pub fn spawn<T, E, F>(&self, task: F) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        E: Error + Send + Sync + 'static,
        F: FnOnce(&JobContext) -> Result<T, E> + Send + 'static,
    {
        self.submit(JobPriority::NORMAL, &[], task, false)
    }
    /// Submits with a priority; higher values run first.
    pub fn spawn_with_priority<T, E, F>(
        &self,
        priority: JobPriority,
        task: F,
    ) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        E: Error + Send + Sync + 'static,
        F: FnOnce(&JobContext) -> Result<T, E> + Send + 'static,
    {
        self.submit(priority, &[], task, false)
    }
    /// Submits behind dependencies. A failed/cancelled dependency fails the job;
    /// a completed dependency is treated as satisfied.
    pub fn spawn_with_dependencies<T, E, F>(
        &self,
        dependencies: &[JobDependency],
        task: F,
    ) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        E: Error + Send + Sync + 'static,
        F: FnOnce(&JobContext) -> Result<T, E> + Send + 'static,
    {
        self.submit(JobPriority::NORMAL, dependencies, task, false)
    }
    /// Like [`Self::spawn`], but waits for outstanding capacity instead of
    /// returning [`JobErrorKind::QueueFull`](crate::JobErrorKind::QueueFull).
    ///
    /// If a job of this same pool calls this while the pool is full, it
    /// returns [`JobErrorKind::NestedBlocking`](crate::JobErrorKind::NestedBlocking) rather than blocking the
    /// thread that may have to run the work it waits for.
    pub fn spawn_wait<T, E, F>(&self, task: F) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        E: Error + Send + Sync + 'static,
        F: FnOnce(&JobContext) -> Result<T, E> + Send + 'static,
    {
        self.submit(JobPriority::NORMAL, &[], task, true)
    }
    fn submit<T, E, F>(
        &self,
        priority: JobPriority,
        dependencies: &[JobDependency],
        task: F,
        wait: bool,
    ) -> Result<JobHandle<T>, JobError>
    where
        T: Send + 'static,
        E: Error + Send + Sync + 'static,
        F: FnOnce(&JobContext) -> Result<T, E> + Send + 'static,
    {
        let (sender, ending) = ending::pair();
        let wrapped: Task = Box::new(move |context| {
            task(context)
                .map(|value| Box::new(value) as Box<dyn Any + Send>)
                .map_err(JobError::task)
        });

        let mut state = self.inner.lock();
        loop {
            if state.shutdown {
                return Err(JobError::shutdown());
            }
            if state.jobs.len() < self.inner.config.max_outstanding {
                break;
            }
            if self.inner.in_own_job() {
                return Err(JobError::nested_blocking(
                    "a job cannot block waiting for capacity in its own pool",
                ));
            }
            if !wait || self.is_manual() {
                return Err(JobError::queue_full(self.inner.config.max_outstanding));
            }
            state = self
                .inner
                .wake
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }

        let mut blocking = Vec::with_capacity(dependencies.len());
        for dependency in dependencies {
            if !Arc::ptr_eq(&dependency.owner, &self.inner) {
                return Err(JobError::unknown_dependency(dependency.id));
            }
            match dependency.control.outcome() {
                JobStatus::Completed => {}
                JobStatus::Failed | JobStatus::Cancelled => {
                    return Err(JobError::dependency_failed(dependency.id));
                }
                JobStatus::Queued | JobStatus::Running => {
                    if !state.jobs.contains_key(&dependency.id) {
                        return Err(JobError::unknown_dependency(dependency.id));
                    }
                    blocking.push(dependency.id);
                }
            }
        }

        let id = JobId(state.next_id);
        state.next_id = state
            .next_id
            .checked_add(1)
            .ok_or_else(|| JobError::internal("job id space exhausted"))?;
        let control = Arc::new(Control::new(id));
        let job = Job {
            deps: blocking.len(),
            dependents: Vec::new(),
            priority,
            status: JobStatus::Queued,
            control: Arc::clone(&control),
            task: Some(wrapped),
            completion: sender,
        };
        state.jobs.insert(id, job);
        for dependency in blocking {
            if let Some(job) = state.jobs.get_mut(&dependency) {
                job.dependents.push(id);
            }
        }
        if state.jobs.get(&id).is_some_and(|job| job.deps == 0) {
            state.ready.insert((Reverse(priority), id));
        }
        state.submitted = state.submitted.saturating_add(1);
        state.peak_outstanding = state.peak_outstanding.max(state.jobs.len());
        #[cfg(feature = "diagnostics")]
        let queued = state.jobs.len().saturating_sub(state.running);
        drop(state);
        self.inner.wake.notify_all();
        #[cfg(feature = "diagnostics")]
        self.inner.report(
            "submitted",
            [
                Field::new("job", id.0),
                Field::new("priority", i64::from(priority.0)),
                Field::new("queued", queued),
            ],
        );
        Ok(JobHandle {
            inner: Arc::clone(&self.inner),
            id,
            ending,
            control,
            _result: std::marker::PhantomData,
        })
    }
    /// Executes one ready job on the caller thread. Returns `None` when no job
    /// is ready or the pool has no runnable work. Intended for manual pools.
    pub fn run_next(&self) -> Option<JobId> {
        let (id, task, control) = self.inner.take_ready(false)?;
        self.inner.execute(id, task, control);
        Some(id)
    }
    /// Drains all currently-ready manual work, including jobs spawned by tasks.
    pub fn run_all(&self) -> usize {
        let mut executed = 0;
        while self.run_next().is_some() {
            executed += 1;
        }
        executed
    }
    /// Requests cancellation of queued and running jobs.
    pub fn cancel_all(&self) {
        self.inner.cancel_all();
    }
    /// Stops accepting work and waits for queued/running jobs to finish.
    /// Manual pools cancel queued work because no worker can execute it.
    /// A job of this pool receives `NestedBlocking` instead of joining itself.
    pub fn shutdown(&self) -> Result<(), JobError> {
        if self.inner.in_own_job() {
            return Err(JobError::nested_blocking(
                "a job cannot shut down the pool it runs in",
            ));
        }
        let manual = self.is_manual();
        self.inner.begin_shutdown(manual);
        let workers = {
            let mut workers = self
                .workers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *workers)
        };
        let mut worker_panicked = false;
        for worker in workers {
            if worker.join().is_err() {
                worker_panicked = true;
            }
        }
        if worker_panicked {
            Err(JobError::internal("a job worker panicked"))
        } else {
            Ok(())
        }
    }
    /// Cancels outstanding work and then shuts down.
    pub fn shutdown_cancelling(&self) -> Result<(), JobError> {
        self.cancel_all();
        self.shutdown()
    }
}
impl Drop for JobPool {
    fn drop(&mut self) {
        // Never join here: a task may hold the last Arc<JobPool>, making Drop run
        // on one of this pool's own workers. Signal cancellation safely and let
        // workers exit; explicit shutdown() remains the deterministic teardown.
        self.inner.begin_shutdown(true);
        let workers = self.workers.get_mut();
        ended::leave(std::mem::take(
            workers.unwrap_or_else(std::sync::PoisonError::into_inner),
        ));
    }
}
