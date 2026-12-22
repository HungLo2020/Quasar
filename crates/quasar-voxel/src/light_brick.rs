//! Light per cell for one chunk, ready for a renderer.
use crate::ChunkLayout;
use quasar_math::{IVec3, UVec3};

/// The light in the cells of a chunk and of those one cell around it, one
/// word per cell. `quasar-render-voxel` draws a chunk's geometry with it
/// (`VoxelRenderer::set_chunk_light`), so that light can change without the
/// geometry being made again.
///
/// A word holds red, green, blue and sky light in 7 bits each, from the
/// lowest, then how open the cell is to light from outside its grid in 3
/// bits, and a top bit for cells that light doesn't get into (which faces
/// don't take light from). Cells are in `x`, `y`, `z` order, `x`
/// fastest, from `(-1, -1, -1)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LightBrick {
    edge: u32,
    words: Vec<u32>,
}

impl LightBrick {
    /// The bit of a cell that light doesn't get into.
    pub const BLOCKED: u32 = 1 << 31;
    const OPEN: u32 = 7 << 28;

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

    /// The light of a chunk from that of the 27 chunks around it (it is the
    /// one in the middle, number 13; `x` fastest). `light` gets the number
    /// of the chunk and of the cell in it.
    pub fn from_chunks<L: ChunkLayout>(mut light: impl FnMut(usize, usize) -> u32) -> Self {
        let edge = L::EDGE as u32;
        let side = |v: u32| -> (usize, u32) {
            match v {
                0 => (0, edge - 1),
                v if v > edge => (2, 0),
                v => (1, v - 1),
            }
        };
        let mut words = Vec::with_capacity(Self::len(edge));
        for z in 0..edge + 2 {
            let (dz, z) = side(z);
            for y in 0..edge + 2 {
                let (dy, y) = side(y);
                let row = (dy + dz * 3) * 3;
                let mut at = |x, chunk| light(row + chunk, L::index_of(UVec3::new(x, y, z)));
                words.push(at(edge - 1, 0));
                words.extend((0..edge).map(|x| at(x, 1)));
                words.push(at(0, 2));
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

    /// Red, green, blue and sky light of a cell, out of `max`, as a word. It
    /// is all open.
    #[inline]
    pub fn pack(levels: [u8; 4], max: u8, blocked: bool) -> u32 {
        let bits = |i: usize| Self::share(levels[i], max) << (7 * i);
        let light = bits(0) | bits(1) | bits(2) | bits(3) | Self::OPEN;
        if blocked {
            light | Self::BLOCKED
        } else {
            light
        }
    }

    /// A level out of `max`, as [`pack`](Self::pack) has it: 0 to 127.
    #[inline]
    pub const fn share(level: u8, max: u8) -> u32 {
        let max = if max == 0 { 1 } else { max as u32 };
        let level = if level as u32 > max {
            max
        } else {
            level as u32
        };
        (level * 127 + max / 2) / max
    }

    /// The word of a cell that `open` of `max` levels of light from outside
    /// the grid get to.
    #[inline]
    pub fn with_open(word: u32, open: u8, max: u8) -> u32 {
        let max = u32::from(max.max(1));
        let open = (u32::from(open).min(max) * 7 + max / 2) / max;
        word & !Self::OPEN | open << 28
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
    use crate::Cube16;

    #[test]
    fn cells_are_stored_x_first_with_one_around() {
        let brick = LightBrick::from_fn(4, |c| (c.x + 1 + (c.y + 1) * 10 + (c.z + 1) * 100) as u32);
        assert_eq!(brick.words().len(), LightBrick::len(4));
        assert_eq!(brick.at(IVec3::new(-1, -1, -1)), 0);
        assert_eq!(brick.at(IVec3::new(4, 0, 2)), 315);
        assert_eq!(&brick.words()[..3], &[0, 1, 2]);
    }

    #[test]
    fn a_brick_from_chunks_has_the_cells_beside_the_chunk() {
        let word = |c: IVec3| ((c.x + 16) + (c.y + 16) * 64 + (c.z + 16) * 4096) as u32;
        let brick = LightBrick::from_chunks::<Cube16>(|chunk, i| {
            let n = chunk as i32;
            let at = IVec3::new(n % 3, n / 3 % 3, n / 9) - 1;
            word(Cube16::origin(at) + Cube16::local(i).as_ivec3())
        });
        assert_eq!(brick, LightBrick::from_fn(16, word));
    }

    #[test]
    fn levels_keep_their_share_of_the_brightest() {
        let word = LightBrick::pack([15, 0, 7, 3], 15, true);
        assert_eq!(word & 127, 127);
        assert_eq!((word >> 7) & 127, 0);
        assert_eq!((word >> 14) & 127, 59);
        assert_eq!((word >> 21) & 127, 25);
        assert_ne!(word & LightBrick::BLOCKED, 0);
        assert_eq!(LightBrick::pack([255; 4], 255, false), (1 << 31) - 1);
        let shut = LightBrick::with_open(word, 0, 15);
        assert_eq!(shut >> 28, 8);
        assert_eq!(shut & ((1 << 28) - 1), word & ((1 << 28) - 1));
    }
}
