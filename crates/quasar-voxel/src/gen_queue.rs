//! Background chunk generation on `quasar-jobs` (feature `jobs`).
//!
//! [`Volume::ensure_chunks_parallel`] blocks until every chunk is built,
//! which stalls a game's frame while a large view streams in (a 24-chunk
//! column takes several milliseconds). A [`GenerationQueue`] starts the same
//! jobs and hands back finished chunks without blocking, so a game can
//! insert them over later frames.
use crate::chunk::Chunk;
use crate::layout::ChunkLayout;
use crate::volume::Volume;
use quasar_jobs::{JobError, JobHandle, JobPool, JobPriority};
use quasar_math::IVec3;
use std::collections::BTreeMap;

type Key = (i32, i32, i32);

fn key(c: IVec3) -> Key {
    (c.x, c.y, c.z)
}

/// Chunks being generated in the background from a volume's source.
///
/// Results come back in coordinate order, so a game that inserts them in
/// that order stays deterministic for a given set of finished jobs.
pub struct GenerationQueue<L: ChunkLayout> {
    pending: BTreeMap<Key, JobHandle<Chunk<L>>>,
}

impl<L: ChunkLayout> Default for GenerationQueue<L> {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
        }
    }
}

impl<L: ChunkLayout> std::fmt::Debug for GenerationQueue<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationQueue")
            .field("pending", &self.pending.len())
            .finish()
    }
}

impl<L: ChunkLayout> GenerationQueue<L> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts generating `coord` from `volume`'s source (higher `priority`
    /// runs first). Does nothing when the chunk is loaded or already
    /// pending; returns whether a job started.
    pub fn request(
        &mut self,
        pool: &JobPool,
        volume: &Volume<L>,
        coord: IVec3,
        priority: i32,
    ) -> Result<bool, JobError> {
        if volume.contains(coord) || self.pending.contains_key(&key(coord)) {
            return Ok(false);
        }
        let schema = volume.schema().clone();
        let source = volume.source().cloned();
        let handle = pool.spawn_with_priority(JobPriority::new(priority), move |ctx| {
            ctx.check_cancelled()?;
            let mut chunk = Chunk::<L>::new(&schema);
            if let Some(source) = source {
                source.generate(&schema, coord, 0, &mut chunk);
            }
            chunk.clear_edited();
            Ok::<_, JobError>(chunk)
        })?;
        self.pending.insert(key(coord), handle);
        Ok(true)
    }

    /// Whether `coord` is being generated.
    pub fn is_pending(&self, coord: IVec3) -> bool {
        self.pending.contains_key(&key(coord))
    }

    /// Jobs not yet taken.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Finished chunks in coordinate order, without blocking. Failed or
    /// cancelled jobs are dropped (request the chunk again to retry).
    pub fn poll(&mut self) -> Vec<(IVec3, Chunk<L>)> {
        let mut done = Vec::new();
        self.pending
            .retain(|&(x, y, z), handle| match handle.try_take() {
                Some(Ok(chunk)) => {
                    done.push((IVec3::new(x, y, z), chunk));
                    false
                }
                Some(Err(_)) => false,
                None => true,
            });
        done
    }

    /// Blocks until every pending chunk is built; returns them in
    /// coordinate order.
    pub fn wait_all(&mut self) -> Result<Vec<(IVec3, Chunk<L>)>, JobError> {
        let mut done = Vec::with_capacity(self.pending.len());
        for ((x, y, z), handle) in std::mem::take(&mut self.pending) {
            done.push((IVec3::new(x, y, z), handle.wait()?));
        }
        Ok(done)
    }

    /// Cancels the job for `coord` (for example it left the view before it
    /// finished). Returns whether one was pending.
    pub fn cancel(&mut self, coord: IVec3) -> bool {
        self.pending
            .remove(&key(coord))
            .inspect(|h| h.cancel())
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{ChannelId, Schema};
    use crate::layout::Cube16;
    use crate::storage::StorageKind;
    use crate::volume::VoxelSource;
    use quasar_jobs::JobPoolConfig;
    use std::sync::Arc;

    struct Floor(ChannelId<u16>);
    impl VoxelSource<Cube16> for Floor {
        fn generate(&self, _: &Schema, coord: IVec3, _: u32, chunk: &mut Chunk<Cube16>) {
            if coord.y < 0 {
                chunk.fill(self.0, 1);
            }
        }
    }

    #[test]
    fn background_chunks_match_blocking_generation() {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        let volume = Volume::<Cube16>::new(schema).with_source(Arc::new(Floor(block)));
        let pool = JobPool::new(JobPoolConfig::new(2, 64)).unwrap();
        let mut queue = GenerationQueue::new();
        let coords = [
            IVec3::new(0, -1, 0),
            IVec3::new(0, 0, 0),
            IVec3::new(1, -1, 0),
        ];
        for (i, c) in coords.iter().enumerate() {
            assert!(queue.request(&pool, &volume, *c, i as i32).unwrap());
            assert!(!queue.request(&pool, &volume, *c, 0).unwrap());
        }
        assert!(queue.cancel(IVec3::new(1, -1, 0)));
        assert_eq!(queue.pending(), 2);
        let mut done = queue.poll();
        done.extend(queue.wait_all().unwrap());
        done.sort_by_key(|(c, _)| key(*c));
        assert_eq!(done.len(), 2);
        for (c, chunk) in &done {
            let expected = volume.generate(*c, 0);
            assert_eq!(
                chunk.storage(block).uniform(),
                expected.storage(block).uniform()
            );
        }
        assert_eq!(queue.pending(), 0);
    }
}
