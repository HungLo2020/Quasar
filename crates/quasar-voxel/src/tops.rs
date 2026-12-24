//! The highest cell of each column that fits a rule, without a scan.
use crate::chunk::ChannelId;
use crate::layout::ChunkLayout;
use crate::storage::{Raw, Storage, Value};
use crate::volume::Volume;
use quasar_math::{IVec3, UVec3};
use std::marker::PhantomData;
use std::ops::Range;

/// What to look for from the top down, such as "stops rain" or "can be stood
/// on": up to 8 rules, each a yes or no for every value `T`. Keeps the
/// [`ColumnTops`] of columns of chunks with the layout `L`, which are the
/// game's to store.
///
/// The cells of a column come from a function that gives a chunk's
/// [`Storage`] by its layer: [`Volume::column`], or one of the game's own if
/// it keeps its chunks in another way.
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
/// let fits = |b: u16| [0b00, 0b11, 0b01][usize::from(b)];
/// let rules = TopRules::<Cube16, _>::new(3, 0..4, fits);
/// let mut tops = rules.build(world.column(block, 0, 0));
/// assert_eq!((tops.get(0, 3, 5), tops.get(1, 3, 5)), (Some(40), Some(20)));
/// assert_eq!(tops.get(0, 4, 5), None);
///
/// let glass = IVec3::new(3, 40, 5);
/// world.set(block, glass, 0);
/// rules.changed(&mut tops, glass, world.column(block, 0, 0));
/// assert_eq!(tops.get(0, 3, 5), Some(20));
/// ```
#[derive(Clone, Debug)]
pub struct TopRules<L: ChunkLayout, T: Value> {
    /// The rules each value fits, one bit each.
    fits: Box<[u8]>,
    all: u8,
    layers: Range<i32>,
    kind: PhantomData<fn(T) -> L>,
}

/// The highest cells of one column of chunks, kept by [`TopRules`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnTops {
    edge: usize,
    /// The lowest cell of the world.
    bottom: i32,
    /// Rule by rule, `x` fastest, then `z`: cells from the bottom up to and
    /// with the top, 0 for none.
    tops: Box<[u16]>,
}

impl ColumnTops {
    /// The `y` of the highest cell that fits `rule`, in the column of cells
    /// at `x`, `z`: those of the world, or inside the chunk.
    #[inline]
    pub fn get(&self, rule: usize, x: i32, z: i32) -> Option<i32> {
        let mask = self.edge - 1;
        let at = (z as usize & mask) * self.edge + (x as usize & mask);
        let top = self.tops[rule * self.edge * self.edge + at];
        (top != 0).then(|| self.bottom + i32::from(top) - 1)
    }

    /// All tops, to save them: rule by rule, `x` fastest, then `z`. Each is
    /// how many cells there are from the bottom of the lowest layer up to and
    /// with the top, or 0 for none.
    pub fn all(&self) -> &[u16] {
        &self.tops
    }

    /// `y` as it is kept.
    #[inline]
    fn height(&self, y: i32) -> u16 {
        (y - self.bottom + 1) as u16
    }
}

/// What is still looked for: a column of cells, and rules.
type Open = Vec<(usize, u8)>;

impl<L: ChunkLayout, T: Value> TopRules<L, T> {
    /// `fits` tells which rules each value from 0 up to `values` fits: bit 0
    /// for rule 0 and so on. Larger values fit none. `layers` are the chunk
    /// layers of the world, from the lowest to above the highest.
    ///
    /// # Panics
    ///
    /// If the layers have more than 65,535 cells from bottom to top.
    pub fn new(values: usize, layers: Range<i32>, fits: impl Fn(T) -> u8) -> Self {
        assert!(
            layers.len() * L::EDGE <= usize::from(u16::MAX),
            "TopRules: a world is at most 65,535 cells high"
        );
        let value = |i| T::from_raw(<T::Raw as Raw>::from_u32(i as u32));
        let fits: Box<[u8]> = (0..values).map(|i| fits(value(i))).collect();
        Self {
            all: fits.iter().fold(0, |all, f| all | f),
            fits,
            layers,
            kind: PhantomData,
        }
    }

    /// How many rules there are, up to the last that any value fits.
    pub fn count(&self) -> usize {
        8 - self.all.leading_zeros() as usize
    }

    fn column(&self, tops: Vec<u16>) -> ColumnTops {
        ColumnTops {
            edge: L::EDGE,
            bottom: self.layers.start << L::LOG2,
            tops: tops.into(),
        }
    }

    /// Finds the tops of a column of chunks, for all rules in one go.
    pub fn build<'a>(&self, cells: impl Fn(i32) -> Option<&'a Storage<T::Raw>>) -> ColumnTops
    where
        T::Raw: 'a,
    {
        let mut tops = self.column(vec![0; L::AREA * self.count()]);
        let open = (0..L::AREA).map(|at| (at, self.all)).collect();
        self.search(&mut tops, open, self.layers.clone(), &cells);
        tops
    }

    /// Takes tops that the game saved, as [`ColumnTops::all`] gave them for
    /// the same lowest layer. `None` if it isn't as many as there have to be.
    pub fn restore(&self, tops: Vec<u16>) -> Option<ColumnTops> {
        (tops.len() == L::AREA * self.count()).then(|| self.column(tops))
    }

    /// Call it after the cell at `voxel` was written. After several writes,
    /// call it for each of them, in any order.
    pub fn changed<'a>(
        &self,
        tops: &mut ColumnTops,
        voxel: IVec3,
        cells: impl Fn(i32) -> Option<&'a Storage<T::Raw>>,
    ) where
        T::Raw: 'a,
    {
        let (layer, local) = (L::chunk_of(voxel).y, L::local_of(voxel));
        if !self.layers.contains(&layer) {
            return;
        }
        let fits = cells(layer).map_or(0, |c| self.fits(c.get(L::index_of(local))));
        let at = local.z as usize * L::EDGE + local.x as usize;
        let height = tops.height(voxel.y);
        let mut lost = 0;
        for rule in 0..self.count() {
            let top = &mut tops.tops[rule * L::AREA + at];
            if fits & 1 << rule != 0 {
                *top = (*top).max(height);
            } else if *top == height {
                *top = 0;
                lost |= self.all & 1 << rule;
            }
        }
        // Down from there: first in this chunk, then in those below.
        let mut below = voxel.y;
        while lost != 0 && below & L::MASK != 0 {
            below -= 1;
            let Some(cells) = cells(layer) else { break };
            let local = local.with_y((below & L::MASK) as u32);
            let found = lost & self.fits(cells.get(L::index_of(local)));
            tops.found(at, found, below);
            lost &= !found;
        }
        if lost != 0 {
            self.search(tops, vec![(at, lost)], self.layers.start..layer, &cells);
        }
    }

    /// Call it after the chunk in `layer` was put in, replaced, taken out or
    /// written to as a whole.
    pub fn chunk_changed<'a>(
        &self,
        tops: &mut ColumnTops,
        layer: i32,
        cells: impl Fn(i32) -> Option<&'a Storage<T::Raw>>,
    ) where
        T::Raw: 'a,
    {
        if !self.layers.contains(&layer) {
            return;
        }
        let bottom = tops.height(layer << L::LOG2);
        let last = tops.height(((layer + 1) << L::LOG2) - 1);
        // What has its top further up doesn't care.
        let mut open = Open::new();
        for at in 0..L::AREA {
            let rules = (0..self.count()).filter(|r| self.all & 1 << r != 0);
            let mut wanted = rules.filter(|r| tops.tops[r * L::AREA + at] <= last);
            let wanted = wanted.by_ref().fold(0, |all, r| all | 1 << r);
            if wanted != 0 {
                open.push((at, wanted));
            }
        }
        if let Some(cells) = cells(layer) {
            self.look(tops, &mut open, layer, cells);
        }
        // Not here any more. A top further down is still the top.
        open.retain_mut(|(at, wanted)| {
            for rule in 0..self.count() {
                let top = &mut tops.tops[rule * L::AREA + *at];
                if *wanted & 1 << rule != 0 {
                    if *top >= bottom {
                        *top = 0;
                    } else {
                        *wanted &= !(1 << rule);
                    }
                }
            }
            *wanted != 0
        });
        self.search(tops, open, self.layers.start..layer, &cells);
    }

    #[inline]
    fn fits(&self, value: T::Raw) -> u8 {
        let fits = self.fits.get(value.to_u32() as usize);
        fits.copied().unwrap_or(0)
    }

    /// Looks for all that is open in `layers`, from the top down.
    fn search<'a>(
        &self,
        tops: &mut ColumnTops,
        mut open: Open,
        layers: Range<i32>,
        cells: &impl Fn(i32) -> Option<&'a Storage<T::Raw>>,
    ) where
        T::Raw: 'a,
    {
        for layer in layers.rev() {
            if open.is_empty() {
                break;
            }
            if let Some(cells) = cells(layer) {
                self.look(tops, &mut open, layer, cells);
            }
        }
    }

    /// Looks for all that is open in one chunk. What is found is open no more.
    fn look(&self, tops: &mut ColumnTops, open: &mut Open, layer: i32, cells: &Storage<T::Raw>) {
        let bottom = layer << L::LOG2;
        let some = match cells {
            Storage::Paletted(p) if !p.is_direct() => {
                let fits = p.palette().iter().map(|v| self.fits(*v));
                fits.fold(0, |all, f| all | f)
            }
            _ => cells.uniform().map_or(self.all, |v| self.fits(v)),
        };
        if some == 0 {
            return;
        }
        for y in (0..L::EDGE as u32).rev() {
            open.retain_mut(|(at, wanted)| {
                let local = UVec3::new((*at % L::EDGE) as u32, y, (*at / L::EDGE) as u32);
                let found = *wanted & self.fits(cells.get(L::index_of(local)));
                if found != 0 {
                    tops.found(*at, found, bottom + y as i32);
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
    fn found(&mut self, at: usize, rules: u8, y: i32) {
        let height = self.height(y);
        for rule in (0..8).filter(|r| rules & 1 << r != 0) {
            self.tops[rule * self.edge * self.edge + at] = height;
        }
    }
}

impl<L: ChunkLayout> Volume<L> {
    /// The cells of one channel in the loaded chunks of the column at `x`,
    /// `z` (in chunks), by their layer: for [`TopRules`].
    ///
    /// # Panics
    ///
    /// If the channel is a [coarse](crate::Schema::coarse_channel) one, which
    /// has no value for each cell.
    pub fn column<'a, T: Value>(
        &'a self,
        channel: ChannelId<T>,
        x: i32,
        z: i32,
    ) -> impl Fn(i32) -> Option<&'a Storage<T::Raw>> {
        assert_eq!(channel.shift(), 0, "Volume::column: a coarse channel");
        move |y| Some(self.chunk(IVec3::new(x, y, z))?.storage(channel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{Chunk, Schema};
    use crate::layout::{Cube, Cube16, Xyz};
    use crate::storage::StorageKind;
    use quasar_core::Rng;
    use std::sync::Arc;

    const LAYERS: Range<i32> = -4..20;

    fn mask(block: u16) -> u8 {
        // Air, stone, glass, water, and a flower that fits nothing.
        [0b000, 0b111, 0b101, 0b001, 0b000][usize::from(block)]
    }

    struct World<L: ChunkLayout> {
        volume: Volume<L>,
        block: ChannelId<u16>,
        rules: TopRules<L, u16>,
        rng: Rng,
    }

    impl<L: ChunkLayout> World<L> {
        fn new(kind: StorageKind) -> Self {
            let mut schema = Schema::new();
            let block = schema.channel("block", kind, 0u16);
            Self {
                volume: Volume::new(schema),
                block,
                rules: TopRules::new(5, LAYERS, mask),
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
        let mut tops = w.rules.build(w.volume.column(w.block, 0, 0));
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
                .chunk_changed(&mut tops, *layer, w.volume.column(w.block, 0, 0));
            if i % 6 == 0 {
                w.check(&tops);
            }
        }
        w.check(&tops);
        assert_eq!(tops, w.rules.build(w.volume.column(w.block, 0, 0)));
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
            w.rules
                .changed(&mut tops, voxel, w.volume.column(w.block, 0, 0));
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
                .chunk_changed(&mut tops, layer, w.volume.column(w.block, 0, 0));
            w.check(&tops);
        }
        let saved = tops.all().to_vec();
        assert_eq!(saved.len(), 3 * L::AREA);
        assert_eq!(w.rules.restore(saved), Some(tops));
        assert_eq!(w.rules.restore(vec![0; 3]), None);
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
        let mut tops = w.rules.build(w.volume.column(w.block, 0, 0));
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
                w.rules
                    .changed(&mut tops, voxel, w.volume.column(w.block, 0, 0));
            }
            w.check(&tops);
        }
    }

    #[test]
    fn what_is_above_or_below_the_world_does_not_count() {
        let mut w = World::<Cube16>::new(StorageKind::Paletted);
        w.volume.set(w.block, IVec3::new(1, 400, 1), 1);
        let mut tops = w.rules.build(w.volume.column(w.block, 0, 0));
        assert_eq!(tops.get(0, 1, 1), None);
        w.rules.changed(
            &mut tops,
            IVec3::new(1, 400, 1),
            w.volume.column(w.block, 0, 0),
        );
        w.rules
            .chunk_changed(&mut tops, 25, w.volume.column(w.block, 0, 0));
        assert_eq!(tops.get(0, 1, 1), None);
    }

    #[test]
    fn a_game_can_keep_its_own_columns() {
        let mut w = World::<Cube16>::new(StorageKind::Paletted);
        let mut own: Vec<Arc<Storage<u16>>> = Vec::new();
        for layer in LAYERS {
            let chunk = w.chunk();
            own.push(Arc::new(chunk.storage(w.block).clone()));
            w.volume.insert_chunk(IVec3::new(0, layer, 0), chunk);
        }
        let at = |layer: i32| (layer - LAYERS.start) as usize;
        let mut tops = w.rules.build(|y| own.get(at(y)).map(|s| &**s));
        w.check(&tops);
        for _ in 0..2_000 {
            let [x, z] = [(); 2].map(|()| w.rng.range_u32(0..16) as i32);
            let y = tops.get(0, x, z).unwrap_or(0);
            let voxel = IVec3::new(x, y, z);
            w.volume.set(w.block, voxel, 0);
            let layer = Cube16::chunk_of(voxel).y;
            let chunk = w.volume.chunk(Cube16::chunk_of(voxel)).unwrap();
            own[at(layer)] = Arc::new(chunk.storage(w.block).clone());
            w.rules
                .changed(&mut tops, voxel, |y| own.get(at(y)).map(|s| &**s));
        }
        w.check(&tops);
        let filled = w.chunk();
        own[3] = Arc::new(filled.storage(w.block).clone());
        let layer = LAYERS.start + 3;
        w.volume.insert_chunk(IVec3::new(0, layer, 0), filled);
        w.rules
            .chunk_changed(&mut tops, layer, |y| own.get(at(y)).map(|s| &**s));
        w.check(&tops);
    }

    #[test]
    #[should_panic(expected = "65,535")]
    fn a_world_can_be_too_high() {
        TopRules::<Cube16, u16>::new(5, 0..4096, mask);
    }
}
