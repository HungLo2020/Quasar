use crate::{
    JobError, JobId, JobStatus,
    progress::Control,
    state::{Ending, Inner},
};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::Duration,
};

/// Handle for one submitted job. Dropping the handle does not cancel the job.
pub struct JobHandle<T> {
    pub(crate) inner: Arc<Inner>,
    pub(crate) id: JobId,
    // Behind a lock so handles are `Sync` (shareable, storable in ECS
    // resources); only one waiter receives at a time anyway.
    pub(crate) receiver: Mutex<Receiver<Ending>>,
    pub(crate) control: Arc<Control>,
    pub(crate) taken: AtomicBool,
    pub(crate) _result: std::marker::PhantomData<fn() -> T>,
}
impl<T> JobHandle<T> {
    pub fn id(&self) -> JobId {
        self.id
    }
    pub fn status(&self) -> JobStatus {
        self.control.status()
    }
    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.control.cancel_requested()
    }
    /// Requests cancellation. Queued jobs are finished immediately; running
    /// jobs observe [`JobContext::is_cancelled`](crate::JobContext::is_cancelled) cooperatively.
    pub fn cancel(&self) {
        self.inner.cancel(self.id);
    }
    /// Dependency token accepted by [`JobPool::spawn_with_dependencies`](crate::JobPool::spawn_with_dependencies).
    pub fn dependency(&self) -> JobDependency {
        JobDependency {
            owner: Arc::clone(&self.inner),
            id: self.id,
            control: Arc::clone(&self.control),
        }
    }
}
impl<T: Send + 'static> JobHandle<T> {
    /// Waits for completion and returns the value or failure.
    ///
    /// A job cannot block on another job of its own pool; it receives
    /// [`JobErrorKind::NestedBlocking`](crate::JobErrorKind::NestedBlocking) after trying an already completed
    /// result. Use another pool or return the handle to the caller.
    pub fn wait(&self) -> Result<T, JobError> {
        if self.inner.in_own_job() {
            if let Some(result) = self.try_take() {
                return result;
            }
            return Err(JobError::nested_blocking(
                "a job cannot block waiting for another job in its own pool",
            ));
        }
        self.receive()
    }
    /// Blocks until the result is there, whichever thread this is.
    pub(crate) fn receive(&self) -> Result<T, JobError> {
        if self.taken.load(Ordering::Acquire) {
            return Err(JobError::internal("job result has already been taken"));
        }
        let ending = self
            .receiver
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .recv()
            .map_err(|_| JobError::internal("job completion channel disconnected"))?;
        self.take(ending)
    }
    /// Waits at most `timeout`. `None` means the job is still running.
    /// A job of the same pool receives an immediate `NestedBlocking` error
    /// rather than blocking.
    pub fn wait_timeout(&self, timeout: Duration) -> Option<Result<T, JobError>> {
        if self.inner.in_own_job() {
            return Some(self.try_take().unwrap_or_else(|| {
                Err(JobError::nested_blocking(
                    "a job cannot block waiting for another job in its own pool",
                ))
            }));
        }
        if self.taken.load(Ordering::Acquire) {
            return None;
        }
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match receiver.recv_timeout(timeout) {
            Ok(ending) => Some(self.take(ending)),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Err(JobError::internal(
                "job completion channel disconnected",
            ))),
        }
    }
    fn take(&self, (status, outcome): Ending) -> Result<T, JobError> {
        self.taken.store(true, Ordering::Release);
        // The pool sets this only after sending; whoever has the result must
        // not see a job that still runs.
        self.control.set_status(status);
        outcome?
            .downcast::<T>()
            .map(|value| *value)
            .map_err(|_| JobError::internal("job result type mismatch"))
    }
    /// Non-blocking completion check.
    pub fn try_take(&self) -> Option<Result<T, JobError>> {
        if self.taken.load(Ordering::Acquire) {
            return None;
        }
        // Another thread is waiting on this handle: it will take the result.
        let Ok(receiver) = self.receiver.try_lock() else {
            return None;
        };
        match receiver.try_recv() {
            Ok(ending) => Some(self.take(ending)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(JobError::internal(
                "job completion channel disconnected",
            ))),
        }
    }
}
impl<T> fmt::Debug for JobHandle<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JobHandle")
            .field("id", &self.id)
            .field("status", &self.status())
            .finish()
    }
}

/// A dependency on another job. Obtain one from [`JobHandle::dependency`].
#[derive(Clone)]
pub struct JobDependency {
    pub(crate) owner: Arc<Inner>,
    pub(crate) id: JobId,
    pub(crate) control: Arc<Control>,
}
impl fmt::Debug for JobDependency {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JobDependency")
            .field("id", &self.id)
            .field("status", &self.status())
            .finish()
    }
}
impl JobDependency {
    pub fn id(&self) -> JobId {
        self.id
    }
    pub fn status(&self) -> JobStatus {
        self.control.status()
    }
}
impl<T> From<&JobHandle<T>> for JobDependency {
    fn from(handle: &JobHandle<T>) -> Self {
        handle.dependency()
    }
}
