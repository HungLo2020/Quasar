use crate::JobId;
use std::{any::Any, error::Error, fmt};

/// Broad failure category for a job or submission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobErrorKind {
    QueueFull,
    Shutdown,
    UnknownDependency,
    DependencyFailed,
    Cancelled,
    Panicked,
    Task,
    InvalidConfig,
    NestedBlocking,
    Internal,
}

/// Failure returned by submission, execution or a dependency.
///
/// Task errors keep their original error as [`Error::source`] when possible.
pub struct JobError {
    kind: JobErrorKind,
    message: String,
    source: Option<Box<dyn Error + Send + Sync>>,
}
impl JobError {
    pub fn new(kind: JobErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            source: None,
        }
    }
    pub fn kind(&self) -> JobErrorKind {
        self.kind
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn cancelled() -> Self {
        Self::new(JobErrorKind::Cancelled, "job was cancelled")
    }
    pub fn shutdown() -> Self {
        Self::new(JobErrorKind::Shutdown, "job pool has shut down")
    }
    pub fn queue_full(max: usize) -> Self {
        Self::new(
            JobErrorKind::QueueFull,
            format!("job queue is full (max outstanding {max})"),
        )
    }
    pub fn dependency_failed(id: JobId) -> Self {
        Self::new(
            JobErrorKind::DependencyFailed,
            format!("dependency {} did not complete successfully", id.0),
        )
    }
    pub fn unknown_dependency(id: JobId) -> Self {
        Self::new(
            JobErrorKind::UnknownDependency,
            format!("dependency {} is not owned by this pool", id.0),
        )
    }
    pub fn invalid_config(message: impl Into<String>) -> Self {
        Self::new(JobErrorKind::InvalidConfig, message)
    }
    pub fn nested_blocking(message: impl Into<String>) -> Self {
        Self::new(JobErrorKind::NestedBlocking, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(JobErrorKind::Internal, message)
    }
    pub(crate) fn task<E: Error + Send + Sync + 'static>(error: E) -> Self {
        Self {
            kind: JobErrorKind::Task,
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
    pub(crate) fn panic(payload: Box<dyn Any + Send>) -> Self {
        let message = if let Some(message) = payload.downcast_ref::<&str>() {
            (*message).to_owned()
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.clone()
        } else {
            "task panicked with a non-string payload".to_owned()
        };
        Self::new(JobErrorKind::Panicked, format!("job panicked: {message}"))
    }
}
impl fmt::Debug for JobError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JobError")
            .field("kind", &self.kind)
            .field("message", &self.message)
            .field("source", &self.source.as_ref().map(ToString::to_string))
            .finish()
    }
}
impl fmt::Display for JobError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}
impl Error for JobError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|error| error as &(dyn Error + 'static))
    }
}
