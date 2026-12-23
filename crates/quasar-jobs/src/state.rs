#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, Field, Level};

use crate::{
    JobContext, JobError, JobErrorKind, JobId, JobMetrics, JobPoolConfig, JobPriority, JobStatus,
    progress::Control,
};
use std::{
    any::Any,
    cell::Cell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex, MutexGuard, mpsc::SyncSender},
    thread,
};

pub(crate) type ErasedOutcome = Result<Box<dyn Any + Send>, JobError>;
/// How a job ended, as sent to its handle.
pub(crate) type Ending = (JobStatus, ErasedOutcome);
pub(crate) type Task = Box<dyn FnOnce(&JobContext) -> ErasedOutcome + Send>;

pub(crate) struct Inner {
    pub(crate) id: u64,
    pub(crate) config: JobPoolConfig,
    pub(crate) state: Mutex<State>,
    pub(crate) wake: Condvar,
    #[cfg(feature = "diagnostics")]
    pub(crate) diagnostics: Option<Diagnostics>,
}
impl Inner {
    /// Whether the calling thread is a worker of this pool or runs one of its
    /// jobs, and so must not block on the pool.
    pub(crate) fn in_own_job(&self) -> bool {
        CURRENT_POOL.get() == Some(self.id)
    }
    /// Runs a job's closure on this thread, as a part of this pool. A panic is
    /// caught.
    pub(crate) fn run<R>(&self, task: impl FnOnce() -> R) -> thread::Result<R> {
        let outer = CURRENT_POOL.replace(Some(self.id));
        let result = catch_unwind(AssertUnwindSafe(task));
        CURRENT_POOL.set(outer);
        result
    }
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Unlocks the pool, then settles the jobs that ended. Everything that
    /// may run code of the pool's user (dropping a closure or a result, a
    /// watcher, a diagnostics sink) happens here, where it may use the pool.
    pub(crate) fn unlock(&self, mut state: MutexGuard<'_, State>) {
        let ended = std::mem::take(&mut state.ended);
        drop(state);
        for job in ended {
            // The closure goes before the result is sent: a scope returns when
            // it has the results, and closures borrow from its caller.
            drop(job.task);
            // The result goes before the status, so that a job that says it is
            // finished has a result to take.
            let unwanted = job.completion.send((job.status, job.outcome));
            job.control.set_status(job.status);
            drop(unwanted);
            job.control.tell(true);
            #[cfg(feature = "diagnostics")]
            self.report(
                "finished",
                [
                    Field::new("job", job.control.id().0),
                    Field::new("status", format!("{:?}", job.status)),
                    Field::new("queued", job.queued),
                ],
            );
        }
    }
    /// Sends an event. A sink that panics must not keep a job from being
    /// waited for, so the panic stops here.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn report<const N: usize>(&self, name: &'static str, fields: [Field; N]) {
        if let Some(diagnostics) = &self.diagnostics {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                diagnostics.event_with(Level::Debug, "quasar.jobs", name, fields);
            }));
        }
    }
    pub(crate) fn begin_shutdown(&self, cancel_queued: bool) {
        let mut state = self.lock();
        state.shutdown = true;
        if cancel_queued {
            state.cancel_queued(JobError::shutdown);
        }
        self.unlock(state);
        self.wake.notify_all();
    }
    pub(crate) fn cancel(&self, id: JobId) {
        let mut state = self.lock();
        let queued = if let Some(job) = state.jobs.get(&id) {
            job.control.request_cancel();
            job.status == JobStatus::Queued
        } else {
            false
        };
        if queued {
            state.finish(id, Err(JobError::cancelled()), JobStatus::Cancelled);
        }
        self.unlock(state);
        self.wake.notify_all();
    }
    pub(crate) fn cancel_all(&self) {
        let mut state = self.lock();
        state.cancel_queued(JobError::cancelled);
        for job in state.jobs.values() {
            if job.status == JobStatus::Running {
                job.control.request_cancel();
            }
        }
        self.unlock(state);
        self.wake.notify_all();
    }
    pub(crate) fn take_ready(&self, wait: bool) -> Option<(JobId, Task, Arc<Control>)> {
        let mut state = self.lock();
        loop {
            while let Some((_, id)) = state.ready.pop_first() {
                if let Some((task, control)) = state.start(id) {
                    self.unlock(state);
                    control.tell(true);
                    return Some((id, task, control));
                }
            }
            if state.shutdown && state.jobs.is_empty() {
                self.unlock(state);
                return None;
            }
            if state.shutdown && state.running == 0 {
                // No worker can make progress on an orphaned dependency graph.
                state.cancel_queued(JobError::shutdown);
                continue;
            }
            if !wait {
                self.unlock(state);
                return None;
            }
            if !state.ended.is_empty() {
                self.unlock(state);
                state = self.lock();
                continue;
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
    /// Runs the job on this thread if it is still queued.
    pub(crate) fn run_queued(&self, id: JobId) {
        let mut state = self.lock();
        let Some(job) = state.jobs.get(&id) else {
            return;
        };
        let entry = (Reverse(job.priority), id);
        if state.ready.remove(&entry)
            && let Some((task, control)) = state.start(id)
        {
            self.unlock(state);
            control.tell(true);
            self.execute(id, task, control);
        }
    }
    pub(crate) fn execute(&self, id: JobId, task: Task, control: Arc<Control>) {
        let context = JobContext {
            id,
            control: Arc::clone(&control),
        };
        let result = self.run(|| task(&context));
        let (outcome, status) = match result {
            Ok(outcome) => {
                if control.ended_cancelled() {
                    (Err(JobError::cancelled()), JobStatus::Cancelled)
                } else if outcome.is_ok() {
                    (outcome, JobStatus::Completed)
                } else {
                    (outcome, JobStatus::Failed)
                }
            }
            Err(payload) => (Err(JobError::panic(payload)), JobStatus::Failed),
        };
        let mut state = self.lock();
        state.finish(id, outcome, status);
        self.unlock(state);
        self.wake.notify_all();
    }
}

pub(crate) fn worker_loop(inner: Arc<Inner>) {
    CURRENT_POOL.set(Some(inner.id));
    while let Some((id, task, control)) = inner.take_ready(true) {
        inner.execute(id, task, control);
    }
}

thread_local! {
    /// The pool this thread works for: always on its workers, elsewhere while a
    /// job runs in place.
    static CURRENT_POOL: Cell<Option<u64>> = const { Cell::new(None) };
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) shutdown: bool,
    pub(crate) next_id: u64,
    /// Ordered, so that shutting down goes through them in the same order
    /// every time.
    pub(crate) jobs: BTreeMap<JobId, Job>,
    /// Jobs that can run, the next one first: ids count up in submission order.
    pub(crate) ready: BTreeSet<(Reverse<JobPriority>, JobId)>,
    pub(crate) running: usize,
    pub(crate) submitted: u64,
    pub(crate) completed: u64,
    pub(crate) failed: u64,
    pub(crate) cancelled: u64,
    pub(crate) panicked: u64,
    pub(crate) peak_outstanding: usize,
    /// Jobs that ended but are not settled yet ([`Inner::unlock`]).
    ended: Vec<Ended>,
}
impl State {
    pub(crate) fn metrics(&self, config: JobPoolConfig) -> JobMetrics {
        JobMetrics {
            workers: config.workers,
            max_outstanding: config.max_outstanding,
            outstanding: self.jobs.len(),
            queued: self.jobs.len().saturating_sub(self.running),
            running: self.running,
            submitted: self.submitted,
            completed: self.completed,
            failed: self.failed,
            cancelled: self.cancelled,
            panicked: self.panicked,
            peak_outstanding: self.peak_outstanding,
        }
    }
    /// Marks a queued job as running and hands out its closure.
    pub(crate) fn start(&mut self, id: JobId) -> Option<(Task, Arc<Control>)> {
        let job = self.jobs.get_mut(&id)?;
        let task = job.task.take()?;
        job.status = JobStatus::Running;
        job.control.set_status(JobStatus::Running);
        self.running += 1;
        Some((task, Arc::clone(&job.control)))
    }
    /// Cancels every queued job, in the order they were submitted.
    pub(crate) fn cancel_queued(&mut self, error: fn() -> JobError) {
        let queued: Vec<JobId> = self
            .jobs
            .iter_mut()
            .filter(|(_, job)| job.status == JobStatus::Queued)
            .map(|(id, job)| {
                // They are queued as well, so each gets this error itself.
                job.dependents.clear();
                *id
            })
            .collect();
        for id in queued {
            self.finish(id, Err(error()), JobStatus::Cancelled);
        }
    }
    /// Takes a job out of the pool. [`Inner::unlock`] does the rest.
    pub(crate) fn finish(&mut self, id: JobId, outcome: ErasedOutcome, status: JobStatus) {
        let mut queue = VecDeque::from([(id, outcome, status)]);
        while let Some((id, outcome, status)) = queue.pop_front() {
            let Some(job) = self.jobs.remove(&id) else {
                continue;
            };
            if job.status == JobStatus::Running {
                self.running = self.running.saturating_sub(1);
            }
            job.control.set_outcome(status);
            match status {
                JobStatus::Completed => self.completed = self.completed.saturating_add(1),
                JobStatus::Failed => {
                    self.failed = self.failed.saturating_add(1);
                    if outcome
                        .as_ref()
                        .err()
                        .is_some_and(|error| error.kind() == JobErrorKind::Panicked)
                    {
                        self.panicked = self.panicked.saturating_add(1);
                    }
                }
                JobStatus::Cancelled => self.cancelled = self.cancelled.saturating_add(1),
                JobStatus::Queued | JobStatus::Running => {}
            }
            self.ended.push(Ended {
                task: job.task,
                completion: job.completion,
                outcome,
                status,
                control: job.control,
                #[cfg(feature = "diagnostics")]
                queued: self.jobs.len(),
            });
            for dependent in job.dependents {
                let Some(child) = self.jobs.get_mut(&dependent) else {
                    continue;
                };
                if child.status != JobStatus::Queued {
                    continue;
                }
                if status == JobStatus::Completed {
                    if child.deps == 0 {
                        continue;
                    }
                    child.deps -= 1;
                    if child.deps == 0 {
                        if child.control.cancel_requested() {
                            queue.push_back((
                                dependent,
                                Err(JobError::cancelled()),
                                JobStatus::Cancelled,
                            ));
                        } else {
                            self.ready.insert((Reverse(child.priority), dependent));
                        }
                    }
                } else {
                    queue.push_back((
                        dependent,
                        Err(JobError::dependency_failed(id)),
                        JobStatus::Failed,
                    ));
                }
            }
        }
    }
}

pub(crate) struct Job {
    pub(crate) deps: usize,
    pub(crate) dependents: Vec<JobId>,
    pub(crate) priority: JobPriority,
    pub(crate) status: JobStatus,
    pub(crate) control: Arc<Control>,
    pub(crate) task: Option<Task>,
    pub(crate) completion: SyncSender<Ending>,
}

/// A job that has ended, with what is left to do about it.
struct Ended {
    /// Still here if the job never ran.
    task: Option<Task>,
    completion: SyncSender<Ending>,
    outcome: ErasedOutcome,
    status: JobStatus,
    control: Arc<Control>,
    #[cfg(feature = "diagnostics")]
    queued: usize,
}
