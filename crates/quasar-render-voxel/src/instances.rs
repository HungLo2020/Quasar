//! What draws tell the shader about their chunk: one slot for each chunk, or
//! for each [`user`](crate::EncodedLayer::user) value in it.
use quasar_frame::StagingBatch;
use std::ops::Range;
use vulkanic_gal::Buffer;

/// `Instance` in `voxel.wgsl`: origin, scale, grid, user value, light.
pub(crate) type Instance = [u32; 8];

const BYTES: u64 = size_of::<Instance>() as u64;
/// Fewer unchanged slots than this between two changed ones go along with them.
const GAP: usize = 16;

#[derive(Default)]
pub(crate) struct Instances {
    slots: Vec<Instance>,
    free: Vec<u32>,
    /// Those that the GPU has to get, some more than once.
    changed: Vec<u32>,
    all_changed: bool,
}

impl Instances {
    pub fn get(&self, slot: u32) -> &Instance {
        &self.slots[slot as usize]
    }

    pub fn change(&mut self, slot: u32) -> &mut Instance {
        self.changed.push(slot);
        &mut self.slots[slot as usize]
    }

    pub fn add(&mut self, instance: Instance) -> u32 {
        let slot = self.free.pop().unwrap_or_else(|| {
            self.slots.push(instance);
            self.slots.len() as u32 - 1
        });
        *self.change(slot) = instance;
        slot
    }

    pub fn remove(&mut self, slot: u32) {
        self.free.push(slot);
    }

    pub fn bytes(&self) -> u64 {
        self.slots.len() as u64 * BYTES
    }

    /// Everything is sent again: the buffer is new, or an upload was lost.
    pub fn all_changed(&mut self) {
        self.all_changed = true;
    }

    /// The slots to send, together with those between near ones.
    fn take_changed(&mut self) -> Vec<Range<usize>> {
        if std::mem::take(&mut self.all_changed) {
            self.changed.clear();
            return Vec::from_iter((!self.slots.is_empty()).then_some(0..self.slots.len()));
        }
        self.changed.sort_unstable();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for slot in self.changed.drain(..) {
            let slot = slot as usize;
            match ranges.last_mut() {
                Some(last) if slot < last.end + GAP => last.end = last.end.max(slot + 1),
                _ => ranges.push(slot..slot + 1),
            }
        }
        ranges
    }

    pub fn upload(&mut self, uploads: &mut StagingBatch, buffer: &Buffer) {
        for range in self.take_changed() {
            let at = range.start as u64 * BYTES;
            let words = self.slots[range].iter().flatten();
            let bytes: Vec<u8> = words.flat_map(|v| v.to_ne_bytes()).collect();
            uploads.write(buffer, at, &bytes);
        }
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, reason = "ranges, one or more")]
mod tests {
    use super::*;

    #[test]
    fn only_changed_slots_are_sent() {
        let mut all = Instances::default();
        assert!(all.take_changed().is_empty());
        let slots: Vec<u32> = (0..100).map(|i| all.add([i; 8])).collect();
        assert_eq!(all.take_changed(), [0..100]);
        assert!(all.take_changed().is_empty());
        for slot in [70, 10, 14, 10, 99] {
            all.change(slots[slot])[5] = 1;
        }
        assert_eq!(all.take_changed(), [10..15, 70..71, 99..100]);
        // A slot that was free is another one now.
        all.remove(40);
        assert_eq!(all.add([7; 8]), 40);
        assert_eq!(all.take_changed(), [40..41]);
        all.change(3);
        all.all_changed();
        assert_eq!(all.take_changed(), [0..100]);
        assert!(all.take_changed().is_empty());
    }
}
