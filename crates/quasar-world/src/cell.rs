//! Cells, neighborhoods and the level (dimension) registry.

use serde::{Deserialize, Serialize};
use std::fmt;

/// One streaming cell: a chunk column, a 2D tile region, a voxel section or a
/// brush-world area. Cells order by `(x, y, z)`, which is the tie-break
/// order for every deterministic list this crate produces.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct Cell {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Cell {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// A chunk-column cell (Minecraft's `ChunkPos`): `y` is zero.
    pub const fn column(x: i32, z: i32) -> Self {
        Self { x, y: 0, z }
    }

    /// A 2D cell: `z` is zero.
    pub const fn planar(x: i32, y: i32) -> Self {
        Self { x, y, z: 0 }
    }

    /// The cell containing a world-space position for cells `size` units
    /// wide, flattened to the neighborhood's axes.
    pub fn containing(position: [f64; 3], size: f64, neighborhood: Neighborhood) -> Self {
        let c = |v: f64| (v / size).floor() as i32;
        let cell = Cell::new(c(position[0]), c(position[1]), c(position[2]));
        neighborhood.flatten(cell)
    }

    /// Chebyshev (chessboard) distance: the number of steps through the
    /// neighborhood between two cells.
    pub fn chebyshev(self, other: Cell) -> u32 {
        let dx = self.x.abs_diff(other.x);
        let dy = self.y.abs_diff(other.y);
        let dz = self.z.abs_diff(other.z);
        dx.max(dy).max(dz)
    }

    /// A stable 64-bit key (21 bits per axis), useful for hashing and file
    /// names. Coordinates outside +-1,048,575 wrap.
    pub fn key(self) -> u64 {
        let p = |v: i32| (v as u64) & 0x1f_ffff;
        (p(self.x) << 42) | (p(self.y) << 21) | p(self.z)
    }
}

impl fmt::Display for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{},{}", self.x, self.y, self.z)
    }
}

/// Which cells are adjacent. Steps are Chebyshev: diagonals count as one
/// step, matching Minecraft's chunk ticket propagation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Neighborhood {
    /// Columns over `x` and `z` (8 neighbors), with `y` always zero.
    #[default]
    Columns,
    /// A plane over `x` and `y` (8 neighbors), with `z` always zero.
    Plane,
    /// A volume over all three axes (26 neighbors).
    Volume,
}

impl Neighborhood {
    /// Zeroes the axes this neighborhood does not use.
    pub fn flatten(self, cell: Cell) -> Cell {
        match self {
            Neighborhood::Columns => Cell::column(cell.x, cell.z),
            Neighborhood::Plane => Cell::planar(cell.x, cell.y),
            Neighborhood::Volume => cell,
        }
    }

    /// The neighbors of `cell` in a fixed order.
    pub fn neighbors(self, cell: Cell) -> impl Iterator<Item = Cell> {
        let (ys, zs): (i32, i32) = match self {
            Neighborhood::Columns => (0, 1),
            Neighborhood::Plane => (1, 0),
            Neighborhood::Volume => (1, 1),
        };
        (-1..=1).flat_map(move |dx| {
            (-ys..=ys).flat_map(move |dy| {
                (-zs..=zs)
                    .filter(move |&dz| dx != 0 || dy != 0 || dz != 0)
                    .map(move |dz| Cell::new(cell.x + dx, cell.y + dy, cell.z + dz))
            })
        })
    }

    /// Every cell within `radius` steps of `center`, in cell order.
    pub fn within(self, center: Cell, radius: u32) -> impl Iterator<Item = Cell> {
        let r = radius as i32;
        let (ys, zs) = match self {
            Neighborhood::Columns => (0, r),
            Neighborhood::Plane => (r, 0),
            Neighborhood::Volume => (r, r),
        };
        (-r..=r).flat_map(move |dx| {
            (-ys..=ys).flat_map(move |dy| {
                (-zs..=zs).map(move |dz| Cell::new(center.x + dx, center.y + dy, center.z + dz))
            })
        })
    }
}

/// Identifies a level (dimension, map, scene world) by its registration
/// order.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct LevelId(pub u32);

/// Describes one level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelDesc {
    /// Unique name, used for save paths (`overworld`, `the_nether`,
    /// `mp_nuketown`).
    pub name: String,
    /// Cell edge length in world units.
    pub cell_size: f64,
    pub neighborhood: Neighborhood,
}

impl LevelDesc {
    pub fn new(name: impl Into<String>, cell_size: f64, neighborhood: Neighborhood) -> Self {
        Self {
            name: name.into(),
            cell_size,
            neighborhood,
        }
    }
}

/// The registry of levels. Levels are runtime data: games add them while
/// running, and ids follow registration order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Levels {
    levels: Vec<LevelDesc>,
}

impl Levels {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a level, or returns the existing id if a level with the
    /// same name exists (its description is left unchanged).
    pub fn add(&mut self, desc: LevelDesc) -> LevelId {
        if let Some(id) = self.id(&desc.name) {
            return id;
        }
        self.levels.push(desc);
        LevelId(self.levels.len() as u32 - 1)
    }

    pub fn id(&self, name: &str) -> Option<LevelId> {
        self.levels
            .iter()
            .position(|l| l.name == name)
            .map(|i| LevelId(i as u32))
    }

    pub fn get(&self, id: LevelId) -> Option<&LevelDesc> {
        self.levels.get(id.0 as usize)
    }

    pub fn iter(&self) -> impl Iterator<Item = (LevelId, &LevelDesc)> {
        self.levels
            .iter()
            .enumerate()
            .map(|(i, l)| (LevelId(i as u32), l))
    }

    pub fn len(&self) -> usize {
        self.levels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }
}
