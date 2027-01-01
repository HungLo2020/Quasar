#![doc = include_str!("../README.md")]
mod background;
mod ended;
mod ending;
mod error;
mod handle;
mod parallel;
mod pool;
mod progress;
mod scope;
mod state;

pub use background::lower_this_thread;
pub use error::{JobError, JobErrorKind};
pub use handle::{JobDependency, JobHandle};
pub use parallel::parallel;
pub use pool::{JobMetrics, JobPool, JobPoolConfig};
pub use progress::{JobProgress, JobUpdate, ProgressUnit};
pub use scope::Scope;

use progress::Control;
use std::sync::Arc;

/// Stable identifier for a submitted job.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct JobId(u64);
impl JobId {
    pub fn value(self) -> u64 {
        self.0
    }
}

/// Higher priorities are dequeued first; equal priorities retain submission order.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct JobPriority(i32);
impl JobPriority {
    pub const LOW: Self = Self(-100);
    pub const NORMAL: Self = Self(0);
    pub const HIGH: Self = Self(100);
    pub fn new(value: i32) -> Self {
        Self(value)
    }
    pub fn value(self) -> i32 {
        self.0
    }
}

/// Lifecycle state of one job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}
impl JobStatus {
    fn as_u8(self) -> u8 {
        match self {
            Self::Queued => 0,
            Self::Running => 1,
            Self::Completed => 2,
            Self::Failed => 3,
            Self::Cancelled => 4,
        }
    }
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Running,
            2 => Self::Completed,
            3 => Self::Failed,
            4 => Self::Cancelled,
            _ => Self::Queued,
        }
    }
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Context available to a running task.
#[derive(Clone, Debug)]
pub struct JobContext {
    id: JobId,
    control: Arc<Control>,
}
impl JobContext {
    pub fn id(&self) -> JobId {
        self.id
    }
    pub fn check_cancelled(&self) -> Result<(), JobError> {
        if self.is_cancelled() {
            Err(JobError::cancelled())
        } else {
            Ok(())
        }
    }
}
