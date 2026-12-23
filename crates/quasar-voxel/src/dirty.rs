//! Collecting the chunks that writes touch.
use crate::layout::{ChunkLayout, sort_key};
use quasar_math::IVec3;
use std::collections::HashSet;

/// Chunks written to, with the neighbours whose padded snapshots show the
/// written cells, in first-write order. Writes come in long runs in a few
/// chunks, so each chunk's recently marked neighbours are remembered as a bit
/// set and not listed again.
#[derive(Debug, Default)]
pub(crate) struct DirtyChunks {
    chunks: Vec<IVec3>,
    /// Direct-mapped by the low chunk coordinate bits: the chunk and which
    /// of the 27 chunks around it are listed (0: empty).
    recent: [(IVec3, u32); 32],
}

impl DirtyChunks {
    /// Marks what a write to `cell` touches, with snapshots padded by one.
    #[inline]
    pub(crate) fn mark<L: ChunkLayout>(&mut self, cell: IVec3) {
        let local = L::local_of(cell);
        let last = L::EDGE as u32 - 1;
        let near = |v: u32| u32::from(v == 0) | 2 | (u32::from(v == last) << 2);
        let near = [near(local.x), near(local.y), near(local.z)];
        self.mark_near(L::chunk_of(cell), near);
    }

    /// Marks what a write to the `2^shift` cells wide block around `cell`
    /// touches, with snapshots padded by `halo`.
    #[inline]
    pub(crate) fn mark_block<L: ChunkLayout>(&mut self, cell: IVec3, shift: u8, halo: u32) {
        let wide = (1 << shift) - 1;
        let local = L::local_of(cell);
        let far = (L::EDGE as u32).saturating_sub(halo);
        let near = |v: u32| u32::from(v & !wide < halo) | 2 | (u32::from(v | wide >= far) << 2);
        let near = [near(local.x), near(local.y), near(local.z)];
        self.mark_near(L::chunk_of(cell), near);
    }

    /// `near` has a bit per axis for the chunk before, itself and the one
    /// after.
    #[inline]
    fn mark_near(&mut self, chunk: IVec3, [x, y, z]: [u32; 3]) {
        // Three bits per axis, multiplied out to 27.
        let plane = x * ((y & 1) | ((y & 2) << 2) | ((y & 4) << 4));
        let around = plane * ((z & 1) | ((z & 2) << 8) | ((z & 4) << 16));
        let slot = (chunk.x & 3) | ((chunk.z & 3) << 2) | ((chunk.y & 1) << 4);
        let recent = &mut self.recent[slot as usize];
        if recent.0 != chunk {
            *recent = (chunk, 0);
        }
        let mut new = around & !recent.1;
        recent.1 |= new;
        while new != 0 {
            let i = new.trailing_zeros() as i32;
            new &= new - 1;
            let offset = IVec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
            self.chunks.push(chunk + offset);
        }
    }

    /// The marked chunks in coordinate order; starts over.
    pub(crate) fn take_sorted(&mut self) -> Vec<IVec3> {
        let mut chunks = self.take();
        chunks.sort_unstable_by_key(sort_key);
        chunks.dedup();
        chunks
    }

    /// The marked chunks in the order they were first marked; starts over.
    pub(crate) fn take_in_order(&mut self) -> Vec<IVec3> {
        let mut chunks = self.take();
        let mut seen = HashSet::new();
        chunks.retain(|chunk| seen.insert(*chunk));
        chunks
    }

    fn take(&mut self) -> Vec<IVec3> {
        self.recent = Default::default();
        std::mem::take(&mut self.chunks)
    }
}
