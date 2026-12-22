//! Light per cell for one chunk, ready for a renderer.
use quasar_math::IVec3;

/// The light in the cells of a chunk and of those one cell around it, one
/// word per cell. `quasar-render-voxel` draws a chunk's geometry with it
/// (`VoxelRenderer::set_chunk_light`), so that light can change without the
/// geometry being made again.
///
/// A word holds red, green, blue and sky light in 7 bits each, from the
/// lowest, and a top bit for cells that light doesn't get into (which
/// faces don't take light from). Cells are in `x`, `y`, `z` order, `x`
/// fastest, from `(-1, -1, -1)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LightBrick {
    edge: u32,
    words: Vec<u32>,
}

impl LightBrick {
    /// The bit of a cell that light doesn't get into.
    pub const BLOCKED: u32 = 1 << 31;

    /// The light around a chunk of `edge` cells. `light` gives each cell's
    /// word ([`pack`](Self::pack)), for cells from -1 to `edge`.
    pub fn from_fn(edge: u32, mut light: impl FnMut(IVec3) -> u32) -> Self {
        let mut words = Vec::with_capacity(Self::len(edge));
        let cells = -1..=edge as i32;
        for z in cells.clone() {
            for y in cells.clone() {
                words.extend(cells.clone().map(|x| light(IVec3::new(x, y, z))));
            }
        }
        Self { edge, words }
    }

    /// The same light (a word) in every cell.
    pub fn uniform(edge: u32, light: u32) -> Self {
        Self {
            edge,
            words: vec![light; Self::len(edge)],
        }
    }

    /// Red, green, blue and sky light of a cell, out of `max`, as a word.
    #[inline]
    pub fn pack(levels: [u8; 4], max: u8, blocked: bool) -> u32 {
        let max = u32::from(max.max(1));
        let bits = |i: usize| ((u32::from(levels[i]).min(max) * 127 + max / 2) / max) << (7 * i);
        let light = bits(0) | bits(1) | bits(2) | bits(3);
        if blocked {
            light | Self::BLOCKED
        } else {
            light
        }
    }

    /// Words for a chunk of `edge` cells.
    pub const fn len(edge: u32) -> usize {
        let side = edge as usize + 2;
        side * side * side
    }

    /// Cells along the chunk's edge, without those around it.
    pub fn edge(&self) -> u32 {
        self.edge
    }
    pub fn words(&self) -> &[u32] {
        &self.words
    }
    /// The word of a cell from -1 to `edge` on each axis.
    pub fn at(&self, cell: IVec3) -> u32 {
        let side = self.edge as i32 + 2;
        let c = cell + 1;
        self.words[(c.x + (c.y + c.z * side) * side) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_stored_x_first_with_one_around() {
        let brick = LightBrick::from_fn(4, |c| (c.x + 1 + (c.y + 1) * 10 + (c.z + 1) * 100) as u32);
        assert_eq!(brick.words().len(), LightBrick::len(4));
        assert_eq!(brick.at(IVec3::new(-1, -1, -1)), 0);
        assert_eq!(brick.at(IVec3::new(4, 0, 2)), 315);
        assert_eq!(&brick.words()[..3], &[0, 1, 2]);
    }

    #[test]
    fn levels_keep_their_share_of_the_brightest() {
        let word = LightBrick::pack([15, 0, 7, 3], 15, true);
        assert_eq!(word & 127, 127);
        assert_eq!((word >> 7) & 127, 0);
        assert_eq!((word >> 14) & 127, 59);
        assert_eq!((word >> 21) & 127, 25);
        assert_ne!(word & LightBrick::BLOCKED, 0);
        assert_eq!(LightBrick::pack([255; 4], 255, false), (1 << 28) - 1);
    }
}
