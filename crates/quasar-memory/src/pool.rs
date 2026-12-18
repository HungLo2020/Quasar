//! Generational slot pools.
use std::fmt;
use std::marker::PhantomData;

/// A reference to a [`Pool`] slot: index plus generation. Handles of
/// removed values never resolve again, even after their slot is reused.
pub struct Handle<T> {
    index: u32,
    generation: u32,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Handle<T> {
    /// The slot index (stable while the value lives).
    pub fn index(self) -> u32 {
        self.index
    }
    /// The slot generation.
    pub fn generation(self) -> u32 {
        self.generation
    }
    /// Packs the handle into a `u64` (generation high, index low).
    pub fn to_bits(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }
    /// Unpacks [`Self::to_bits`].
    pub fn from_bits(bits: u64) -> Self {
        Self {
            index: bits as u32,
            generation: (bits >> 32) as u32,
            _marker: PhantomData,
        }
    }
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Handle<T> {}
impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        (self.index, self.generation) == (other.index, other.generation)
    }
}
impl<T> Eq for Handle<T> {}
impl<T> std::hash::Hash for Handle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.to_bits().hash(state);
    }
}
impl<T> PartialOrd for Handle<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Handle<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.index, self.generation).cmp(&(other.index, other.generation))
    }
}
impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Handle({}v{})", self.index, self.generation)
    }
}

/// [`Pool::try_insert`] found the pool at its limit; the value comes back.
#[derive(Debug, PartialEq, Eq)]
pub struct PoolFull<T>(pub T);

impl<T> fmt::Display for PoolFull<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("pool is full")
    }
}
impl<T: fmt::Debug> std::error::Error for PoolFull<T> {}

enum Slot<T> {
    Occupied {
        generation: u32,
        value: T,
    },
    /// `next` free slot; `retired` slots exhausted their generations.
    Free {
        generation: u32,
        next: Option<u32>,
    },
    Retired,
}

/// A generational pool. Insertion reuses the most recently freed slot;
/// iteration is in slot order. With a limit, [`Pool::try_insert`] refuses
/// past it.
pub struct Pool<T> {
    slots: Vec<Slot<T>>,
    free: Option<u32>,
    len: usize,
    limit: usize,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for Pool<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<T> Pool<T> {
    pub fn new() -> Self {
        Self::with_limit(u32::MAX as usize)
    }

    /// A pool that holds at most `limit` values at once.
    pub fn with_limit(limit: usize) -> Self {
        Self {
            slots: Vec::new(),
            free: None,
            len: 0,
            limit: limit.min(u32::MAX as usize),
        }
    }

    /// Reserves room for `additional` more slots.
    pub fn reserve(&mut self, additional: usize) {
        self.slots.reserve(additional);
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Slots allocated (live, free and retired).
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Inserts a value. Panics past the limit; see [`Self::try_insert`].
    pub fn insert(&mut self, value: T) -> Handle<T> {
        match self.try_insert(value) {
            Ok(h) => h,
            Err(_) => panic!("pool is full ({} values)", self.limit),
        }
    }

    /// Inserts a value, or gives it back when the pool is at its limit.
    pub fn try_insert(&mut self, value: T) -> Result<Handle<T>, PoolFull<T>> {
        if self.len >= self.limit {
            return Err(PoolFull(value));
        }
        let handle = if let Some(index) = self.free {
            let slot = &mut self.slots[index as usize];
            let Slot::Free { generation, next } = *slot else {
                unreachable!("free list points at a free slot");
            };
            self.free = next;
            *slot = Slot::Occupied { generation, value };
            Handle {
                index,
                generation,
                _marker: PhantomData,
            }
        } else {
            let index = u32::try_from(self.slots.len())
                .ok()
                .filter(|i| *i < u32::MAX)
                .expect("pool slot indices exhausted");
            self.slots.push(Slot::Occupied {
                generation: 0,
                value,
            });
            Handle {
                index,
                generation: 0,
                _marker: PhantomData,
            }
        };
        self.len += 1;
        Ok(handle)
    }

    pub fn contains(&self, handle: Handle<T>) -> bool {
        self.get(handle).is_some()
    }

    pub fn get(&self, handle: Handle<T>) -> Option<&T> {
        match self.slots.get(handle.index as usize)? {
            Slot::Occupied { generation, value } if *generation == handle.generation => Some(value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, handle: Handle<T>) -> Option<&mut T> {
        match self.slots.get_mut(handle.index as usize)? {
            Slot::Occupied { generation, value } if *generation == handle.generation => Some(value),
            _ => None,
        }
    }

    /// Removes and returns the value; the handle (and copies of it) stop
    /// resolving. A slot whose generation would wrap is retired for good.
    pub fn remove(&mut self, handle: Handle<T>) -> Option<T> {
        let index = handle.index as usize;
        if !matches!(self.slots.get(index), Some(Slot::Occupied { generation, .. }) if *generation == handle.generation)
        {
            return None;
        }
        let next_generation = handle.generation.checked_add(1);
        let replacement = match next_generation {
            Some(generation) => Slot::Free {
                generation,
                next: self.free,
            },
            None => Slot::Retired,
        };
        let old = std::mem::replace(&mut self.slots[index], replacement);
        if next_generation.is_some() {
            self.free = Some(handle.index);
        }
        self.len -= 1;
        match old {
            Slot::Occupied { value, .. } => Some(value),
            _ => unreachable!(),
        }
    }

    /// Removes every value; all outstanding handles stop resolving. Slots
    /// are kept for reuse.
    pub fn clear(&mut self) {
        let handles: Vec<Handle<T>> = self.handles().collect();
        for h in handles {
            self.remove(h);
        }
    }

    /// Keeps the values for which `keep` returns true.
    pub fn retain(&mut self, mut keep: impl FnMut(Handle<T>, &mut T) -> bool) {
        let mut doomed = Vec::new();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if let Slot::Occupied { generation, value } = slot {
                let h = Handle {
                    index: index as u32,
                    generation: *generation,
                    _marker: PhantomData,
                };
                if !keep(h, value) {
                    doomed.push(h);
                }
            }
        }
        for h in doomed {
            self.remove(h);
        }
    }

    /// Live handles in slot order.
    pub fn handles(&self) -> impl Iterator<Item = Handle<T>> + '_ {
        self.iter().map(|(h, _)| h)
    }

    /// Live values in slot order.
    pub fn iter(&self) -> impl Iterator<Item = (Handle<T>, &T)> + '_ {
        self.slots.iter().enumerate().filter_map(|(i, s)| match s {
            Slot::Occupied { generation, value } => Some((
                Handle {
                    index: i as u32,
                    generation: *generation,
                    _marker: PhantomData,
                },
                value,
            )),
            _ => None,
        })
    }

    /// Live values in slot order, mutably.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Handle<T>, &mut T)> + '_ {
        self.slots
            .iter_mut()
            .enumerate()
            .filter_map(|(i, s)| match s {
                Slot::Occupied { generation, value } => Some((
                    Handle {
                        index: i as u32,
                        generation: *generation,
                        _marker: PhantomData,
                    },
                    value,
                )),
                _ => None,
            })
    }

    /// Approximate bytes held by the slots (not counting heap data owned by
    /// the values).
    pub fn slot_bytes(&self) -> usize {
        self.slots.capacity() * std::mem::size_of::<Slot<T>>()
    }

    #[doc(hidden)]
    /// Tests only: forces a slot's generation to `generation` (to exercise
    /// wrap-around without four billion removals).
    pub fn debug_set_generation(
        &mut self,
        handle: Handle<T>,
        generation: u32,
    ) -> Option<Handle<T>> {
        match self.slots.get_mut(handle.index as usize)? {
            Slot::Occupied { generation: g, .. } if *g == handle.generation => {
                *g = generation;
                Some(Handle {
                    index: handle.index,
                    generation,
                    _marker: PhantomData,
                })
            }
            _ => None,
        }
    }
}

impl<T> std::ops::Index<Handle<T>> for Pool<T> {
    type Output = T;
    fn index(&self, handle: Handle<T>) -> &T {
        self.get(handle).expect("stale or foreign pool handle")
    }
}

impl<T> std::ops::IndexMut<Handle<T>> for Pool<T> {
    fn index_mut(&mut self, handle: Handle<T>) -> &mut T {
        self.get_mut(handle).expect("stale or foreign pool handle")
    }
}
