//! Deterministic procedural terrain: rolling hills, beaches, caves and trees.
use crate::content::Blocks;
use quasar_core::noise::{Fractal, Noise};
use quasar_math::IVec3;
use quasar_voxel::{AIR, ChannelId, Chunk, ChunkLayout, Cube16, Schema, VoxelSource};

/// World height in chunks (16 blocks each) of the classic shape.
pub const HEIGHT_CHUNKS: i32 = 5;
/// The top of the classic world (exclusive).
pub const WORLD_TOP: i32 = HEIGHT_CHUNKS * 16;

/// How tall the world is and where its surface sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// World height in chunks (16 blocks each).
    pub height_chunks: i32,
    /// Lowest surface height before relief is added.
    pub base: i32,
    /// Sea level: ground at or below `sea + 1` is beach.
    pub sea: i32,
    /// Relief multiplier for the rolling hills.
    pub relief: f32,
    /// Height of the extra mountain layer (0 = none).
    pub mountains: f32,
    /// Ore seams only form at or below this height.
    pub ore_top: i32,
}

impl Shape {
    /// The small default world: 80 blocks tall, hills around y 20-40.
    pub const fn classic() -> Self {
        Self {
            height_chunks: HEIGHT_CHUNKS,
            base: 20,
            sea: 26,
            relief: 1.0,
            mountains: 0.0,
            ore_top: 18,
        }
    }

    /// A MattMC-sized world (`--tall`): 384 blocks (24 chunks) tall like a
    /// Minecraft 1.18+ world, a deep stone layer with caves and ore under
    /// hills around y 64-105 and mountains up to about y 200.
    pub const fn tall() -> Self {
        Self {
            height_chunks: 24,
            base: 64,
            sea: 70,
            relief: 2.0,
            mountains: 95.0,
            ore_top: 56,
        }
    }

    /// The top of the world (exclusive).
    pub const fn top(&self) -> i32 {
        self.height_chunks * 16
    }
}

impl Default for Shape {
    fn default() -> Self {
        Self::classic()
    }
}

#[derive(Clone)]
pub struct Terrain {
    pub seed: u64,
    pub block: ChannelId<u16>,
    pub blocks: Blocks,
    pub shape: Shape,
}

fn seed32(seed: u64) -> u32 {
    quasar_core::noise::hash_u64(seed) as u32
}

fn hash2(seed: u64, x: i32, z: i32) -> u32 {
    quasar_core::noise::hash2(seed32(seed), x, z)
}

fn hash3(seed: u64, p: IVec3) -> u32 {
    quasar_core::noise::hash3(seed32(seed), p.x, p.y, p.z)
}

/// Value noise in `[0, 1]` on a lattice of `scale` blocks.
fn noise(seed: u64, x: f32, z: f32, scale: f32) -> f32 {
    Noise::new(seed).value2(x / scale, z / scale)
}

impl Terrain {
    pub fn height(&self, x: i32, z: i32) -> i32 {
        let (x, z) = (x as f32, z as f32);
        let shape = &self.shape;
        let hills = noise(self.seed, x, z, 48.0) * 14.0
            + noise(self.seed ^ 1, x, z, 17.0) * 5.0
            + noise(self.seed ^ 2, x, z, 6.0) * 1.5;
        let mut height = shape.base as f32 + hills * shape.relief;
        if shape.mountains > 0.0 {
            // Broad ranges: zero over most of the map, rising smoothly to
            // `mountains` blocks where the low-frequency noise peaks.
            let n = noise(self.seed ^ 0x6d, x, z, 220.0);
            let t = ((n - 0.55) / 0.45).clamp(0.0, 1.0);
            let ridge = noise(self.seed ^ 0x6e, x, z, 31.0);
            height += t * t * (3.0 - 2.0 * t) * shape.mountains * (0.75 + 0.25 * ridge);
        }
        (height as i32).min(shape.top() - 10)
    }
    fn cave(&self, p: IVec3, surface: i32) -> bool {
        if p.y < 3 || p.y > surface - 4 {
            return false;
        }
        let worm = noise(
            self.seed ^ 77,
            p.x as f32 + p.y as f32 * 1.7,
            p.z as f32 - p.y as f32 * 1.3,
            11.0,
        );
        (worm - 0.5).abs() < 0.035
    }
    /// Crystal seams: thin sheets where 3D fractal noise crosses zero,
    /// only well below the surface.
    fn ore(&self, p: IVec3) -> bool {
        if p.y > self.shape.ore_top {
            return false;
        }
        let n = Noise::new(self.seed ^ 0x0e5).fbm3(
            p.x as f32,
            p.y as f32 * 1.6,
            p.z as f32,
            Fractal::new(0.045, 3),
        );
        n.abs() < 0.035
    }
    fn tree_at(&self, x: i32, z: i32) -> Option<i32> {
        let h = self.height(x, z);
        (h > self.shape.sea + 1 && hash2(self.seed ^ 0x7ee, x, z).is_multiple_of(61)).then_some(h)
    }
    /// The block at a world cell.
    pub fn block_at(&self, p: IVec3) -> u16 {
        let b = &self.blocks;
        let h = self.height(p.x, p.z);
        if p.y <= h {
            if self.cave(p, h) {
                return AIR;
            }
            let beach = h <= self.shape.sea + 1;
            return if p.y == h {
                if beach { b.sand } else { b.grass }
            } else if p.y > h - 4 {
                if beach { b.sand } else { b.dirt }
            } else if self.ore(p) {
                b.ore
            } else {
                b.stone
            };
        }
        for dz in -2..=2 {
            for dx in -2..=2 {
                let (tx, tz) = (p.x + dx, p.z + dz);
                if let Some(ground) = self.tree_at(tx, tz) {
                    let trunk = 4 + (hash2(self.seed ^ 5, tx, tz) % 2) as i32;
                    if let Some(block) = tree_cell(self.seed, p, tx, tz, ground, trunk, b) {
                        return block;
                    }
                }
            }
        }
        AIR
    }
}

/// Trees: trunks of 4-5 logs with a leaf canopy.
fn tree_cell(
    seed: u64,
    p: IVec3,
    tx: i32,
    tz: i32,
    ground: i32,
    trunk: i32,
    b: &Blocks,
) -> Option<u16> {
    let (dx, dz) = (p.x - tx, p.z - tz);
    let top = ground + trunk;
    let dy = p.y - ground;
    if dx == 0 && dz == 0 && dy >= 1 && dy <= trunk {
        return Some(b.log);
    }
    let radius = if p.y >= top { 1 } else { 2 };
    if p.y >= top - 1 && p.y <= top + 1 && dx.abs() <= radius && dz.abs() <= radius {
        let corner = dx.abs() == radius && dz.abs() == radius;
        if !corner || hash3(seed, p).is_multiple_of(3) {
            return Some(b.leaves);
        }
    }
    None
}

impl VoxelSource<Cube16> for Terrain {
    fn generate(&self, schema: &Schema, coord: IVec3, _lod: u32, chunk: &mut Chunk<Cube16>) {
        if coord.y < 0 || coord.y >= self.shape.height_chunks {
            return;
        }
        let origin = coord * 16;
        // Heights for the chunk plus a 2-block margin (tree canopies).
        let mut heights = [[0i32; 20]; 20];
        let mut max_h = i32::MIN;
        for (z, row) in heights.iter_mut().enumerate() {
            for (x, h) in row.iter_mut().enumerate() {
                *h = self.height(origin.x + x as i32 - 2, origin.z + z as i32 - 2);
                max_h = max_h.max(*h);
            }
        }
        // Fast path: chunks entirely above the highest possible tree are air.
        if origin.y > max_h + 8 {
            return;
        }
        let mut trees = Vec::new();
        for (z, row) in heights.iter().enumerate() {
            for (x, &ground) in row.iter().enumerate() {
                let (tx, tz) = (origin.x + x as i32 - 2, origin.z + z as i32 - 2);
                if ground > self.shape.sea + 1
                    && hash2(self.seed ^ 0x7ee, tx, tz).is_multiple_of(61)
                {
                    trees.push((
                        tx,
                        tz,
                        ground,
                        4 + (hash2(self.seed ^ 5, tx, tz) % 2) as i32,
                    ));
                }
            }
        }
        let b = &self.blocks;
        let mut values = vec![AIR; Cube16::VOLUME];
        for (i, v) in values.iter_mut().enumerate() {
            let local = Cube16::local(i).as_ivec3();
            let p = origin + local;
            let h = heights[local.z as usize + 2][local.x as usize + 2];
            *v = if p.y <= h {
                let beach = h <= self.shape.sea + 1;
                if self.cave(p, h) {
                    AIR
                } else if p.y == h {
                    if beach { b.sand } else { b.grass }
                } else if p.y > h - 4 {
                    if beach { b.sand } else { b.dirt }
                } else if self.ore(p) {
                    b.ore
                } else {
                    b.stone
                }
            } else {
                trees
                    .iter()
                    .find_map(|&(tx, tz, ground, trunk)| {
                        tree_cell(self.seed, p, tx, tz, ground, trunk, b)
                    })
                    .unwrap_or(AIR)
            };
        }
        chunk.write_all(schema, self.block, &values);
    }
}

/// Far terrain columns: the surface height at the cell's centre, grass or
/// sand on top, as the near terrain generates it (caves and trees left out).
impl quasar_voxel_mesh::ColumnSampler for Terrain {
    fn sample(&self, x: i32, z: i32, step: i32) -> quasar_voxel_mesh::Column {
        use crate::content::tex;
        let h = self.height(x + step / 2, z + step / 2);
        let beach = h <= self.shape.sea + 1;
        quasar_voxel_mesh::Column {
            height: h,
            top: if beach { tex::SAND } else { tex::GRASS_TOP },
            side: if beach {
                tex::SAND
            } else if step == 1 {
                tex::GRASS_SIDE
            } else {
                tex::DIRT
            },
        }
    }
}

/// Layered far columns (`--far-layered`): the ground as one span and, at
/// fine levels, tree crowns as leaf spans floating over it, with the trunk
/// as its own span under the crown's centre.
impl quasar_voxel_mesh::LayerSampler for Terrain {
    fn sample(&self, x: i32, z: i32, step: i32, out: &mut Vec<quasar_voxel_mesh::Segment>) {
        use crate::content::tex;
        use quasar_voxel_mesh::{ColumnSampler, Segment};
        let ground = ColumnSampler::sample(self, x, z, step);
        out.push(Segment {
            bottom: 0,
            top: ground.height,
            top_material: ground.top,
            side_material: ground.side,
            bottom_material: tex::STONE,
        });
        if step > 2 {
            return;
        }
        let (cx, cz) = (x + step / 2, z + step / 2);
        for dz in -2..=2 {
            for dx in -2..=2 {
                let (tx, tz) = (cx + dx, cz + dz);
                let Some(base) = self.tree_at(tx, tz) else {
                    continue;
                };
                let top = base + 4 + (hash2(self.seed ^ 5, tx, tz) % 2) as i32;
                if (dx, dz) == (0, 0) {
                    out.push(Segment {
                        bottom: base + 1,
                        top: top - 2,
                        top_material: tex::LOG_TOP,
                        side_material: tex::LOG_SIDE,
                        bottom_material: tex::LOG_TOP,
                    });
                }
                if dx.abs() <= 2 && dz.abs() <= 2 {
                    let crown = if dx.abs() <= 1 && dz.abs() <= 1 {
                        top + 1
                    } else {
                        top
                    };
                    out.push(Segment::solid(top - 1, crown, tex::LEAVES));
                }
                return;
            }
        }
    }
}
