//! Far terrain beyond the loaded area.
//!
//! [`FarSelector`] covers the ground around a camera with square heightfield
//! tiles that double in size per level, out to a fixed distance, leaving out
//! every column the game has loaded (those draw as real chunks). The tiles
//! form a quadtree: a tile splits when the camera is near it or when part of
//! it is loaded, so tiles never overlap each other or the loaded area, and
//! together they leave no holes. Level 0 tiles are one chunk column.
//!
//! Selection is deterministic (sorted sets, no hashing), so two runs with the
//! same camera and loaded set pick the same tiles.
use std::collections::BTreeSet;

/// One far-terrain tile. It covers `tile_cells << level` blocks on each side,
/// starting at block `(x, z) * (tile_cells << level)`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FarTile {
    pub level: u32,
    pub x: i32,
    pub z: i32,
}

impl FarTile {
    /// Side length in blocks.
    pub fn size(self, tile_cells: u32) -> i64 {
        i64::from(tile_cells) << self.level
    }
    /// Block coordinate of the tile's minimum corner.
    pub fn origin(self, tile_cells: u32) -> [i64; 2] {
        let s = self.size(tile_cells);
        [i64::from(self.x) * s, i64::from(self.z) * s]
    }
    /// The level 0 tiles (chunk columns) this tile covers, as a half-open
    /// range per axis.
    pub fn columns(self) -> ([i32; 2], [i32; 2]) {
        let n = 1i32 << self.level;
        ([self.x * n, self.x * n + n], [self.z * n, self.z * n + n])
    }
    fn children(self) -> [Self; 4] {
        let (l, x, z) = (self.level - 1, self.x * 2, self.z * 2);
        [
            Self { level: l, x, z },
            Self {
                level: l,
                x: x + 1,
                z,
            },
            Self {
                level: l,
                x,
                z: z + 1,
            },
            Self {
                level: l,
                x: x + 1,
                z: z + 1,
            },
        ]
    }
}

/// How far terrain is laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FarConfig {
    /// Cells per tile side; level 0 tiles are one chunk column, so this is
    /// the chunk edge.
    pub tile_cells: u32,
    /// Coarsest level.
    pub max_level: u32,
    /// Tiles of the coarsest level on each side of the camera's tile.
    pub radius: u32,
    /// A tile splits while the camera is closer than `split` tile sizes.
    pub split: f64,
}

impl Default for FarConfig {
    fn default() -> Self {
        Self {
            tile_cells: 16,
            max_level: 4,
            radius: 2,
            split: 1.5,
        }
    }
}

impl FarConfig {
    /// Far edge of the covered area, in blocks from the camera (at least).
    pub fn reach(&self) -> f64 {
        (f64::from(self.radius) * f64::from(self.tile_cells)) * f64::from(1u32 << self.max_level)
    }
}

/// Tiles to add and remove after a camera or loaded-area change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FarChanges {
    pub added: Vec<FarTile>,
    pub removed: Vec<FarTile>,
}

impl FarChanges {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// Picks far-terrain tiles and tracks which are shown.
#[derive(Clone, Debug)]
pub struct FarSelector {
    pub config: FarConfig,
    shown: BTreeSet<FarTile>,
}

impl FarSelector {
    pub fn new(config: FarConfig) -> Self {
        Self {
            config,
            shown: BTreeSet::new(),
        }
    }

    /// The tiles currently shown.
    pub fn shown(&self) -> &BTreeSet<FarTile> {
        &self.shown
    }

    /// The tiles for a camera at block `(x, z)`. `loaded(cx, cz)` says
    /// whether chunk column `(cx, cz)` draws as real chunks.
    pub fn select(&self, camera: [f64; 2], loaded: impl Fn(i32, i32) -> bool) -> BTreeSet<FarTile> {
        let c = &self.config;
        let top = (c.tile_cells as f64) * f64::from(1u32 << c.max_level);
        let (cx, cz) = (
            (camera[0] / top).floor() as i32,
            (camera[1] / top).floor() as i32,
        );
        let r = c.radius as i32;
        let mut out = BTreeSet::new();
        for z in cz - r..=cz + r {
            for x in cx - r..=cx + r {
                self.visit(
                    FarTile {
                        level: c.max_level,
                        x,
                        z,
                    },
                    camera,
                    &loaded,
                    &mut out,
                );
            }
        }
        out
    }

    fn visit(
        &self,
        tile: FarTile,
        camera: [f64; 2],
        loaded: &impl Fn(i32, i32) -> bool,
        out: &mut BTreeSet<FarTile>,
    ) {
        let (xs, zs) = tile.columns();
        let mut any = false;
        let mut all = true;
        for z in zs[0]..zs[1] {
            for x in xs[0]..xs[1] {
                let l = loaded(x, z);
                any |= l;
                all &= l;
            }
        }
        if all {
            return;
        }
        if tile.level == 0 {
            out.insert(tile);
            return;
        }
        let size = tile.size(self.config.tile_cells) as f64;
        let [ox, oz] = tile.origin(self.config.tile_cells);
        let dx = (ox as f64 - camera[0])
            .max(camera[0] - (ox as f64 + size))
            .max(0.0);
        let dz = (oz as f64 - camera[1])
            .max(camera[1] - (oz as f64 + size))
            .max(0.0);
        if any || dx.max(dz) < self.config.split * size {
            for child in tile.children() {
                self.visit(child, camera, loaded, out);
            }
        } else {
            out.insert(tile);
        }
    }

    /// Selects tiles for the camera and returns what changed since the last
    /// update (added and removed in tile order).
    pub fn update(&mut self, camera: [f64; 2], loaded: impl Fn(i32, i32) -> bool) -> FarChanges {
        let next = self.select(camera, loaded);
        let changes = FarChanges {
            added: next.difference(&self.shown).copied().collect(),
            removed: self.shown.difference(&next).copied().collect(),
        };
        self.shown = next;
        changes
    }

    /// Forgets the shown tiles (the next update adds every tile).
    pub fn clear(&mut self) {
        self.shown.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(tiles: &BTreeSet<FarTile>) -> std::collections::BTreeMap<(i32, i32), u32> {
        let mut map = std::collections::BTreeMap::new();
        for t in tiles {
            let (xs, zs) = t.columns();
            for z in zs[0]..zs[1] {
                for x in xs[0]..xs[1] {
                    *map.entry((x, z)).or_insert(0) += 1;
                }
            }
        }
        map
    }

    #[test]
    fn tiles_cover_everything_but_the_loaded_area_exactly_once() {
        let sel = FarSelector::new(FarConfig {
            max_level: 3,
            radius: 1,
            ..FarConfig::default()
        });
        let loaded = |x: i32, z: i32| x.abs() <= 3 && z.abs() <= 3;
        let tiles = sel.select([8.0, 8.0], loaded);
        let map = covered(&tiles);
        // The top level spans 3 tiles of 8 columns around tile 0.
        for z in -8..16 {
            for x in -8..16 {
                let expect = u32::from(!loaded(x, z));
                assert_eq!(
                    map.get(&(x, z)).copied().unwrap_or(0),
                    expect,
                    "column {x},{z}"
                );
            }
        }
        // Near tiles are small, far ones large.
        assert!(tiles.iter().any(|t| t.level == 0));
        assert!(tiles.iter().any(|t| t.level >= 2));
        for t in &tiles {
            let [ox, oz] = t.origin(16);
            let s = t.size(16) as f64;
            let d = (ox as f64 - 8.0)
                .max(8.0 - (ox as f64 + s))
                .max((oz as f64 - 8.0).max(8.0 - (oz as f64 + s)))
                .max(0.0);
            if t.level > 0 {
                assert!(d >= 1.5 * s, "{t:?} at {d} is too close for its size");
            }
        }
    }

    #[test]
    fn updates_report_only_changes_and_are_deterministic() {
        let mut sel = FarSelector::new(FarConfig::default());
        let loaded = |x: i32, z: i32| x.abs() <= 4 && z.abs() <= 4;
        let first = sel.update([0.0, 0.0], loaded);
        assert!(!first.added.is_empty() && first.removed.is_empty());
        assert!(sel.update([0.0, 0.0], loaded).is_empty());
        let moved = sel.update([200.0, 0.0], |x, z| (x - 12).abs() <= 4 && z.abs() <= 4);
        assert!(!moved.added.is_empty() && !moved.removed.is_empty());
        let again = FarSelector::new(FarConfig::default())
            .select([200.0, 0.0], |x, z| (x - 12).abs() <= 4 && z.abs() <= 4);
        assert_eq!(&again, sel.shown());
        let mut sorted = moved.added.clone();
        sorted.sort();
        assert_eq!(sorted, moved.added);
    }
}
