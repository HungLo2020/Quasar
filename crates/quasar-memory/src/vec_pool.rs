//! Reusable `Vec` scratch buffers.
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex};

/// Counts from a [`VecPool`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VecPoolStats {
    /// Takes served from a pooled buffer.
    pub reused: u64,
    /// Takes that had to create a new buffer.
    pub created: u64,
    /// Buffers dropped instead of pooled (over `max_capacity` or a full
    /// pool).
    pub discarded: u64,
    /// Buffers waiting in the pool.
    pub idle: usize,
}

struct Inner<T> {
    idle: Vec<Vec<T>>,
    stats: VecPoolStats,
}

/// A thread-safe pool of empty `Vec<T>`s with their capacity kept. A
/// [`PooledVec`] goes back (cleared) when dropped. Buffers that grew past
/// `max_capacity` are dropped instead, so a spike does not pin memory.
///
/// ```
/// use quasar_memory::VecPool;
/// let pool = VecPool::<u32>::new(8, 1 << 16);
/// {
///     let mut visible = pool.take();
///     visible.extend([1, 2, 3]);
/// } // back in the pool, cleared
/// let again = pool.take();
/// assert!(again.is_empty() && again.capacity() >= 3);
/// assert_eq!(pool.stats().reused, 1);
/// ```
pub struct VecPool<T> {
    inner: Arc<Mutex<Inner<T>>>,
    max_idle: usize,
    max_capacity: usize,
}

impl<T> Clone for VecPool<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            max_idle: self.max_idle,
            max_capacity: self.max_capacity,
        }
    }
}

impl<T> VecPool<T> {
    /// Keeps at most `max_idle` buffers, each of at most `max_capacity`
    /// elements.
    pub fn new(max_idle: usize, max_capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                idle: Vec::new(),
                stats: VecPoolStats::default(),
            })),
            max_idle,
            max_capacity,
        }
    }

    /// An empty buffer, reused when one is idle.
    pub fn take(&self) -> PooledVec<T> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let vec = match inner.idle.pop() {
            Some(v) => {
                inner.stats.reused += 1;
                v
            }
            None => {
                inner.stats.created += 1;
                Vec::new()
            }
        };
        PooledVec {
            vec,
            pool: self.clone(),
        }
    }

    fn give(&self, mut vec: Vec<T>) {
        vec.clear();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if vec.capacity() > self.max_capacity || inner.idle.len() >= self.max_idle {
            inner.stats.discarded += 1;
            return;
        }
        inner.idle.push(vec);
    }

    pub fn stats(&self) -> VecPoolStats {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        VecPoolStats {
            idle: inner.idle.len(),
            ..inner.stats
        }
    }

    /// Drops every idle buffer.
    pub fn trim(&self) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .idle
            .clear();
    }
}

/// A `Vec<T>` on loan from a [`VecPool`]; dereferences to the `Vec`.
pub struct PooledVec<T> {
    vec: Vec<T>,
    pool: VecPool<T>,
}

impl<T> PooledVec<T> {
    /// Keeps the buffer instead of returning it to the pool.
    pub fn into_inner(mut self) -> Vec<T> {
        std::mem::take(&mut self.vec)
    }
}

impl<T> Deref for PooledVec<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.vec
    }
}

impl<T> DerefMut for PooledVec<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.vec
    }
}

impl<T> Drop for PooledVec<T> {
    fn drop(&mut self) {
        let vec = std::mem::take(&mut self.vec);
        if vec.capacity() > 0 {
            self.pool.give(vec);
        }
    }
}
