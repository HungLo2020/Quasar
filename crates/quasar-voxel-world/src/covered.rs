//! What other grids put into a grid's cells, for its light.
use crate::light::LightKind;
use quasar_math::IVec3;
use quasar_voxel::{ChunkLayout, Cube16, FxHashMap, GridId};

/// What something that is not in the grid does to light in one of its
/// cells: a wall of a ship there, or its lamp.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CoveredCell {
    /// As [`LightProperties::opacity`](crate::LightProperties::opacity), for
    /// block light channels 0, 1 and 2 (further ones as 2) and sky light.
    pub opacity: [u8; 4],
    /// As [`LightProperties::emission`](crate::LightProperties::emission),
    /// for channels 0, 1 and 2.
    pub emission: [u8; 3],
}

/// The place of a kind of light in [`CoveredCell::opacity`].
pub(crate) fn slot(light: LightKind) -> usize {
    match light {
        LightKind::Block(channel) => channel.min(2),
        LightKind::Sky => 3,
    }
}

impl CoveredCell {
    /// Both at once: whichever stops or gives more.
    pub fn and(self, other: Self) -> Self {
        Self {
            opacity: std::array::from_fn(|i| self.opacity[i].max(other.opacity[i])),
            emission: std::array::from_fn(|i| self.emission[i].max(other.emission[i])),
        }
    }
    pub fn opacity(&self, light: LightKind) -> u8 {
        self.opacity[slot(light)]
    }
    pub fn emission(&self, light: LightKind) -> u8 {
        match light {
            LightKind::Block(channel) => self.emission[channel.min(2)],
            LightKind::Sky => 0,
        }
    }
}

/// Finds a [`CoveredCell`] by a small number. There are few different ones:
/// about one for each kind of block.
#[derive(Clone, Debug, Default)]
struct Palette {
    cells: Vec<CoveredCell>,
    numbers: FxHashMap<CoveredCell, u16>,
}

impl Palette {
    /// `None` when there are no numbers left.
    fn number(&mut self, cell: CoveredCell) -> Option<u16> {
        if let Some(n) = self.numbers.get(&cell) {
            return Some(*n);
        }
        let n = u16::try_from(self.cells.len()).ok()?;
        self.cells.push(cell);
        self.numbers.insert(cell, n);
        Some(n)
    }
}

#[derive(Clone)]
struct Chunk {
    /// The number of what is there, and how many grids cover the cell.
    cells: Box<[(u16, u16)]>,
    used: u32,
}

/// The cells of a grid that others cover, for its light rules: they add the
/// opacity and emission found [here](Self::get) to those of the block in the
/// cell. A [`LightEngine`](crate::LightEngine) does so by itself.
///
/// [`light_grids`](crate::grid_light::light_grids) keeps it up to date for
/// moving grids. A game can also [`cover`](Self::cover) cells itself, for
/// something that is no grid at all, such as a large door or a creature
/// that glows.
#[derive(Clone, Default)]
pub struct LightOverlay {
    chunks: FxHashMap<IVec3, Chunk>,
    owners: FxHashMap<GridId, FxHashMap<IVec3, CoveredCell>>,
    palette: Palette,
}

impl std::fmt::Debug for LightOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cells: usize = self.owners.values().map(|c| c.len()).sum();
        f.debug_struct("LightOverlay")
            .field("owners", &self.owners.len())
            .field("cells", &cells)
            .finish_non_exhaustive()
    }
}

impl LightOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether nothing is covered.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Whether any of the 16x16x16 cells around `cell` (the cube at a
    /// multiple of 16) is covered.
    pub fn is_near(&self, cell: IVec3) -> bool {
        self.chunks.contains_key(&Cube16::chunk_of(cell))
    }

    /// What covers `cell`, everything together.
    #[inline]
    pub fn get(&self, cell: IVec3) -> Option<CoveredCell> {
        if self.chunks.is_empty() {
            return None;
        }
        let chunk = self.chunks.get(&Cube16::chunk_of(cell))?;
        let (number, count) = chunk.cells[Cube16::index_of(Cube16::local_of(cell))];
        (count > 0).then(|| self.palette.cells[usize::from(number)])
    }

    /// The covered cells that give off light, sorted.
    pub fn emitters(&self) -> Vec<IVec3> {
        let mut cells: Vec<IVec3> = self
            .owners
            .values()
            .flatten()
            .filter(|(_, c)| c.emission != [0; 3])
            .map(|(at, _)| *at)
            .collect();
        sort(&mut cells);
        cells
    }

    /// Makes `cells` all that `owner` covers. Returns the cells where that
    /// changes anything, sorted: relight those.
    pub fn cover(&mut self, owner: GridId, cells: FxHashMap<IVec3, CoveredCell>) -> Vec<IVec3> {
        let old = if cells.is_empty() {
            self.owners.remove(&owner)
        } else {
            self.owners.insert(owner, cells)
        }
        .unwrap_or_default();
        let new = self.owners.get(&owner);
        let mut touched: Vec<(IVec3, bool, bool)> = Vec::new();
        for (at, was) in &old {
            let is = new.and_then(|n| n.get(at));
            if is != Some(was) {
                touched.push((*at, true, is.is_some()));
            }
        }
        for at in new.into_iter().flatten().map(|(at, _)| at) {
            if !old.contains_key(at) {
                touched.push((*at, false, true));
            }
        }
        let mut changed: Vec<IVec3> = Vec::new();
        for (at, was, is) in touched {
            if self.recount(owner, at, was, is) {
                changed.push(at);
            }
        }
        sort(&mut changed);
        changed
    }

    /// Takes away all that `owner` covers. Returns the cells that changed.
    pub fn uncover(&mut self, owner: GridId) -> Vec<IVec3> {
        self.cover(owner, FxHashMap::default())
    }

    /// Works out what is in a cell that `owner` covered (`was`) or covers
    /// now (`is`). Returns whether it is something else than before.
    fn recount(&mut self, owner: GridId, at: IVec3, was: bool, is: bool) -> bool {
        let before = self.get(at);
        let place = Cube16::chunk_of(at);
        let index = Cube16::index_of(Cube16::local_of(at));
        let count = |chunk: &Chunk| chunk.cells[index].1;
        let others = self.chunks.get(&place).map_or(0, count) - u16::from(was);
        let mine = self.owners.get(&owner).and_then(|c| c.get(&at)).copied();
        let now = if others == 0 {
            mine
        } else {
            // Rare: two grids in the same cell.
            let all = self.owners.values().filter_map(|c| c.get(&at).copied());
            all.reduce(CoveredCell::and)
        };
        if let Some(now) = now {
            let number = self.number(now);
            let chunk = self.chunks.entry(place).or_insert_with(|| Chunk {
                cells: vec![(0, 0); Cube16::VOLUME].into(),
                used: 0,
            });
            chunk.used += u32::from(others == 0 && !was);
            chunk.cells[index] = (number, others + u16::from(is));
        } else if let Some(chunk) = self.chunks.get_mut(&place) {
            chunk.cells[index] = (0, 0);
            chunk.used -= 1;
            if chunk.used == 0 {
                self.chunks.remove(&place);
            }
        }
        now != before
    }

    fn number(&mut self, cell: CoveredCell) -> u16 {
        if let Some(n) = self.palette.number(cell) {
            return n;
        }
        // Full of what isn't there any more: number the cells again.
        let old = std::mem::take(&mut self.palette);
        for chunk in self.chunks.values_mut() {
            for (number, count) in chunk.cells.iter_mut().filter(|c| c.1 > 0) {
                debug_assert!(*count > 0);
                let cell = old.cells[usize::from(*number)];
                *number = self.palette.number(cell).unwrap_or(0);
            }
        }
        self.palette.number(cell).unwrap_or(0)
    }
}

/// Sorts cells by x, then y, then z, each once.
pub(crate) fn sort(cells: &mut Vec<IVec3>) {
    cells.sort_unstable_by_key(|c| (c.x, c.y, c.z));
    cells.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(opacity: u8, emission: u8) -> CoveredCell {
        CoveredCell {
            opacity: [opacity; 4],
            emission: [emission; 3],
        }
    }

    fn cells(list: &[(i32, CoveredCell)]) -> FxHashMap<IVec3, CoveredCell> {
        list.iter()
            .map(|(x, c)| (IVec3::new(*x, 0, 0), *c))
            .collect()
    }

    #[test]
    fn only_cells_that_change_are_reported() {
        let mut overlay = LightOverlay::new();
        let (wall, lamp) = (cell(15, 0), cell(0, 12));
        let (a, b) = (GridId(1), GridId(2));
        let x = |list: &[i32]| -> Vec<IVec3> { list.iter().map(|x| IVec3::X * *x).collect() };
        assert_eq!(
            overlay.cover(a, cells(&[(0, wall), (20, lamp)])),
            x(&[0, 20])
        );
        assert_eq!(
            overlay.cover(a, cells(&[(0, wall), (21, lamp)])),
            x(&[20, 21])
        );
        assert!(overlay.is_near(IVec3::X * 31) && !overlay.is_near(IVec3::X * 32));
        // The other grid's wall is there already.
        assert_eq!(overlay.cover(b, cells(&[(0, wall), (21, wall)])), x(&[21]));
        assert_eq!(overlay.get(IVec3::X * 21), Some(cell(15, 12)));
        assert_eq!(overlay.emitters(), x(&[21]));
        assert_eq!(overlay.uncover(a), x(&[21]));
        assert_eq!(overlay.get(IVec3::ZERO), Some(wall));
        assert_eq!(overlay.uncover(b), x(&[0, 21]));
        assert!(overlay.is_empty());
        assert_eq!(overlay.uncover(b), []);
    }
}
