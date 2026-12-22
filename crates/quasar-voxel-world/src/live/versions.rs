//! Which chunks changed since when.
use super::voxels::Key;
use quasar_math::IVec3;
use std::collections::BTreeMap;

/// The last change of each chunk, numbered.
#[derive(Default)]
pub(super) struct Versions {
    now: u64,
    of: BTreeMap<Key, u64>,
    order: BTreeMap<u64, Key>,
    /// Changes up to this one are forgotten.
    forgotten: u64,
}

/// More chunks than this are only remembered while that is in proportion to
/// the loaded ones.
const KEEP: usize = 4096;

impl Versions {
    pub fn now(&self) -> u64 {
        self.now
    }

    pub fn note(&mut self, chunk: Key, loaded: usize) {
        self.now += 1;
        if let Some(old) = self.of.insert(chunk, self.now) {
            self.order.remove(&old);
        }
        self.order.insert(self.now, chunk);
        // Someone who travels leaves unloaded chunks behind.
        if self.order.len() > (loaded * 4).max(KEEP) {
            for _ in 0..self.order.len() / 2 {
                if let Some((version, chunk)) = self.order.pop_first() {
                    self.of.remove(&chunk);
                    self.forgotten = version;
                }
            }
        }
    }

    pub fn since(&self, version: u64) -> Option<impl Iterator<Item = IVec3> + '_> {
        (version >= self.forgotten).then(|| {
            self.order
                .range(version + 1..)
                .map(|(_, &c)| IVec3::from(c))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_changes_are_known_and_old_ones_forgotten() {
        let mut v = Versions::default();
        v.note((0, 0, 0), 1);
        v.note((1, 0, 0), 1);
        let seen = v.now();
        v.note((0, 0, 0), 1);
        let list = |v: &Versions, from| v.since(from).map(|c| c.map(|c| c.x).collect::<Vec<_>>());
        assert_eq!(list(&v, 0), Some(vec![1, 0]));
        assert_eq!(list(&v, seen), Some(vec![0]));
        assert_eq!(list(&v, v.now()), Some(vec![]));
        for x in 0..2 * KEEP as i32 {
            v.note((x, 1, 0), 1);
        }
        assert_eq!(list(&v, seen), None, "too long ago");
        let now = v.now();
        v.note((7, 7, 7), 1);
        assert_eq!(list(&v, now), Some(vec![7]));
        assert!(v.order.len() <= KEEP);
    }
}
