//! GPU memory bookkeeping without GPU types.
//!
//! [`RangeAllocator`] sub-allocates large buffers with best-fit allocation
//! and coalescing frees, both O(log n) unless alignment padding rules out
//! many blocks. Frees are *deferred*: a range released
//! while a submission may still read it is parked until the caller reports
//! that submission complete. [`PagedArena`] spreads allocations over fixed
//! pages so buffers never need to move. Callers with any GPU abstraction
//! perform the actual uploads at the offsets this layer returns.
use std::collections::{BTreeMap, BTreeSet};

/// An allocated byte range.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Allocation {
    pub offset: u64,
    pub size: u64,
}

/// Best-fit range allocator with deferred, coalescing frees.
#[derive(Clone, Debug)]
pub struct RangeAllocator {
    capacity: u64,
    free_by_offset: BTreeMap<u64, u64>,
    free_by_size: BTreeSet<(u64, u64)>,
    pending: Vec<(u64, Allocation)>,
    used: u64,
}

fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align) * align
}

impl RangeAllocator {
    pub fn new(capacity: u64) -> Self {
        let mut a = Self {
            capacity,
            free_by_offset: BTreeMap::new(),
            free_by_size: BTreeSet::new(),
            pending: Vec::new(),
            used: 0,
        };
        if capacity > 0 {
            a.insert_free(0, capacity);
        }
        a
    }
    pub fn capacity(&self) -> u64 {
        self.capacity
    }
    pub fn used(&self) -> u64 {
        self.used
    }
    /// Bytes waiting for their submission to complete.
    pub fn pending_bytes(&self) -> u64 {
        self.pending.iter().map(|(_, a)| a.size).sum()
    }
    pub fn largest_free(&self) -> u64 {
        self.free_by_size
            .iter()
            .next_back()
            .map_or(0, |(size, _)| *size)
    }
    fn insert_free(&mut self, offset: u64, size: u64) {
        self.free_by_offset.insert(offset, size);
        self.free_by_size.insert((size, offset));
    }
    fn remove_free(&mut self, offset: u64, size: u64) {
        self.free_by_offset.remove(&offset);
        self.free_by_size.remove(&(size, offset));
    }
    /// The size and offset of the smallest free block that fits even after
    /// alignment padding.
    fn find(&self, size: u64, align: u64) -> Option<(u64, u64)> {
        let align = align.max(1);
        let blocks = self.free_by_size.range((size, 0)..).copied();
        let mut fitting = blocks.filter(|&(block, offset)| {
            let padding = align_up(offset, align) - offset;
            padding + size <= block
        });
        fitting.next()
    }
    /// Allocates `size` bytes at an offset that is a multiple of `align`
    /// (any non-zero value, e.g. a 12-byte element size).
    pub fn allocate(&mut self, size: u64, align: u64) -> Option<Allocation> {
        if size == 0 {
            return Some(Allocation { offset: 0, size: 0 });
        }
        let align = align.max(1);
        let (block_size, offset) = self.find(size, align)?;
        let padding = align_up(offset, align) - offset;
        self.remove_free(offset, block_size);
        if padding > 0 {
            self.insert_free(offset, padding);
        }
        let start = offset + padding;
        let tail = block_size - padding - size;
        if tail > 0 {
            self.insert_free(start + size, tail);
        }
        self.used += size;
        Some(Allocation {
            offset: start,
            size,
        })
    }
    /// Frees immediately (the range is not in use by the GPU).
    pub fn free(&mut self, allocation: Allocation) {
        if allocation.size == 0 {
            return;
        }
        self.used -= allocation.size;
        let mut offset = allocation.offset;
        let mut size = allocation.size;
        if let Some((&prev, &prev_size)) = self.free_by_offset.range(..offset).next_back()
            && prev + prev_size == offset
        {
            self.remove_free(prev, prev_size);
            offset = prev;
            size += prev_size;
        }
        if let Some(&next_size) = self.free_by_offset.get(&(offset + size)) {
            self.remove_free(offset + size, next_size);
            size += next_size;
        }
        self.insert_free(offset, size);
    }
    /// Frees once `submission` is reported complete via [`Self::retire`].
    pub fn free_after(&mut self, allocation: Allocation, submission: u64) {
        self.pending.push((submission, allocation));
    }
    /// Releases every deferred range whose submission is `<= completed`.
    pub fn retire(&mut self, completed: u64) -> usize {
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(s, _)| *s <= completed);
        self.pending = keep;
        let count = done.len();
        for (_, allocation) in done {
            self.free(allocation);
        }
        count
    }
    /// Extends the managed range (e.g. after the buffer grew).
    pub fn grow(&mut self, capacity: u64) {
        if capacity <= self.capacity {
            return;
        }
        let extra = Allocation {
            offset: self.capacity,
            size: capacity - self.capacity,
        };
        self.capacity = capacity;
        self.used += extra.size;
        self.free(extra);
    }
}

/// An allocation inside a [`PagedArena`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PageAllocation {
    pub page: u32,
    pub range: Allocation,
}

/// Fixed-size pages, each a [`RangeAllocator`]. Pages are added on demand (the
/// caller creates a GPU buffer for each), and go when they are empty and the
/// caller [asks](Self::release_empty).
#[derive(Clone, Debug)]
pub struct PagedArena {
    page_size: u64,
    /// By number; `None` where a page was released.
    pages: Vec<Option<RangeAllocator>>,
}

impl PagedArena {
    pub fn new(page_size: u64) -> Self {
        Self {
            page_size,
            pages: Vec::new(),
        }
    }
    pub fn page_size(&self) -> u64 {
        self.page_size
    }
    /// How many pages there are now. After a release their numbers may be higher.
    pub fn page_count(&self) -> usize {
        self.live().count()
    }
    /// The number of the first page.
    pub fn first_page(&self) -> Option<u32> {
        let first = self.pages.iter().position(Option::is_some);
        first.map(|page| page as u32)
    }
    fn live(&self) -> impl Iterator<Item = &RangeAllocator> {
        self.pages.iter().flatten()
    }
    fn page(&mut self, allocation: &PageAllocation) -> &mut RangeAllocator {
        let page = self.pages[allocation.page as usize].as_mut();
        page.expect("a page with allocations stays")
    }
    /// Allocates in the fullest page with room, so that others can run empty,
    /// and adds a page if there is none. Returns the allocation and whether its
    /// page is new (the caller must create its buffer). A new page takes the
    /// lowest free number.
    pub fn allocate(&mut self, size: u64, align: u64) -> Option<(PageAllocation, bool)> {
        if size > self.page_size {
            return None;
        }
        // Of equally full ones the first.
        let mut fullest: Option<(usize, u64)> = None;
        for (i, page) in self.pages.iter().enumerate() {
            if let Some(page) = page
                && fullest.is_none_or(|(_, used)| page.used() > used)
                && page.find(size, align).is_some()
            {
                fullest = Some((i, page.used()));
            }
        }
        if let Some((i, _)) = fullest {
            let range = self.pages[i].as_mut()?.allocate(size, align)?;
            let page = i as u32;
            return Some((PageAllocation { page, range }, false));
        }
        let mut page = RangeAllocator::new(self.page_size);
        let range = page.allocate(size, align)?;
        let free = self.pages.iter().position(Option::is_none);
        let number = free.unwrap_or_else(|| {
            self.pages.push(None);
            self.pages.len() - 1
        });
        self.pages[number] = Some(page);
        let page = number as u32;
        Some((PageAllocation { page, range }, true))
    }
    pub fn free(&mut self, allocation: PageAllocation) {
        self.page(&allocation).free(allocation.range);
    }
    pub fn free_after(&mut self, allocation: PageAllocation, submission: u64) {
        self.page(&allocation)
            .free_after(allocation.range, submission);
    }
    pub fn retire(&mut self, completed: u64) -> usize {
        let pages = self.pages.iter_mut().flatten();
        pages.map(|p| p.retire(completed)).sum()
    }
    /// Releases the pages that hold nothing and that no submission still reads,
    /// except the first `keep` of them. Returns their numbers: the caller drops
    /// their buffers. The other pages keep their numbers.
    pub fn release_empty(&mut self, keep: usize) -> Vec<u32> {
        // What waits for a submission still counts as used.
        let is_empty = |p: &Option<RangeAllocator>| p.as_ref().is_some_and(|p| p.used() == 0);
        let pages = self.pages.iter_mut().enumerate();
        let empty = pages.filter(|(_, p)| is_empty(p)).skip(keep);
        empty
            .map(|(i, page)| {
                *page = None;
                i as u32
            })
            .collect()
    }
    /// Bytes in use, with those that wait for their submission.
    pub fn used(&self) -> u64 {
        self.live().map(RangeAllocator::used).sum()
    }
    /// Bytes waiting for their submission to complete.
    pub fn pending_bytes(&self) -> u64 {
        self.live().map(RangeAllocator::pending_bytes).sum()
    }
}
