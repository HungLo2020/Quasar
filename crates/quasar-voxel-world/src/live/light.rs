//! How light spreads through a [`Voxels`](super::Voxels) world.
use super::BlockSet;
use crate::covered::LightOverlay;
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
    kind: LightKind,
    /// The world's lowest cell and the first one above it.
    bottom: i32,
    top: i32,
    side: Vec<u8>,
    dimmed: Vec<u8>,
    full: Vec<u8>,
    emission: Vec<u8>,
}

impl LightTable {
    pub fn new(
        rules: &dyn VoxelLight,
        blocks: usize,
        kind: LightKind,
        block: ChannelId<u16>,
        (bottom, top): (i32, i32),
    ) -> Self {
        let ids = 0..blocks as u16;
        let costs = |fall| -> Vec<u8> {
            let cost = |b| rules.cost(b, kind, fall).unwrap_or(STOPS);
            ids.clone().map(cost).collect()
        };
        Self {
            block,
            kind,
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
        }
    }

    /// Light `block` gives off.
    pub fn emission_of(&self, block: u16) -> u8 {
        self.emission.get(usize::from(block)).copied().unwrap_or(0)
    }

    /// Whether any block gives off light.
    pub fn has_emission(&self) -> bool {
        self.emission.iter().any(|e| *e > 0)
    }

    /// Whether sky light passes `block` as if there was nothing.
    pub fn is_clear(&self, block: u16) -> bool {
        self.full.get(usize::from(block)) == Some(&0)
            && self.side.get(usize::from(block)) == Some(&1)
    }

    /// Whether light can't get into `block`.
    pub fn stops(&self, block: u16) -> bool {
        self.dims(block) == STOPS
    }

    /// Levels light loses on its way into `block` sideways.
    pub fn dims(&self, block: u16) -> u8 {
        let cost = self.side.get(usize::from(block));
        cost.copied().unwrap_or(STOPS)
    }

    /// The rules for a world with things in it that are no blocks of its.
    pub fn with<'a>(&'a self, covered: &'a LightOverlay) -> CoveredTable<'a> {
        CoveredTable {
            table: self,
            covered: (!covered.is_empty()).then_some(covered),
        }
    }
}

/// [`LightTable`] together with what other grids put into the cells.
pub(super) struct CoveredTable<'a> {
    table: &'a LightTable,
    covered: Option<&'a LightOverlay>,
}

impl CoveredTable<'_> {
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

impl PropagationRules<Cube16> for CoveredTable<'_> {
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
        let own = self.table;
        if to.y < own.bottom || to.y >= own.top {
            return None;
        }
        let sky = own.kind == LightKind::Sky;
        let table = match (sky && travel == Face::NegY, level) {
            (true, FULL) => &own.full,
            (true, _) => &own.dimmed,
            _ => &own.side,
        };
        let block = usize::from(volume.get_with(cursor, own.block, to));
        let cost = table.get(block).copied().filter(|c| *c != STOPS)?;
        match self.covered.and_then(|c| c.get(to)) {
            Some(c) if c.opacity(own.kind) >= FULL => None,
            Some(c) => Some(cost.max(c.opacity(own.kind))),
            None => Some(cost),
        }
    }

    fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
        let own = self.table;
        if own.kind != LightKind::Sky {
            let covered = self.covered.and_then(|c| c.get(at));
            let covered = covered.map_or(0, |c| c.emission(own.kind));
            let block = volume.get_with(cursor, own.block, at);
            return own.emission_of(block).max(covered.min(FULL));
        }
        // The sky shines in at the top.
        if at.y != own.top - 1 {
            return 0;
        }
        let cost = self.cost_from(volume, cursor, at, Face::NegY, FULL);
        cost.map_or(0, |c| FULL.saturating_sub(c))
    }
}
