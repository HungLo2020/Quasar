use crate::{
    JobError, JobId, JobStatus,
    ending::{EndingReceiver, Found},
    progress::Control,
    state::Inner,
};
use std::{fmt, sync::Arc, time::Duration};

/// Handle for one submitted job. Dropping the handle does not cancel the job.
pub struct JobHandle<T> {
    pub(crate) inner: Arc<Inner>,
    pub(crate) id: JobId,
    pub(crate) ending: EndingReceiver,
    pub(crate) control: Arc<Control>,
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
        self.take(None)
            .unwrap_or_else(|| Err(JobError::internal("job result has already been taken")))
    }
    /// Waits at most `timeout`, also when other threads wait on the same
    /// handle. `None` means that the job is still running, or that another
    /// call has taken its result: only one gets it.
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
        self.take(Some(timeout))
    }
    /// Non-blocking completion check.
    pub fn try_take(&self) -> Option<Result<T, JobError>> {
        self.take(Some(Duration::ZERO))
    }
    /// `None` when the time is over or the result was taken before.
    fn take(&self, timeout: Option<Duration>) -> Option<Result<T, JobError>> {
        let (status, outcome) = match self.ending.take(timeout) {
            Found::Ending(ending) => ending,
            Found::Pending | Found::Taken => return None,
            Found::Lost => return Some(Err(JobError::internal("job ended without a result"))),
        };
        // The pool sets this only after sending; whoever has the result must
        // not see a job that still runs.
        self.control.set_status(status);
        Some(outcome.and_then(|value| {
            value
                .downcast::<T>()
                .map(|value| *value)
                .map_err(|_| JobError::internal("job result type mismatch"))
        }))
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
