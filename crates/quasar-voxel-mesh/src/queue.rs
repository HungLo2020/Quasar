//! Revision-aware background extraction on `quasar-jobs`.
use quasar_jobs::{JobError, JobHandle, JobPool, JobPriority};
use std::collections::BTreeMap;

/// A finished job: its key, its revision, and what it made or why it failed
/// (its work panicked).
pub type Remeshed<K, T> = (K, u64, Result<T, JobError>);

/// Tracks extraction jobs per key (usually a chunk coordinate). A newer
/// request for a key replaces the older one, whose result is dropped. Results
/// come back in key order, so consumers stay deterministic regardless of
/// scheduling.
pub struct RemeshQueue<K: Ord + Copy, T: Send + 'static> {
    pending: BTreeMap<K, (u64, JobHandle<T>)>,
}

impl<K: Ord + Copy, T: Send + 'static> Default for RemeshQueue<K, T> {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Copy, T: Send + 'static> RemeshQueue<K, T> {
    pub fn new() -> Self {
        Self::default()
    }
    /// Requests extraction of `key` at `revision`; a pending older job for
    /// the key is cancelled. Returns `false`, and does nothing, while a job for
    /// the same revision is pending.
    pub fn request(
        &mut self,
        pool: &JobPool,
        key: K,
        revision: u64,
        priority: i32,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<bool, JobError> {
        if self.pending.get(&key).is_some_and(|(r, _)| *r == revision) {
            return Ok(false);
        }
        if let Some((_, old)) = self.pending.remove(&key) {
            old.cancel();
        }
        let handle = pool.spawn_with_priority(JobPriority::new(priority), move |ctx| {
            ctx.check_cancelled()?;
            Ok::<T, JobError>(work())
        })?;
        self.pending.insert(key, (revision, handle));
        Ok(true)
    }
    /// Finished jobs in key order.
    pub fn poll(&mut self) -> Vec<Remeshed<K, T>> {
        let mut done = Vec::new();
        self.pending.retain(|key, (revision, handle)| {
            let Some(result) = handle.try_take() else {
                return true;
            };
            done.push((*key, *revision, result));
            false
        });
        done
    }
    /// Blocks until every pending job finishes.
    pub fn wait_all(&mut self) -> Vec<Remeshed<K, T>> {
        std::mem::take(&mut self.pending)
            .into_iter()
            .map(|(key, (revision, handle))| (key, revision, handle.wait()))
            .collect()
    }
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
    /// Forgets a key (e.g. its chunk was unloaded) and cancels its job.
    pub fn forget(&mut self, key: K) {
        if let Some((_, handle)) = self.pending.remove(&key) {
            handle.cancel();
        }
    }
}
