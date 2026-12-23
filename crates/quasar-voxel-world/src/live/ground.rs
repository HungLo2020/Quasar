//! Simple ground to begin with: flat, or hills.
use super::{EDGE, FarGround, VoxelSetup};
use quasar_math::IVec3;
use quasar_voxel::{ChannelId, Chunk, ChunkLayout, Cube16, Face, Schema, VoxelSource};
use quasar_voxel_mesh::{Column, ColumnSampler};
use std::sync::Arc;

/// The first block of the set on top, the second below it.
struct Ground {
    block: ChannelId<u16>,
    top: u16,
    below: u16,
    /// The tiles on top of the first block and at its sides.
    tiles: [u32; 2],
    /// `None` is flat.
    seed: Option<u64>,
}

impl VoxelSetup {
    /// Level ground: the first block of the set is on top, and the second
    /// below it.
    pub fn with_flat_ground(self) -> Self {
        self.with_ground(None)
    }

    /// Rolling hills of the first two blocks. The same `seed` is the same
    /// land, always.
    pub fn with_hills(self, seed: u64) -> Self {
        self.with_ground(Some(seed))
    }

    fn with_ground(self, seed: Option<u64>) -> Self {
        let last = (self.blocks.len() as u16).saturating_sub(1);
        let top = 1.min(last);
        let tiles = self.blocks.catalog.get(top).map(|b| b.materials);
        let tiles = tiles.unwrap_or_default();
        let source = Arc::new(Ground {
            block: self.channels.block,
            top,
            below: 2.min(last),
            tiles: [Face::PosY, Face::PosX].map(|f| tiles[f as usize]),
            seed,
        });
        Self {
            source: Some(source.clone()),
            far: Some(FarGround::Heights(source)),
            ..self
        }
    }
}

impl ColumnSampler for Ground {
    fn sample(&self, x: i32, z: i32, step: i32) -> Column {
        Column {
            height: self.height(x + step / 2, z + step / 2) - 1,
            top: self.tiles[0],
            side: self.tiles[1],
        }
    }
}

/// How thick the layer of the first block is.
const TOPSOIL: i32 = 3;

impl Ground {
    /// The first cell above the ground.
    fn height(&self, x: i32, z: i32) -> i32 {
        let Some(seed) = self.seed else { return 0 };
        let mut height = 0.0;
        for (i, (size, rise)) in [(128, 26.0), (48, 10.0), (14, 2.5)].into_iter().enumerate() {
            let corner = |x: i32, z: i32| {
                let mut h = seed ^ (i as u64) << 60;
                for v in [x, z] {
                    h = (h ^ v as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                    h ^= h >> 29;
                }
                (h >> 40) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
            };
            let (cx, cz) = (x.div_euclid(size), z.div_euclid(size));
            let smooth = |v: i32| {
                let t = (v.rem_euclid(size) as f32 + 0.5) / size as f32;
                t * t * (3.0 - 2.0 * t)
            };
            let (tx, tz) = (smooth(x), smooth(z));
            let near = corner(cx, cz) * (1.0 - tx) + corner(cx + 1, cz) * tx;
            let far = corner(cx, cz + 1) * (1.0 - tx) + corner(cx + 1, cz + 1) * tx;
            height += (near * (1.0 - tz) + far * tz) * rise;
        }
        height.round() as i32
    }
}

impl VoxelSource<Cube16> for Ground {
    fn generate(&self, schema: &Schema, at: IVec3, _: u32, chunk: &mut Chunk<Cube16>) {
        let corner = at * EDGE;
        let heights: Vec<i32> = (0..EDGE * EDGE)
            .map(|i| self.height(corner.x + i % EDGE, corner.z + i / EDGE) - corner.y)
            .collect();
        if heights.iter().all(|h| *h <= 0) {
            return;
        }
        if heights.iter().all(|h| *h - TOPSOIL >= EDGE) {
            chunk.fill(self.block, self.below);
            return;
        }
        let cells: Vec<u16> = (0..Cube16::VOLUME)
            .map(|i| {
                let cell = Cube16::local(i).as_ivec3();
                match heights[(cell.x + cell.z * EDGE) as usize] - cell.y {
                    ..=0 => quasar_voxel::AIR,
                    1..=TOPSOIL => self.top,
                    _ => self.below,
                }
            })
            .collect();
        chunk.write_all(schema, self.block, &cells);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::BlockSet;

    /// Worlds that games saved must not change.
    #[test]
    fn hills_are_the_same_for_ever() {
        let far = VoxelSetup::new(BlockSet::new()).with_hills(7).far.unwrap();
        let FarGround::Heights(ground) = far else {
            panic!("it has heights");
        };
        let places = [(0, 0), (40, -7), (-300, 1000), (123_456, -98_765)];
        let heights = places.map(|(x, z)| ground.sample(x, z, 1).height);
        assert_eq!(heights, [2, 2, 0, 10]);
    }
}
