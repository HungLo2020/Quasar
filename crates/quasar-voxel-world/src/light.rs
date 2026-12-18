//! Block and sky light with Minecraft's rules.
//!
//! * Entering a cell costs `max(1, light_block)`; `light_block >= 15` stops
//!   light.
//! * Sky light falling straight down from a level-15 cell into a cell with
//!   `light_block == 0` keeps 15; everything else follows the first rule (so
//!   light under a canopy of leaves keeps dropping by one per cell).
//! * Sky light enters from above the world: the top cell of each column
//!   gets `15 - cost`.
//!
//! Propagation runs highest level first, FIFO within a level, over the
//! six face neighbors, so the visit order and results are reproducible.
//! Only loaded chunks are touched; [`LightEngine::light_chunks`] floods new
//! chunks from their emitters, the sky and their loaded neighbors.

use crate::policy::SectionChannels;
use quasar_math::IVec3;
use quasar_voxel::{
    ChannelId, ChunkLayout, Cursor, Face, PropagationRules, PropagationStats, Propagator,
    QueueDiscipline, Volume,
};

/// Per-block light properties, from the game's block registry.
pub trait LightProperties: Send + Sync {
    /// Light lost entering the block (Minecraft's `getLightBlock`, 0 to
    /// 15; 15 is opaque).
    fn light_block(&self, block: u32) -> u8;
    /// Block light the block emits (0 to 15).
    fn emission(&self, block: u32) -> u8;
}

/// Vertical extent of the world in cells: `min_y` inclusive, `max_y`
/// exclusive. Light never leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Height {
    pub min_y: i32,
    pub max_y: i32,
}

impl Height {
    pub fn contains(&self, y: i32) -> bool {
        y >= self.min_y && y < self.max_y
    }
}

fn entry_cost(light_block: u8) -> Option<u8> {
    (light_block < 15).then(|| light_block.max(1))
}

/// Rules for block light.
pub struct BlockLightRules<'a, P> {
    pub props: &'a P,
    pub block: ChannelId<u32>,
    pub height: Height,
}

impl<L: ChunkLayout, P: LightProperties> PropagationRules<L> for BlockLightRules<'_, P> {
    fn cost(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        to: IVec3,
        _travel: Face,
    ) -> Option<u8> {
        if !self.height.contains(to.y) {
            return None;
        }
        entry_cost(
            self.props
                .light_block(volume.get_with(cursor, self.block, to)),
        )
    }

    fn emission(&self, volume: &Volume<L>, cursor: &mut Cursor, at: IVec3) -> u8 {
        self.props
            .emission(volume.get_with(cursor, self.block, at))
            .min(15)
    }
}

/// Rules for sky light.
pub struct SkyLightRules<'a, P> {
    pub props: &'a P,
    pub block: ChannelId<u32>,
    pub height: Height,
}

impl<P: LightProperties> SkyLightRules<'_, P> {
    /// Sky light the top cell of a column receives from above the world.
    fn sky_entry(&self, block: u32) -> u8 {
        let light_block = self.props.light_block(block);
        if light_block == 0 {
            15
        } else {
            entry_cost(light_block).map_or(0, |c| 15 - c)
        }
    }
}

impl<L: ChunkLayout, P: LightProperties> PropagationRules<L> for SkyLightRules<'_, P> {
    fn cost(&self, volume: &Volume<L>, cursor: &mut Cursor, to: IVec3, travel: Face) -> Option<u8> {
        self.cost_from(volume, cursor, to, travel, 0)
    }

    fn cost_from(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
        level: u8,
    ) -> Option<u8> {
        if !self.height.contains(to.y) {
            return None;
        }
        let light_block = self
            .props
            .light_block(volume.get_with(cursor, self.block, to));
        if travel == Face::NegY && level == 15 && light_block == 0 {
            return Some(0);
        }
        entry_cost(light_block)
    }

    fn emission(&self, volume: &Volume<L>, cursor: &mut Cursor, at: IVec3) -> u8 {
        if at.y == self.height.max_y - 1 {
            self.sky_entry(volume.get_with(cursor, self.block, at))
        } else {
            0
        }
    }
}

/// Changes from one light operation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightStats {
    pub block: PropagationStats,
    pub sky: PropagationStats,
}

impl LightStats {
    /// Chunks whose light changed, sorted and deduplicated.
    pub fn dirty(&self) -> Vec<IVec3> {
        let mut dirty: Vec<IVec3> = self
            .block
            .dirty
            .iter()
            .chain(&self.sky.dirty)
            .copied()
            .collect();
        dirty.sort_by_key(|c| (c.x, c.y, c.z));
        dirty.dedup();
        dirty
    }
}

/// Block and sky light for one volume.
#[derive(Debug)]
pub struct LightEngine {
    pub height: Height,
    /// Whether the level has a sky (false for Nether-like levels).
    pub has_sky: bool,
    block: Propagator,
    sky: Propagator,
}

impl LightEngine {
    pub fn new(height: Height, has_sky: bool) -> Self {
        Self {
            height,
            has_sky,
            block: Propagator::new(QueueDiscipline::BucketFifo),
            sky: Propagator::new(QueueDiscipline::BucketFifo),
        }
    }

    /// Lights newly loaded chunks (in coordinate order): emitters, sky from
    /// above the world, and light flowing in from loaded neighbors.
    pub fn light_chunks<L: ChunkLayout, P: LightProperties>(
        &mut self,
        volume: &mut Volume<L>,
        channels: &SectionChannels,
        props: &P,
        chunks: &[IVec3],
    ) -> LightStats {
        let mut chunks = chunks.to_vec();
        chunks.sort_by_key(|c| (c.x, c.y, c.z));
        chunks.dedup();
        let block_rules = BlockLightRules {
            props,
            block: channels.block,
            height: self.height,
        };
        let sky_rules = SkyLightRules {
            props,
            block: channels.block,
            height: self.height,
        };
        let mut block_seeds = Vec::new();
        let mut sky_seeds = Vec::new();
        let mut cursor = Cursor::default();
        let edge = L::EDGE as i32;
        for &chunk in &chunks {
            if !volume.contains(chunk) {
                continue;
            }
            let origin = L::origin(chunk);
            for y in 0..edge {
                for z in 0..edge {
                    for x in 0..edge {
                        let at = origin + IVec3::new(x, y, z);
                        if !self.height.contains(at.y) {
                            continue;
                        }
                        let e =
                            PropagationRules::<L>::emission(&block_rules, volume, &mut cursor, at);
                        if e > 0 {
                            block_seeds.push((at, e));
                        }
                        if self.has_sky && at.y == self.height.max_y - 1 {
                            let s = PropagationRules::<L>::emission(
                                &sky_rules,
                                volume,
                                &mut cursor,
                                at,
                            );
                            if s > 0 {
                                sky_seeds.push((at, s));
                            }
                        }
                    }
                }
            }
            // Light already in loaded neighbors flows in.
            for face in Face::ALL {
                let neighbor = chunk + face.normal();
                if !volume.contains(neighbor) {
                    continue;
                }
                for cell in boundary::<L>(neighbor, face.opposite()) {
                    let b = volume.get_with(&mut cursor, channels.block_light, cell);
                    if b > 0 {
                        block_seeds.push((cell, b));
                    }
                    if self.has_sky {
                        let s = volume.get_with(&mut cursor, channels.sky_light, cell);
                        if s > 0 {
                            sky_seeds.push((cell, s));
                        }
                    }
                }
            }
        }
        LightStats {
            block: self
                .block
                .add(volume, channels.block_light, &block_seeds, &block_rules),
            sky: if self.has_sky {
                self.sky
                    .add(volume, channels.sky_light, &sky_seeds, &sky_rules)
            } else {
                PropagationStats::default()
            },
        }
    }

    /// Relights after the blocks at `cells` changed.
    pub fn on_edit<L: ChunkLayout, P: LightProperties>(
        &mut self,
        volume: &mut Volume<L>,
        channels: &SectionChannels,
        props: &P,
        cells: &[IVec3],
    ) -> LightStats {
        let block_rules = BlockLightRules {
            props,
            block: channels.block,
            height: self.height,
        };
        let sky_rules = SkyLightRules {
            props,
            block: channels.block,
            height: self.height,
        };
        LightStats {
            block: self
                .block
                .update(volume, channels.block_light, cells, &block_rules),
            sky: if self.has_sky {
                self.sky
                    .update(volume, channels.sky_light, cells, &sky_rules)
            } else {
                PropagationStats::default()
            },
        }
    }
}

/// The cells of `chunk` on its `face` side, in index order.
fn boundary<L: ChunkLayout>(chunk: IVec3, face: Face) -> impl Iterator<Item = IVec3> {
    let edge = L::EDGE as i32;
    let origin = L::origin(chunk);
    let fixed = if face.is_positive() { edge - 1 } else { 0 };
    let axis = face.axis();
    (0..edge).flat_map(move |a| {
        (0..edge).map(move |b| {
            let mut c = [0; 3];
            c[axis] = fixed;
            let (i, j) = match axis {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            c[i] = b;
            c[j] = a;
            origin + IVec3::new(c[0], c[1], c[2])
        })
    })
}
