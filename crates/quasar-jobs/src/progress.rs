//! How far along a job is, and stretches that must not be cancelled halfway.
//!
//! A running job writes its progress to a few shared numbers through its
//! [`JobContext`]; whoever holds the [`JobHandle`] reads them when it draws.
//! Nothing is queued, so reporting often costs next to nothing.

use crate::{JobContext, JobHandle, JobId, JobStatus};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Relaxed, Release, SeqCst},
};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What [`JobProgress::done`] and [`JobProgress::total`] count.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProgressUnit {
    #[default]
    Items,
    Bytes,
}

/// How far along a job was when this was read ([`JobHandle::progress`]).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct JobProgress {
    /// What the job is doing, for people: "Copying files".
    pub message: String,
    pub done: u64,
    /// `None` when nobody knows how much there is to do.
    pub total: Option<u64>,
    pub unit: ProgressUnit,
}

impl JobProgress {
    /// Between 0 and 1, or `None` when the total is unknown.
    pub fn fraction(&self) -> Option<f32> {
        match self.total? {
            0 => Some(1.0),
            total => Some((self.done as f64 / total as f64).min(1.0) as f32),
        }
    }
}

/// What a [`JobHandle::on_update`] function is told.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobUpdate {
    pub id: JobId,
    pub status: JobStatus,
    /// `None` until the job reports something.
    pub progress: Option<JobProgress>,
}

struct Step {
    message: String,
    total: Option<u64>,
    unit: ProgressUnit,
}

struct Watcher {
    every: Duration,
    called: Instant,
    call: Box<dyn Fn(&JobUpdate) + Send>,
}

/// What a job, its handle and the pool share.
pub(crate) struct Control {
    id: JobId,
    cancel: AtomicBool,
    /// What everybody sees. Says finished once the result can be taken.
    status: AtomicU8,
    /// How the job ended, known a moment earlier: changes with the pool locked.
    outcome: AtomicU8,
    /// Uncancellable stretches the job is in.
    protected: AtomicUsize,
    /// The job has been in such a stretch.
    was_protected: AtomicBool,
    /// The job has been told that it is cancelled.
    told: AtomicBool,
    done: AtomicU64,
    step: Mutex<Option<Step>>,
    watched: AtomicBool,
    watcher: Mutex<Option<Watcher>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Control {
    #[cfg(feature = "diagnostics")]
    pub fn id(&self) -> JobId {
        self.id
    }

    pub fn new(id: JobId) -> Self {
        Self {
            id,
            cancel: AtomicBool::new(false),
            status: AtomicU8::new(JobStatus::Queued.as_u8()),
            outcome: AtomicU8::new(JobStatus::Queued.as_u8()),
            protected: AtomicUsize::new(0),
            was_protected: AtomicBool::new(false),
            told: AtomicBool::new(false),
            done: AtomicU64::new(0),
            step: Mutex::new(None),
            watched: AtomicBool::new(false),
            watcher: Mutex::new(None),
        }
    }

    pub fn status(&self) -> JobStatus {
        JobStatus::from_u8(self.status.load(SeqCst))
    }
    pub fn set_status(&self, status: JobStatus) {
        self.status.store(status.as_u8(), SeqCst);
    }
    /// How the job ended, or `Queued` while it has not. Read and set it with
    /// the pool locked.
    pub fn outcome(&self) -> JobStatus {
        JobStatus::from_u8(self.outcome.load(Relaxed))
    }
    pub fn set_outcome(&self, status: JobStatus) {
        self.outcome.store(status.as_u8(), Relaxed);
    }
    pub fn request_cancel(&self) {
        self.cancel.store(true, Release);
    }
    /// Somebody asked for the job to stop, whether or not it can now.
    pub fn cancel_requested(&self) -> bool {
        self.cancel.load(Acquire)
    }
    /// What the job itself sees.
    fn told_to_stop(&self) -> bool {
        let stop = self.cancel_requested() && self.protected.load(Acquire) == 0;
        if stop {
            self.told.store(true, Relaxed);
        }
        stop
    }
    /// Whether a job that has returned counts as cancelled. One that kept
    /// going through an uncancellable stretch and never heard of it does not.
    pub fn ended_cancelled(&self) -> bool {
        self.cancel_requested() && (!self.was_protected.load(Acquire) || self.told.load(Acquire))
    }

    fn progress(&self) -> Option<JobProgress> {
        let step = lock(&self.step);
        step.as_ref().map(|step| JobProgress {
            message: step.message.clone(),
            done: self.done.load(Relaxed),
            total: step.total,
            unit: step.unit,
        })
    }

    fn is_watched(&self) -> bool {
        self.watched.load(SeqCst)
    }

    /// Tells the watcher, if `now` or if it was not told lately. Must not be
    /// called with the pool locked.
    pub fn tell(&self, now: bool) {
        if !self.is_watched() {
            return;
        }
        let mut slot = lock(&self.watcher);
        let Some(watcher) = slot.as_mut() else {
            return;
        };
        if !now && watcher.called.elapsed() < watcher.every {
            return;
        }
        watcher.called = Instant::now();
        // Read while holding the lock, so that updates arrive in order.
        let update = JobUpdate {
            id: self.id,
            status: self.status(),
            progress: self.progress(),
        };
        if catch_unwind(AssertUnwindSafe(|| (watcher.call)(&update))).is_err() {
            *slot = None;
            self.watched.store(false, Release);
        }
    }

    fn watch(&self, every: Duration, call: Box<dyn Fn(&JobUpdate) + Send>) {
        *lock(&self.watcher) = Some(Watcher {
            every,
            called: Instant::now(),
            call,
        });
        // A job that ends from here on tells the watcher; one that already
        // has is caught by the call below.
        self.watched.store(true, SeqCst);
        self.tell(true);
    }

    fn begin(&self, message: String, total: Option<u64>, unit: ProgressUnit) {
        let mut step = lock(&self.step);
        *step = Some(Step {
            message,
            total,
            unit,
        });
        self.done.store(0, Relaxed);
        drop(step);
        self.tell(true);
    }
}

impl fmt::Debug for Control {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Control")
            .field("status", &self.status())
            .field("cancel", &self.cancel_requested())
            .field("progress", &self.progress())
            .finish()
    }
}

/// Reporting progress.
impl JobContext {
    /// Cooperative cancellation flag. Blocking tasks should poll this or split
    /// work into smaller jobs. Always `false` inside
    /// [`Self::uncancellable`].
    pub fn is_cancelled(&self) -> bool {
        self.control.told_to_stop()
    }

    /// Starts a step nobody knows the size of. [`Self::advance`] may still
    /// count what is done.
    pub fn step(&self, message: impl Into<String>) {
        self.control
            .begin(message.into(), None, ProgressUnit::Items);
    }

    /// Starts a step of `total` items or bytes, with nothing done yet.
    pub fn step_of(&self, message: impl Into<String>, total: u64, unit: ProgressUnit) {
        self.control.begin(message.into(), Some(total), unit);
    }

    /// Counts `amount` more as done. Cheap enough to call for every item, and
    /// from several threads.
    pub fn advance(&self, amount: u64) {
        self.control.done.fetch_add(amount, Relaxed);
        self.control.tell(false);
    }

    /// Changes the step's message and keeps its numbers, for example to name
    /// the file being copied.
    pub fn describe(&self, message: impl Into<String>) {
        let message = message.into();
        let mut step = lock(&self.control.step);
        match step.as_mut() {
            Some(step) => step.message = message,
            None => {
                *step = Some(Step {
                    message,
                    total: None,
                    unit: ProgressUnit::Items,
                });
            }
        }
        drop(step);
        self.control.tell(false);
    }

    /// Runs `work`, which must not stop halfway, such as swapping an old
    /// installation for a new one. A cancel that arrives meanwhile waits: the
    /// job sees it at its next check after `work`, and if it finishes without
    /// another check it counts as completed.
    pub fn uncancellable<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Leave<'a>(&'a Control);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                self.0.protected.fetch_sub(1, AcqRel);
                self.0.tell(true);
            }
        }
        self.control.was_protected.store(true, Release);
        self.control.protected.fetch_add(1, AcqRel);
        let _leave = Leave(&self.control);
        self.control.tell(true);
        work()
    }
}

/// Following progress.
impl<T> JobHandle<T> {
    /// How far along the job is, or `None` if it has not reported anything.
    /// Read it whenever you draw; the last report stays after the job ends.
    pub fn progress(&self) -> Option<JobProgress> {
        self.control.progress()
    }

    /// Whether [`Self::cancel`] would stop the job soon: it is not finished
    /// and not in an uncancellable stretch.
    pub fn can_cancel(&self) -> bool {
        !self.status().is_finished() && self.control.protected.load(Acquire) == 0
    }

    /// Calls `call` now, when a step begins, when the job ends, and for
    /// progress in between at most once per `every`. Meant for waking a
    /// window that sleeps, or printing progress. There is one such function
    /// per job; a new one replaces it.
    ///
    /// It runs on whichever thread caused the update and holds the job up, so
    /// it should return quickly. It must not call `cancel` or `on_update` of
    /// this job. The handle may be dropped; the calls go on.
    pub fn on_update(&self, every: Duration, call: impl Fn(&JobUpdate) + Send + 'static) {
        self.control.watch(every, Box::new(call));
    }
}
