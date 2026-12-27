//! What draws tell the shader about their chunk: one slot for each chunk, or
//! for each [`user`](crate::EncodedLayer::user) value in it.
use crate::rows::{Row, Rows};

/// Rows as `Instance` in `voxel.wgsl`: origin, scale, grid, user value, light.
#[derive(Default)]
pub(crate) struct Instances {
    pub rows: Rows,
    free: Vec<u32>,
}

impl Instances {
    pub fn get(&self, slot: u32) -> &Row {
        self.rows.get(slot)
    }

    pub fn change(&mut self, slot: u32) -> &mut Row {
        self.rows.change(slot)
    }

    pub fn add(&mut self, instance: Row) -> u32 {
        let slot = self.free.pop().unwrap_or_else(|| self.rows.extend(1));
        *self.change(slot) = instance;
        slot
    }

    pub fn remove(&mut self, slot: u32) {
        self.free.push(slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_slots_are_used_again() {
        let mut all = Instances::default();
        let slots = [1, 2, 3].map(|i| all.add([i; 8]));
        all.remove(slots[1]);
        assert_eq!(all.add([7; 8]), slots[1]);
        assert_eq!(all.get(slots[1]), &[7; 8]);
        assert_eq!(all.add([8; 8]), 3);
    }
}
