//! How light spreads through a [`Voxels`](super::Voxels) world.
use super::BlockSet;
use crate::light::LightKind;
use quasar_math::IVec3;
use quasar_voxel::{ChannelId, Cube16, Cursor, Face, PropagationRules, Volume};

/// The brightest light level.
pub(super) const FULL: u8 = 15;
/// A cost that stops light, in [`LightTable`].
const STOPS: u8 = u8::MAX;

/// Whether light goes straight down from the sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fall {
    /// Block light, and sky light going up or sideways.
    No,
    /// Sky light going down that lost some of its strength already.
    Dimmed,
    /// Sky light at full strength going down.
    Full,
}

/// The light rules of a world's blocks. They are asked once for each block
/// when the world is made.
pub trait VoxelLight: Send + Sync {
    /// Levels light loses on its way into `block` (of 15); `None` if it
    /// can't get in.
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8>;
    /// The light `block` gives off: white, or `channel` 0 red, 1 green and
    /// 2 blue.
    fn emission(&self, block: u16, channel: usize) -> u8;
    /// Whether no light gets through this side of `block`, in or out, such as
    /// the bottom of a slab. No side does this unless you say so.
    fn blocks_face(&self, block: u16, face: Face) -> bool {
        let _ = (block, face);
        false
    }
}

/// Light loses 1 on each step, or what the block dims if that is more. Full
/// sky light falls through clear blocks without loss.
impl VoxelLight for BlockSet {
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8> {
        if self
            .opaque()
            .get(usize::from(block))
            .copied()
            .unwrap_or(false)
        {
            return None;
        }
        let dims = self.dims_of(block);
        let dims = match light {
            LightKind::Block(channel) => dims[channel.min(2)],
            LightKind::Sky => dims[0].min(dims[1]).min(dims[2]),
        };
        match (dims, fall) {
            (FULL.., _) => None,
            (0, Fall::Full) => Some(0),
            (d, _) => Some(d.max(1)),
        }
    }

    fn emission(&self, block: u16, channel: usize) -> u8 {
        self.light_of(block)[channel.min(2)]
    }
}

/// [`VoxelLight`] for one kind of light, by block number.
pub(super) struct LightTable {
    block: ChannelId<u16>,
    sky: bool,
    /// The world's lowest cell and the first one above it.
    bottom: i32,
    top: i32,
    side: Vec<u8>,
    dimmed: Vec<u8>,
    full: Vec<u8>,
    emission: Vec<u8>,
    /// One bit for each side that light can't get through. Empty if no block
    /// has such a side.
    sides: Vec<u8>,
}

impl LightTable {
    pub fn new(
        rules: &dyn VoxelLight,
        blocks: usize,
        kind: LightKind,
        block: ChannelId<u16>,
        (bottom, top): (i32, i32),
    ) -> Self {
        let ids = (0..blocks).map(|b| b as u16);
        let costs = |fall| -> Vec<u8> {
            let cost = |b| rules.cost(b, kind, fall).unwrap_or(STOPS);
            ids.clone().map(cost).collect()
        };
        let sides_of = |b| {
            let shut = Face::ALL.into_iter().filter(|f| rules.blocks_face(b, *f));
            shut.fold(0, |bits, f| bits | 1 << f.index())
        };
        let mut sides: Vec<u8> = ids.clone().map(sides_of).collect();
        if sides.iter().all(|s| *s == 0) {
            sides = Vec::new();
        }
        Self {
            block,
            sky: kind == LightKind::Sky,
            bottom,
            top,
            side: costs(Fall::No),
            dimmed: costs(Fall::Dimmed),
            full: costs(Fall::Full),
            emission: match kind {
                LightKind::Block(channel) => ids
                    .clone()
                    .map(|b| rules.emission(b, channel).min(FULL))
                    .collect(),
                LightKind::Sky => vec![0; blocks],
            },
            sides,
        }
    }

    /// Light `block` gives off.
    pub fn emission_of(&self, block: u16) -> u8 {
        self.emission.get(usize::from(block)).copied().unwrap_or(0)
    }

    /// Levels light loses on its way into `block` sideways, at least 1;
    /// `None` if it can't get in.
    pub fn dims(&self, block: u16) -> Option<u8> {
        let cost = self.side.get(usize::from(block)).copied();
        cost.filter(|c| *c != STOPS)
    }

    /// Whether some block has a side that light can't get through.
    pub fn has_shut_sides(&self) -> bool {
        !self.sides.is_empty()
    }

    /// Whether light can't get through this side of `block`.
    pub fn is_shut(&self, block: u16, face: Face) -> bool {
        let sides = self.sides.get(usize::from(block)).copied().unwrap_or(0);
        sides & 1 << face.index() != 0
    }

    /// Whether any block gives off light.
    pub fn has_emission(&self) -> bool {
        self.emission.iter().any(|e| *e > 0)
    }

    /// Whether sky light passes `block` as if there was nothing.
    pub fn is_clear(&self, block: u16) -> bool {
        self.full.get(usize::from(block)) == Some(&0)
            && self.side.get(usize::from(block)) == Some(&1)
            && self.sides.get(usize::from(block)).is_none_or(|s| *s == 0)
    }

    /// Whether light at `level` going to `to` along `travel` would raise it.
    pub fn raises(
        &self,
        volume: &Volume<Cube16>,
        channel: ChannelId<u8>,
        cursors: &mut [Cursor; 2],
        (to, travel): (IVec3, Face),
        level: u8,
    ) -> bool {
        self.cost_from(volume, &mut cursors[1], to, travel, level)
            .is_some_and(|cost| {
                level.saturating_sub(cost) > volume.get_with(&mut cursors[0], channel, to)
            })
    }
}

impl PropagationRules<Cube16> for LightTable {
    fn cost(
        &self,
        volume: &Volume<Cube16>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
    ) -> Option<u8> {
        self.cost_from(volume, cursor, to, travel, 0)
    }

    fn cost_from(
        &self,
        volume: &Volume<Cube16>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
        level: u8,
    ) -> Option<u8> {
        if to.y < self.bottom || to.y >= self.top {
            return None;
        }
        let table = match (self.sky && travel == Face::NegY, level) {
            (true, FULL) => &self.full,
            (true, _) => &self.dimmed,
            _ => &self.side,
        };
        let block = volume.get_with(cursor, self.block, to);
        let cost = table.get(usize::from(block)).copied();
        let cost = cost.filter(|c| *c != STOPS)?;
        if self.has_shut_sides() {
            let from = volume.get_with(cursor, self.block, to - travel.normal());
            if self.is_shut(block, travel.opposite()) || self.is_shut(from, travel) {
                return None;
            }
        }
        Some(cost)
    }

    fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
        if !self.sky {
            return self.emission_of(volume.get_with(cursor, self.block, at));
        }
        // The sky shines in at the top.
        if at.y != self.top - 1 {
            return 0;
        }
        let cost = self.cost_from(volume, cursor, at, Face::NegY, FULL);
        cost.map_or(0, |c| FULL.saturating_sub(c))
    }
}
