//! Voxel structures: small hand-made block arrangements (a hut, a tree, a
//! ruin) that a game stamps into its world, saved as JSON.
//!
//! Blocks are named, not numbered, so a structure survives content packs
//! that renumber blocks; the game maps names to its own IDs when it stamps
//! one. Cells are relative to the structure's origin. The file lists
//! `[x, y, z, palette index]` sorted by position, so saving is
//! deterministic and diffs stay small. A turned block has a fifth number,
//! its [`Orientation`].
//!
//! ```
//! use quasar_voxel_world::structure::Structure;
//! let mut hut = Structure::new("hut");
//! hut.fill([0, 0, 0], [2, 0, 2], Some("planks")).unwrap();
//! hut.set([1, 1, 1], Some("lamp")).unwrap();
//! let text = hut.to_json();
//! assert_eq!(Structure::from_json(&text).unwrap(), hut);
//! assert_eq!(hut.get([1, 1, 1]), Some("lamp"));
//! ```
use quasar_math::IVec3;
use quasar_voxel::{Face, Orientation};
use serde::Deserialize;
use std::collections::BTreeMap;

/// The largest number of cells one `fill` may touch.
pub const MAX_FILL: u64 = 1 << 20;

/// How many cells the box between two corners has, both included.
pub fn cells_in(a: Cell, b: Cell) -> u64 {
    let sizes = a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(b)) + 1);
    sizes.fold(1, u64::saturating_mul)
}

/// The file format version this module writes.
pub const FORMAT: u32 = 1;

/// A cell position relative to the structure's origin.
pub type Cell = [i32; 3];

#[derive(Deserialize)]
struct File {
    format: u32,
    name: String,
    palette: Vec<String>,
    blocks: Vec<Vec<i32>>,
}

/// See the module docs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Structure {
    pub name: String,
    cells: BTreeMap<Cell, String>,
    /// How the blocks that are turned are turned.
    turns: BTreeMap<Cell, Orientation>,
}

impl Structure {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cells: BTreeMap::new(),
            turns: BTreeMap::new(),
        }
    }

    /// Parses a structure file, rejecting unknown versions, bad palette
    /// indices, empty names and duplicate cells.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let file: File = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if file.format != FORMAT {
            return Err(format!("unsupported structure format {}", file.format));
        }
        if file.palette.iter().any(|b| b.is_empty()) {
            return Err("empty block name in the palette".into());
        }
        let mut cells = BTreeMap::new();
        let mut turns = BTreeMap::new();
        for entry in file.blocks {
            let (x, y, z, i, turn) = match entry[..] {
                [x, y, z, i] => (x, y, z, i, 0),
                [x, y, z, i, turn] => (x, y, z, i, turn),
                _ => return Err(format!("{entry:?} is not [x, y, z, block]")),
            };
            let turn = u8::try_from(turn)
                .ok()
                .map(Orientation)
                .filter(|o| o.is_valid())
                .ok_or_else(|| format!("a block cannot be turned by {turn} (0 to 23)"))?;
            if turn != Orientation::default() {
                turns.insert([x, y, z], turn);
            }
            let block = usize::try_from(i)
                .ok()
                .and_then(|i| file.palette.get(i))
                .ok_or_else(|| format!("palette index {i} out of range"))?;
            if cells.insert([x, y, z], block.clone()).is_some() {
                return Err(format!("cell [{x}, {y}, {z}] listed twice"));
            }
        }
        Ok(Self {
            name: file.name,
            cells,
            turns,
        })
    }

    /// The file text (pretty JSON, one block per line, trailing newline).
    pub fn to_json(&self) -> String {
        let mut palette: Vec<String> = self.cells.values().cloned().collect();
        palette.sort();
        palette.dedup();
        let index = |b: &str| palette.binary_search_by(|p| p.as_str().cmp(b)).unwrap() as i32;
        let blocks: Vec<String> = self
            .cells
            .iter()
            .map(|(c, b)| {
                let turn = self.turns.get(c);
                let turn = turn.map_or(String::new(), |o| format!(", {}", o.0));
                format!("    [{}, {}, {}, {}{turn}]", c[0], c[1], c[2], index(b))
            })
            .collect();
        let mut out = String::new();
        let palette = palette
            .iter()
            .map(|b| serde_json::to_string(b).unwrap())
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "{{\n  \"format\": {FORMAT},\n  \"name\": {},\n  \"palette\": [{palette}],\n",
            serde_json::to_string(&self.name).unwrap(),
        ));
        if blocks.is_empty() {
            out.push_str("  \"blocks\": []\n}\n");
        } else {
            out.push_str("  \"blocks\": [\n");
            out.push_str(&blocks.join(",\n"));
            out.push_str("\n  ]\n}\n");
        }
        out
    }

    /// The block at `cell`, or none for air.
    pub fn get(&self, cell: Cell) -> Option<&str> {
        self.cells.get(&cell).map(String::as_str)
    }

    /// Sets `cell` to `block` (none is air); returns what was there.
    pub fn set(&mut self, cell: Cell, block: Option<&str>) -> Result<Option<String>, String> {
        if block != Some("") {
            self.turns.remove(&cell);
        }
        match block {
            Some("") => Err("empty block name".into()),
            Some(b) => Ok(self.cells.insert(cell, b.to_owned())),
            None => Ok(self.cells.remove(&cell)),
        }
    }

    /// How the block at `cell` is turned.
    pub fn orientation(&self, cell: Cell) -> Orientation {
        self.turns.get(&cell).copied().unwrap_or_default()
    }

    /// Turns the block at `cell`. Does nothing to air.
    pub fn turn(&mut self, cell: Cell, orientation: Orientation) {
        if !self.cells.contains_key(&cell) || orientation == Orientation::default() {
            self.turns.remove(&cell);
        } else {
            self.turns.insert(cell, orientation);
        }
    }

    /// All of it turned about the vertical axis, by quarters of a full
    /// turn. Its lowest corner stays where it is.
    pub fn turned(&self, quarters: u32) -> Self {
        let quarter = Orientation::from_up_forward(Face::PosY, Face::PosX).expect("a turn");
        let mut turn = Orientation::default();
        for _ in 0..quarters % 4 {
            turn = quarter.compose(turn);
        }
        let mut out = Self::new(self.name.clone());
        for (cell, block) in self.cells() {
            let at = turn.rotate(IVec3::from(cell)).to_array();
            out.cells.insert(at, block.to_owned());
            out.turn(at, turn.compose(self.orientation(cell)));
        }
        let (Some((from, _)), Some((to, _))) = (out.bounds(), self.bounds()) else {
            return out;
        };
        let moved = |c: Cell| std::array::from_fn(|i| c[i] - from[i] + to[i]);
        out.cells = out.cells.into_iter().map(|(c, b)| (moved(c), b)).collect();
        out.turns = out.turns.into_iter().map(|(c, o)| (moved(c), o)).collect();
        out
    }

    /// Sets every cell in the box from `a` to `b` (inclusive, any corner
    /// order); returns each changed cell with what was there before.
    #[allow(clippy::type_complexity)]
    pub fn fill(
        &mut self,
        a: Cell,
        b: Cell,
        block: Option<&str>,
    ) -> Result<Vec<(Cell, Option<String>)>, String> {
        if block == Some("") {
            return Err("empty block name".into());
        }
        let min = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
        let max = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
        let count = cells_in(min, max);
        if count > MAX_FILL {
            return Err(format!("fill of {count} cells is over {MAX_FILL}"));
        }
        let mut changed = Vec::new();
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let c = [x, y, z];
                    if self.get(c) != block {
                        changed.push((c, self.set(c, block)?));
                    }
                }
            }
        }
        Ok(changed)
    }

    /// Solid cells in position order.
    pub fn cells(&self) -> impl Iterator<Item = (Cell, &str)> {
        self.cells.iter().map(|(c, b)| (*c, b.as_str()))
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The smallest box holding every solid cell (inclusive corners).
    pub fn bounds(&self) -> Option<(Cell, Cell)> {
        let mut it = self.cells.keys();
        let first = *it.next()?;
        Some(it.fold((first, first), |(lo, hi), c| {
            (
                [lo[0].min(c[0]), lo[1].min(c[1]), lo[2].min(c[2])],
                [hi[0].max(c[0]), hi[1].max(c[1]), hi[2].max(c[2])],
            )
        }))
    }

    /// Block names used, sorted.
    pub fn palette(&self) -> Vec<&str> {
        let mut p: Vec<&str> = self.cells.values().map(String::as_str).collect();
        p.sort();
        p.dedup();
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_keeps_the_corner_and_turns_each_block() {
        let mut s = Structure::new("row");
        s.fill([2, 1, 3], [4, 1, 3], Some("stone")).unwrap();
        s.set([4, 2, 3], Some("stairs")).unwrap();
        let turned = s.turned(1);
        assert_eq!(turned.bounds(), Some(([2, 1, 3], [2, 2, 5])));
        assert_eq!(turned.len(), s.len());
        let stairs = turned.cells().find(|c| c.1 == "stairs").unwrap().0;
        assert_ne!(turned.orientation(stairs), Orientation::default());
        let text = turned.to_json();
        assert_eq!(Structure::from_json(&text).unwrap(), turned);
        assert_eq!(turned.turned(3), s);
        assert_eq!(s.turned(4), s);
        // Another block in its place is not turned.
        let mut other = turned.clone();
        other.set(stairs, Some("stone")).unwrap();
        assert_eq!(other.orientation(stairs), Orientation::default());
    }

    #[test]
    fn a_box_too_large_to_count_is_refused() {
        let far = i32::MAX;
        assert_eq!(cells_in([0; 3], [far, far, 3]), u64::MAX);
        assert_eq!(cells_in([2, 0, 0], [1, 3, 0]), 8);
        assert!(
            Structure::new("t")
                .fill([0; 3], [far, far, 3], None)
                .is_err()
        );
    }

    #[test]
    fn fill_reports_what_it_replaced_and_files_are_canonical() {
        let mut s = Structure::new("t");
        s.set([0, 0, 0], Some("stone")).unwrap();
        let changed = s.fill([1, 0, 0], [0, 0, 0], Some("dirt")).unwrap();
        assert_eq!(
            changed,
            vec![([0, 0, 0], Some("stone".into())), ([1, 0, 0], None)]
        );
        assert_eq!(s.fill([0, 0, 0], [1, 0, 0], Some("dirt")).unwrap(), vec![]);
        let text = s.to_json();
        assert_eq!(Structure::from_json(&text).unwrap().to_json(), text);
        assert!(s.fill([0, 0, 0], [2000, 2000, 0], None).is_err());
        assert!(
            Structure::from_json(r#"{"format":1,"name":"x","palette":["a"],"blocks":[[0,0,0,1]]}"#)
                .is_err()
        );
        assert!(
            Structure::from_json(
                r#"{"format":1,"name":"x","palette":["a"],"blocks":[[0,0,0,0],[0,0,0,0]]}"#
            )
            .is_err()
        );
        assert_eq!(s.bounds(), Some(([0, 0, 0], [1, 0, 0])));
    }
}
