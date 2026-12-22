//! Liquid in blocks (feature `liquid`): lets [`quasar_liquid`] move what is
//! in a channel of a [`Volume`].
use crate::{ChannelId, ChunkLayout, Cursor, Snapshot, Volume};
use quasar_liquid::{Cell, Liquid, LiquidSpace};
use quasar_math::IVec3;
use std::cell::RefCell;
use std::collections::BTreeSet;

/// The liquid of a [`Volume`]: a 16-bit channel with
/// [`Liquid::to_bits`] in it.
///
/// ```
/// use quasar_liquid::{Flow, FULL, Layout, Liquids};
/// use quasar_math::IVec3;
/// use quasar_voxel::{Cube16, LiquidVoxels, Schema, StorageKind, Volume};
/// let mut schema = Schema::new();
/// let block = schema.channel("block", StorageKind::Paletted, 0u16);
/// let liquid = schema.channel("liquid", StorageKind::Paletted, 0u16);
/// let mut world = Volume::<Cube16>::new(schema);
/// // A floor of stone.
/// for i in 0..256 {
///     world.set(block, IVec3::new(i % 16, 0, i / 16), 1u16);
/// }
/// let mut liquids = Liquids::new(Layout::Voxels, vec![Flow::default()]);
/// let mut space = LiquidVoxels::new(&mut world, liquid, |world, at| {
///     world.get(block, at) == 0
/// });
/// liquids.pour(&mut space, [8, 5, 8], 1, FULL);
/// for _ in 0..100 {
///     liquids.tick(&mut space, 1000);
/// }
/// // Draw these again.
/// let dirty = space.into_dirty();
/// assert!(dirty.contains(&IVec3::ZERO));
/// ```
pub struct LiquidVoxels<'a, L: ChunkLayout, F> {
    volume: &'a mut Volume<L>,
    channel: ChannelId<u16>,
    open: F,
    cursor: RefCell<Cursor>,
    dirty: BTreeSet<[i32; 3]>,
}

impl<'a, L: ChunkLayout, F: Fn(&Volume<L>, IVec3) -> bool> LiquidVoxels<'a, L, F> {
    /// `open` tells whether liquid can be in a block. It is only asked for
    /// chunks that are loaded; nothing flows into others, or makes them.
    pub fn new(volume: &'a mut Volume<L>, channel: ChannelId<u16>, open: F) -> Self {
        Self {
            volume,
            channel,
            open,
            cursor: RefCell::default(),
            dirty: BTreeSet::new(),
        }
    }

    pub fn volume(&self) -> &Volume<L> {
        self.volume
    }

    /// The chunks to draw again: those where liquid moved, and those beside
    /// it.
    pub fn into_dirty(self) -> Vec<IVec3> {
        let all = self.dirty.into_iter().map(IVec3::from_array);
        all.filter(|at| self.volume.contains(*at)).collect()
    }
}

impl<L: ChunkLayout, F: Fn(&Volume<L>, IVec3) -> bool> LiquidSpace for LiquidVoxels<'_, L, F> {
    fn liquid(&self, at: Cell) -> Liquid {
        let mut cursor = self.cursor.borrow_mut();
        let bits = (self.volume).get_loaded_with(&mut cursor, self.channel, IVec3::from_array(at));
        Liquid::from_bits(bits.unwrap_or(0))
    }

    fn set_liquid(&mut self, at: Cell, liquid: Liquid) {
        let at = IVec3::from_array(at);
        let cursor = self.cursor.get_mut();
        let old = (self.volume).set_loaded_with(cursor, self.channel, at, liquid.to_bits());
        if old.is_some_and(|old| old != liquid.to_bits()) {
            let own = L::chunk_of(at);
            // The surface leans on that of all cells around it.
            let least = L::chunk_of(at - IVec3::ONE);
            let most = L::chunk_of(at + IVec3::ONE);
            if least == own && most == own {
                self.dirty.insert(own.to_array());
                return;
            }
            for x in least.x..=most.x {
                for y in least.y..=most.y {
                    self.dirty.extend((least.z..=most.z).map(|z| [x, y, z]));
                }
            }
        }
    }

    fn open(&self, at: Cell) -> bool {
        let at = IVec3::from_array(at);
        let loaded = (self.volume).contains_with(&mut self.cursor.borrow_mut(), L::chunk_of(at));
        loaded && (self.open)(self.volume, at)
    }
}

/// Takes a snapshot of a liquid channel apart into what a fluid mesher reads:
/// the kind of each cell, and its level from 1 to `most` (0 without liquid).
pub fn liquid_levels(liquid: &Snapshot<u16>, most: u8) -> [Snapshot<u8>; 2] {
    let part = |f: &dyn Fn(Liquid) -> u8| {
        let data = liquid.data().iter().map(|v| f(Liquid::from_bits(*v)));
        let mut out = Snapshot::new();
        out.fill_with(liquid.edge(), liquid.pad(), liquid.coord(), data.collect());
        out
    };
    let level = |l: Liquid| match l.is_none() {
        true => 0,
        false => (l.part() * f32::from(most)).round().max(1.0) as u8,
    };
    [part(&Liquid::kind), part(&level)]
}
