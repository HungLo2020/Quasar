//! The highest cell of each column that fits a rule, without a scan.
use crate::chunk::{ChannelId, Chunk};
use crate::layout::ChunkLayout;
use crate::storage::{Raw, Storage, Value};
use crate::volume::Volume;
use quasar_math::{IVec3, UVec3};
use std::ops::Range;

/// What to look for from the top down, such as "stops rain" or "can be stood
/// on": up to 8 rules, each a yes or no for every value of a channel. Keeps
/// the [`ColumnTops`] of chunk columns, which are the game's to store.
///
/// The chunks of a column come from a function that gives them by their
/// layer: [`Volume::column`], or one of the game's own.
///
/// ```
/// use quasar_math::IVec3;
/// use quasar_voxel::{Cube16, Schema, StorageKind, TopRules, Volume};
///
/// let mut schema = Schema::new();
/// let block = schema.channel("block", StorageKind::Paletted, 0u16);
/// let mut world = Volume::<Cube16>::new(schema);
/// world.set(block, IVec3::new(3, 20, 5), 1); // stone
/// world.set(block, IVec3::new(3, 40, 5), 2); // glass
///
/// // Rule 0: not air. Rule 1: not to be seen through. Chunk layers 0 to 3.
/// let rules = TopRules::new(block, 3, 0..4, |b| [0b00, 0b11, 0b01][usize::from(b)]);
/// let mut tops = rules.build(world.column(0, 0));
/// assert_eq!((tops.get(0, 3, 5), tops.get(1, 3, 5)), (Some(40), Some(20)));
/// assert_eq!(tops.get(0, 4, 5), None);
///
/// let glass = IVec3::new(3, 40, 5);
/// world.set(block, glass, 0);
/// rules.changed(&mut tops, glass, world.column(0, 0));
/// assert_eq!(tops.get(0, 3, 5), Some(20));
/// ```
#[derive(Clone, Debug)]
pub struct TopRules<T: Value> {
    channel: ChannelId<T>,
    /// The rules each value fits, one bit each.
    fits: Box<[u8]>,
    all: u8,
    layers: Range<i32>,
}

/// The highest cells of one column of chunks, kept by [`TopRules`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnTops {
    edge: usize,
    /// Rule by rule, `x` fastest, then `z`.
    tops: Box<[i32]>,
}

impl ColumnTops {
    /// Stands for "none" in [`rule`](Self::rule).
    pub const NONE: i32 = i32::MIN;

    /// The `y` of the highest cell that fits `rule`, in the column of cells
    /// at `x`, `z`: those of the world, or inside the chunk.
    #[inline]
    pub fn get(&self, rule: usize, x: i32, z: i32) -> Option<i32> {
        let mask = self.edge - 1;
        let at = (z as usize & mask) * self.edge + (x as usize & mask);
        let top = self.tops[rule * self.edge * self.edge + at];
        (top != Self::NONE).then_some(top)
    }

    /// The highest cells for one rule, to save them: `x` fastest, then `z`.
    pub fn rule(&self, rule: usize) -> &[i32] {
        let area = self.edge * self.edge;
        &self.tops[rule * area..][..area]
    }

    /// Those of all rules, one after the other.
    pub fn all(&self) -> &[i32] {
        &self.tops
    }
}

/// What is still looked for: a column of cells, and rules.
type Open = Vec<(usize, u8)>;

impl<T: Value> TopRules<T> {
    /// `fits` tells which rules each value from 0 up to `values` fits: bit 0
    /// for rule 0 and so on. Larger values fit none. `layers` are the chunk
    /// layers of the world, from the lowest to above the highest.
    pub fn new(
        channel: ChannelId<T>,
        values: usize,
        layers: Range<i32>,
        fits: impl Fn(T) -> u8,
    ) -> Self {
        let value = |i| T::from_raw(<T::Raw as Raw>::from_u32(i as u32));
        let fits: Box<[u8]> = (0..values).map(|i| fits(value(i))).collect();
        Self {
            channel,
            all: fits.iter().fold(0, |all, f| all | f),
            fits,
            layers,
        }
    }

    /// How many rules there are, up to the last that any value fits.
    pub fn count(&self) -> usize {
        8 - self.all.leading_zeros() as usize
    }

    /// Finds the tops of a column of chunks, for all rules in one go.
    pub fn build<'a, L: ChunkLayout>(
        &self,
        chunk: impl Fn(i32) -> Option<&'a Chunk<L>>,
    ) -> ColumnTops {
        let mut tops = ColumnTops {
            edge: L::EDGE,
            tops: vec![ColumnTops::NONE; L::AREA * self.count()].into(),
        };
        let open = (0..L::AREA).map(|at| (at, self.all)).collect();
        self.search(&mut tops, open, self.layers.clone(), &chunk);
        tops
    }

    /// Takes tops that the game saved, as [`ColumnTops::all`] gave them.
    /// `None` if it isn't as many as there have to be.
    pub fn restore<L: ChunkLayout>(&self, tops: Vec<i32>) -> Option<ColumnTops> {
        (tops.len() == L::AREA * self.count()).then(|| ColumnTops {
            edge: L::EDGE,
            tops: tops.into(),
        })
    }

    /// Call it after the cell at `voxel` was written. After several writes,
    /// call it for each of them, in any order.
    pub fn changed<'a, L: ChunkLayout>(
        &self,
        tops: &mut ColumnTops,
        voxel: IVec3,
        chunk: impl Fn(i32) -> Option<&'a Chunk<L>>,
    ) {
        let (layer, local) = (L::chunk_of(voxel).y, L::local_of(voxel));
        if !self.layers.contains(&layer) {
            return;
        }
        let fits = chunk(layer).map_or(0, |c| self.fits(c.get(self.channel, local).to_raw()));
        let at = local.z as usize * L::EDGE + local.x as usize;
        let mut lost = 0;
        for rule in 0..self.count() {
            let top = &mut tops.tops[rule * L::AREA + at];
            if fits & 1 << rule != 0 {
                *top = (*top).max(voxel.y);
            } else if *top == voxel.y {
                *top = ColumnTops::NONE;
                lost |= self.all & 1 << rule;
            }
        }
        // Down from there: first in this chunk, then in those below.
        let mut below = voxel.y;
        while lost != 0 && below & L::MASK != 0 {
            below -= 1;
            let Some(chunk) = chunk(layer) else { break };
            let local = local.with_y((below & L::MASK) as u32);
            let found = lost & self.fits(chunk.get(self.channel, local).to_raw());
            tops.found::<L>(at, found, below);
            lost &= !found;
        }
        if lost != 0 {
            self.search(tops, vec![(at, lost)], self.layers.start..layer, &chunk);
        }
    }

    /// Call it after the chunk in `layer` was put in, replaced, taken out or
    /// written to as a whole.
    pub fn chunk_changed<'a, L: ChunkLayout>(
        &self,
        tops: &mut ColumnTops,
        layer: i32,
        chunk: impl Fn(i32) -> Option<&'a Chunk<L>>,
    ) {
        if !self.layers.contains(&layer) {
            return;
        }
        let (bottom, above) = (layer << L::LOG2, (layer + 1) << L::LOG2);
        // What has its top further up doesn't care.
        let mut open = Open::new();
        for at in 0..L::AREA {
            let rules = (0..self.count()).filter(|r| self.all & 1 << r != 0);
            let mut wanted = rules.filter(|r| tops.tops[r * L::AREA + at] < above);
            let wanted = wanted.by_ref().fold(0, |all, r| all | 1 << r);
            if wanted != 0 {
                open.push((at, wanted));
            }
        }
        if let Some(chunk) = chunk(layer) {
            self.look(tops, &mut open, layer, chunk);
        }
        // Not here any more. A top further down is still the top.
        open.retain_mut(|(at, wanted)| {
            for rule in 0..self.count() {
                let top = &mut tops.tops[rule * L::AREA + *at];
                if *wanted & 1 << rule != 0 {
                    if *top >= bottom {
                        *top = ColumnTops::NONE;
                    } else {
                        *wanted &= !(1 << rule);
                    }
                }
            }
            *wanted != 0
        });
        self.search(tops, open, self.layers.start..layer, &chunk);
    }

    #[inline]
    fn fits(&self, value: T::Raw) -> u8 {
        let fits = self.fits.get(value.to_u32() as usize);
        fits.copied().unwrap_or(0)
    }

    /// Looks for all that is open in `layers`, from the top down.
    fn search<'a, L: ChunkLayout>(
        &self,
        tops: &mut ColumnTops,
        mut open: Open,
        layers: Range<i32>,
        chunk: &impl Fn(i32) -> Option<&'a Chunk<L>>,
    ) {
        for layer in layers.rev() {
            if open.is_empty() {
                break;
            }
            if let Some(chunk) = chunk(layer) {
                self.look(tops, &mut open, layer, chunk);
            }
        }
    }

    /// Looks for all that is open in one chunk. What is found is open no more.
    fn look<L: ChunkLayout>(
        &self,
        tops: &mut ColumnTops,
        open: &mut Open,
        layer: i32,
        chunk: &Chunk<L>,
    ) {
        let bottom = layer << L::LOG2;
        let storage = chunk.storage(self.channel);
        let some = match storage {
            Storage::Paletted(p) if !p.is_direct() => {
                let fits = p.palette().iter().map(|v| self.fits(*v));
                fits.fold(0, |all, f| all | f)
            }
            _ => storage.uniform().map_or(self.all, |v| self.fits(v)),
        };
        if some == 0 {
            return;
        }
        for y in (0..L::EDGE as u32).rev() {
            open.retain_mut(|(at, wanted)| {
                let local = UVec3::new((*at % L::EDGE) as u32, y, (*at / L::EDGE) as u32);
                let found = *wanted & self.fits(chunk.get(self.channel, local).to_raw());
                if found != 0 {
                    tops.found::<L>(*at, found, bottom + y as i32);
                    *wanted &= !found;
                }
                *wanted != 0
            });
            if open.is_empty() {
                break;
            }
        }
    }
}

impl ColumnTops {
    fn found<L: ChunkLayout>(&mut self, at: usize, rules: u8, y: i32) {
        for rule in (0..8).filter(|r| rules & 1 << r != 0) {
            self.tops[rule * L::AREA + at] = y;
        }
    }
}

impl<L: ChunkLayout> Volume<L> {
    /// The loaded chunks of the column of chunks at `x`, `z`, by their layer:
    /// for [`TopRules`].
    pub fn column<'a>(&'a self, x: i32, z: i32) -> impl Fn(i32) -> Option<&'a Chunk<L>> {
        move |y| self.chunk(IVec3::new(x, y, z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Schema;
    use crate::layout::{Cube, Cube16, Xyz};
    use crate::storage::StorageKind;
    use quasar_core::Rng;

    const LAYERS: Range<i32> = -4..20;

    fn mask(block: u16) -> u8 {
        // Air, stone, glass, water, and a flower that fits nothing.
        [0b000, 0b111, 0b101, 0b001, 0b000][usize::from(block)]
    }

    struct World<L: ChunkLayout> {
        volume: Volume<L>,
        block: ChannelId<u16>,
        rules: TopRules<u16>,
        rng: Rng,
    }

    impl<L: ChunkLayout> World<L> {
        fn new(kind: StorageKind) -> Self {
            let mut schema = Schema::new();
            let block = schema.channel("block", kind, 0u16);
            Self {
                volume: Volume::new(schema),
                block,
                rules: TopRules::new(block, 5, LAYERS, mask),
                rng: Rng::seed_from_u64(5),
            }
        }

        fn scan(&self, rule: usize, x: i32, z: i32) -> Option<i32> {
            let edge = L::EDGE as i32;
            let mut heights = (LAYERS.start * edge..LAYERS.end * edge).rev();
            heights.find(|y| {
                let block = self.volume.get(self.block, IVec3::new(x, *y, z));
                mask(block) & 1 << rule != 0
            })
        }

        /// A chunk of mostly air, so that tops are at all heights.
        fn chunk(&mut self) -> Chunk<L> {
            let schema = self.volume.schema().clone();
            let mut chunk = Chunk::new(&schema);
            let filled = self.rng.range_u32(0..4);
            let values: Vec<u16> = (0..L::VOLUME)
                .map(|_| match self.rng.range_u32(0..40) < filled {
                    true => self.rng.range_u32(0..5) as u16,
                    false => 0,
                })
                .collect();
            chunk.write_all(&schema, self.block, &values);
            chunk
        }

        fn check(&self, tops: &ColumnTops) {
            let edge = L::EDGE as i32;
            for rule in 0..3 {
                for (x, z) in (0..edge).flat_map(|z| (0..edge).map(move |x| (x, z))) {
                    assert_eq!(tops.get(rule, x, z), self.scan(rule, x, z));
                }
            }
        }
    }

    fn follows<L: ChunkLayout>(kind: StorageKind) {
        let mut w = World::<L>::new(kind);
        let mut tops = w.rules.build(w.volume.column(0, 0));
        assert_eq!(tops.get(0, 0, 0), None);
        // The chunks come in any order.
        let mut layers: Vec<i32> = LAYERS.collect();
        for i in (1..layers.len()).rev() {
            layers.swap(i, w.rng.range_usize(0..i + 1));
        }
        for (i, layer) in layers.iter().enumerate() {
            let chunk = w.chunk();
            w.volume.insert_chunk(IVec3::new(0, *layer, 0), chunk);
            w.rules
                .chunk_changed(&mut tops, *layer, w.volume.column(0, 0));
            if i % 6 == 0 {
                w.check(&tops);
            }
        }
        w.check(&tops);
        assert_eq!(tops, w.rules.build(w.volume.column(0, 0)));
        // Single writes, mostly near the tops.
        let edge = L::EDGE as i32;
        for _ in 0..100_000 {
            let at = |rng: &mut Rng| rng.range_u32(0..edge as u32) as i32;
            let (x, z) = (at(&mut w.rng), at(&mut w.rng));
            let y = match tops.get(w.rng.range_usize(0..3), x, z) {
                Some(top) if w.rng.range_u32(0..3) > 0 => top + at(&mut w.rng) % 3 - 1,
                _ => LAYERS.start * edge + at(&mut w.rng) * LAYERS.len() as i32,
            };
            let voxel = IVec3::new(x, y.min(LAYERS.end * edge - 1), z);
            let block = w.rng.range_u32(0..5) as u16;
            w.volume.set(w.block, voxel, block);
            w.rules.changed(&mut tops, voxel, w.volume.column(0, 0));
            for rule in 0..3 {
                assert_eq!(tops.get(rule, x, z), w.scan(rule, x, z));
            }
        }
        w.check(&tops);
        // Whole chunks replaced and taken out.
        for i in 0..60 {
            let layer = LAYERS.start + w.rng.range_usize(0..LAYERS.len()) as i32;
            let at = IVec3::new(0, layer, 0);
            if i % 3 == 0 {
                w.volume.remove_chunk(at);
            } else {
                let chunk = w.chunk();
                w.volume.insert_chunk(at, chunk);
            }
            w.rules
                .chunk_changed(&mut tops, layer, w.volume.column(0, 0));
            w.check(&tops);
        }
        let saved = tops.all().to_vec();
        assert_eq!(saved.len(), 3 * L::AREA);
        assert_eq!(w.rules.restore::<L>(saved), Some(tops));
        assert_eq!(w.rules.restore::<L>(vec![0; 3]), None);
    }

    #[test]
    fn tops_are_what_a_scan_finds() {
        follows::<Cube16>(StorageKind::Paletted);
        follows::<Cube<3, Xyz>>(StorageKind::Dense);
    }

    #[test]
    fn many_writes_can_be_told_afterwards_in_any_order() {
        let mut w = World::<Cube16>::new(StorageKind::Paletted);
        let chunk = w.chunk();
        w.volume.insert_chunk(IVec3::ZERO, chunk);
        let mut tops = w.rules.build(w.volume.column(0, 0));
        for round in 0..200 {
            let mut written: Vec<IVec3> = (0..300)
                .map(|_| IVec3::from_array([(); 3].map(|()| w.rng.range_u32(0..16) as i32)))
                .collect();
            for voxel in &written {
                let block = w.rng.range_u32(0..5) as u16 * u16::from(round % 2 == 0);
                w.volume.set(w.block, *voxel, block);
            }
            if round % 3 == 0 {
                written.reverse();
            }
            for voxel in written {
                w.rules.changed(&mut tops, voxel, w.volume.column(0, 0));
            }
            w.check(&tops);
        }
    }

    #[test]
    fn what_is_above_or_below_the_world_does_not_count() {
        let mut w = World::<Cube16>::new(StorageKind::Paletted);
        w.volume.set(w.block, IVec3::new(1, 400, 1), 1);
        let mut tops = w.rules.build(w.volume.column(0, 0));
        assert_eq!(tops.get(0, 1, 1), None);
        w.rules
            .changed(&mut tops, IVec3::new(1, 400, 1), w.volume.column(0, 0));
        w.rules.chunk_changed(&mut tops, 25, w.volume.column(0, 0));
        assert_eq!(tops.get(0, 1, 1), None);
    }
}
