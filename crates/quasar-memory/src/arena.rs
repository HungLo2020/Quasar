//! Epoch arenas: values that live until the next reset.
use std::fmt;
use std::marker::PhantomData;

/// A value in an [`Arena`], valid until the arena's next reset.
pub struct ArenaIndex<T> {
    index: u32,
    epoch: u32,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for ArenaIndex<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for ArenaIndex<T> {}
impl<T> PartialEq for ArenaIndex<T> {
    fn eq(&self, other: &Self) -> bool {
        (self.index, self.epoch) == (other.index, other.epoch)
    }
}
impl<T> Eq for ArenaIndex<T> {}
impl<T> fmt::Debug for ArenaIndex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ArenaIndex({}@{})", self.index, self.epoch)
    }
}

/// A typed arena: [`Arena::alloc`] appends, [`Arena::reset`] drops every
/// value at once and invalidates every index, keeping the storage for the
/// next frame. Indices from an earlier epoch resolve to `None`.
///
/// ```
/// use quasar_memory::Arena;
/// let mut frame = Arena::new();
/// let a = frame.alloc("particle");
/// assert_eq!(frame.get(a), Some(&"particle"));
/// frame.reset();
/// assert_eq!(frame.get(a), None);
/// ```
pub struct Arena<T> {
    values: Vec<T>,
    epoch: u32,
    peak: usize,
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Arena<T> {
    pub fn new() -> Self {
        Self {
            values: Vec::new(),
            epoch: 0,
            peak: 0,
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            values: Vec::with_capacity(capacity),
            epoch: 0,
            peak: 0,
        }
    }

    pub fn alloc(&mut self, value: T) -> ArenaIndex<T> {
        let index = u32::try_from(self.values.len()).expect("arena holds at most u32::MAX values");
        self.values.push(value);
        self.peak = self.peak.max(self.values.len());
        ArenaIndex {
            index,
            epoch: self.epoch,
            _marker: PhantomData,
        }
    }

    pub fn get(&self, index: ArenaIndex<T>) -> Option<&T> {
        (index.epoch == self.epoch)
            .then(|| self.values.get(index.index as usize))
            .flatten()
    }

    pub fn get_mut(&mut self, index: ArenaIndex<T>) -> Option<&mut T> {
        if index.epoch != self.epoch {
            return None;
        }
        self.values.get_mut(index.index as usize)
    }

    /// Drops every value and starts a new epoch; capacity is kept.
    pub fn reset(&mut self) {
        self.values.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Like [`Self::reset`], also shrinking storage to `capacity` if it grew
    /// beyond it (after a spike).
    pub fn reset_and_shrink(&mut self, capacity: usize) {
        self.reset();
        self.values.shrink_to(capacity);
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.values.capacity()
    }

    /// Resets so far.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Most values held at once.
    pub fn peak(&self) -> usize {
        self.peak
    }

    /// This epoch's values in allocation order.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        self.values.iter()
    }

    /// This epoch's values as a slice.
    pub fn as_slice(&self) -> &[T] {
        &self.values
    }
}
