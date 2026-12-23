//! The engine's shared job pool.
//!
//! ECS systems run on the executor's own worker pool (see
//! [`init_worker_pool`](crate::init_worker_pool)). All other background work
//! the engine does (asset loading, streaming, world generation, meshing,
//! lighting) shares one `quasar-jobs` pool, [`EngineJobs`], instead of each
//! subsystem starting its own threads. Systems borrow from the world inside
//! [`JobPool::scope`](quasar_jobs::JobPool::scope) and get results in spawn
//! order.

use crate::app::{App, Plugin};
use quasar_ecs::prelude::*;
use quasar_jobs::{JobPool, JobPoolConfig};
use std::sync::Arc;

/// The shared background pool (a resource). Clone the `Arc` to hand it to a
/// subsystem.
#[derive(Resource, Clone)]
pub struct EngineJobs(pub Arc<JobPool>);

impl EngineJobs {
    /// A pool with `workers` threads (0: the available parallelism minus
    /// one, at least one).
    pub fn new(workers: usize) -> Self {
        let workers = if workers == 0 {
            std::thread::available_parallelism()
                .map_or(1, |n| n.get().saturating_sub(1))
                .max(1)
        } else {
            workers
        };
        Self(Arc::new(
            JobPool::new(JobPoolConfig::new(workers, 65_536)).expect("engine job pool"),
        ))
    }

    /// A manual pool: jobs run only when a scope or `run_all` drives them on
    /// the calling thread (deterministic tests, single-threaded targets).
    pub fn manual() -> Self {
        Self(Arc::new(JobPool::manual()))
    }
}

impl std::ops::Deref for EngineJobs {
    type Target = JobPool;
    fn deref(&self) -> &JobPool {
        &self.0
    }
}

/// Inserts [`EngineJobs`] (unless the app already has one).
///
#[derive(Clone, Copy, Debug, Default)]
pub struct JobsPlugin {
    /// The threads of the pool.
    pub workers: JobWorkers,
}

/// How many threads [`JobsPlugin`] gives the job pool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JobWorkers {
    /// Splits the cores between the two pools instead of letting each size
    /// itself to all of them: the ECS executor gets the larger half (unless
    /// the game already created it with
    /// [`init_worker_pool`](crate::init_worker_pool)) and the job pool the
    /// rest, so a busy frame runs about one thread per core rather than two.
    #[default]
    Shared,
    /// This many threads.
    Count(usize),
    /// None: see [`EngineJobs::manual`].
    Manual,
}

/// Splits `cores` between the ECS executor and the job pool: the executor
/// gets the larger half, the job pool the rest (each at least one).
pub fn split_workers(cores: usize) -> (usize, usize) {
    let cores = cores.max(1);
    let jobs = (cores / 2).max(1);
    let executor = cores.saturating_sub(jobs).max(1);
    (executor, jobs)
}

/// Job-pool workers for [`JobWorkers::Shared`].
fn shared_job_workers() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let (executor, jobs) = split_workers(cores);
    #[cfg(feature = "multi_threaded")]
    {
        // Size the executor first; if the game already built it, give the
        // job pool whatever it left.
        crate::init_worker_pool(executor);
        if let Some(pool) = quasar_ecs::tasks::ComputeTaskPool::try_get() {
            return cores.saturating_sub(pool.thread_num()).max(1);
        }
    }
    let _ = executor;
    jobs
}

impl Plugin for JobsPlugin {
    fn build(&self, app: &mut App) {
        if app.world().contains_resource::<EngineJobs>() {
            return;
        }
        let jobs = match self.workers {
            JobWorkers::Shared => EngineJobs::new(shared_job_workers()),
            JobWorkers::Count(n) => EngineJobs::new(n),
            JobWorkers::Manual => EngineJobs::manual(),
        };
        app.insert_resource(jobs);
    }
}

#[cfg(test)]
mod tests {
    use super::split_workers;

    #[test]
    fn split_keeps_one_thread_per_core() {
        assert_eq!(split_workers(0), (1, 1));
        assert_eq!(split_workers(1), (1, 1));
        assert_eq!(split_workers(2), (1, 1));
        assert_eq!(split_workers(4), (2, 2));
        assert_eq!(split_workers(8), (4, 4));
        assert_eq!(split_workers(7), (4, 3));
    }
}
