//! Far terrain beyond the loaded area.
//!
//! [`FarSelector`] covers the ground around a camera with square tiles that
//! double in size per level, out to a fixed distance, leaving out every
//! column the game has loaded (those draw as real chunks). A tile is a
//! generic level-of-detail area: what it holds (a heightfield, several
//! vertical runs per column for caves and overhangs, anything else) is the
//! game's business. The tiles form a quadtree: a tile splits while its
//! [`FarPolicy`] wants finer detail there or part of it is loaded, so tiles
//! never overlap each other or the loaded area, and together they leave no
//! holes. Level 0 tiles are one chunk column.
//!
//! [`FarSelector::update_ready`] swaps tiles only once every replacement
//! has its data, so streaming never flashes holes, and a ring of root tiles
//! that moves with hysteresis ([`FarConfig::recenter`]) keeps the roots
//! still while the camera wanders inside its centre tile.
//!
//! Selection is deterministic (sorted sets, no hashing), so two runs with the
//! same camera and loaded set pick the same tiles.
use std::collections::{BTreeMap, BTreeSet};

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
    /// The tile's centre in blocks.
    pub fn center(self, tile_cells: u32) -> [f64; 2] {
        let [x, z] = self.origin(tile_cells);
        let half = self.size(tile_cells) as f64 / 2.0;
        [x as f64 + half, z as f64 + half]
    }
    /// The tile at `level` (at or above this one) that contains this one.
    pub fn ancestor(self, level: u32) -> Self {
        let shift = level.saturating_sub(self.level).min(31);
        Self {
            level: level.max(self.level),
            x: self.x >> shift,
            z: self.z >> shift,
        }
    }
    /// Whether the two tiles cover any column in common (one contains the
    /// other).
    pub fn overlaps(self, other: Self) -> bool {
        let level = self.level.max(other.level);
        self.ancestor(level) == other.ancestor(level)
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
    /// A tile splits while the camera is closer than `split` tile sizes
    /// (the default [`FarPolicy`]: Chebyshev distance to the tile's edge).
    pub split: f64,
    /// Hysteresis of the root ring in [`update`](FarSelector::update) and
    /// [`update_ready`](FarSelector::update_ready), in coarsest-tile sizes:
    /// the ring recentres on the camera's tile only once the camera is this
    /// far outside the ring's centre tile. 0 (default) follows the camera
    /// tile every update, as [`select`](FarSelector::select) does.
    pub recenter: f64,
}

impl Default for FarConfig {
    fn default() -> Self {
        Self {
            tile_cells: 16,
            max_level: 4,
            radius: 2,
            split: 1.5,
            recenter: 0.0,
        }
    }
}

/// Decides how fine far terrain is where.
pub trait FarPolicy {
    /// The level `tile` should be shown at for a camera at block
    /// `camera` (smaller is finer). The walk splits a tile while its level
    /// is above this, asking again for each child.
    fn wanted_level(&self, tile: FarTile, camera: [f64; 2]) -> u32;
    /// Whether loaded columns are cut out (default `true`). With `false`
    /// tiles cover the loaded area too and the game hides the overlap
    /// (in the shader, for example); `loaded` is never asked.
    fn exclude_loaded(&self) -> bool {
        true
    }
    /// Whether the walk visits `tile` at all (default: every tile). `false`
    /// drops the tile and everything under it: it is not split, not shown
    /// and not counted as loaded, so the tiles around it don't change. Asked
    /// parent first, and only for tiles whose parent was admitted, before
    /// `loaded` or [`wanted_level`](Self::wanted_level). The same rule
    /// applies in [`FarSelector::select_with`], [`FarSelector::update_with`]
    /// and [`FarSelector::update_ready_with`]: a shown tile that is no
    /// longer admitted goes at once, like a tile that left the ring. Use it
    /// to limit far terrain to an area that isn't the ring square (a
    /// circular view limit, the edge of a finite map, a streamed region);
    /// a tile partly inside the area is drawn whole at its level, not split.
    /// A policy that wants a sticky admitted set can keep it behind interior
    /// mutability (a `RefCell`).
    fn admit(&self, tile: FarTile) -> bool {
        let _ = tile;
        true
    }
}

/// The default policy: split while the camera is closer than `split` tile
/// sizes to the tile's edge (Chebyshev distance).
impl FarPolicy for FarConfig {
    fn wanted_level(&self, tile: FarTile, camera: [f64; 2]) -> u32 {
        let size = tile.size(self.tile_cells) as f64;
        let [ox, oz] = tile.origin(self.tile_cells);
        let dx = (ox as f64 - camera[0])
            .max(camera[0] - (ox as f64 + size))
            .max(0.0);
        let dz = (oz as f64 - camera[1])
            .max(camera[1] - (oz as f64 + size))
            .max(0.0);
        if dx.max(dz) < self.split * size {
            0
        } else {
            tile.level
        }
    }
}

/// Detail on a log scale of the Euclidean distance to the tile's centre:
/// `level = floor(ln(distance / unit) / ln(base))`, clamped to
/// `[min_level, max_level]`. `base` is the quality knob (larger keeps
/// detail further out).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogDistancePolicy {
    pub tile_cells: u32,
    /// Distance (blocks) below which the finest level applies.
    pub unit: f64,
    pub base: f64,
    pub min_level: u32,
    pub max_level: u32,
    pub exclude_loaded: bool,
}

impl FarPolicy for LogDistancePolicy {
    fn wanted_level(&self, tile: FarTile, camera: [f64; 2]) -> u32 {
        let [cx, cz] = tile.center(self.tile_cells);
        let distance = (cx - camera[0]).hypot(cz - camera[1]);
        let level = (distance / self.unit).ln() / self.base.ln();
        let level = if level.is_finite() && level > 0.0 {
            level.floor() as u32
        } else {
            0
        };
        level.clamp(self.min_level, self.max_level.max(self.min_level))
    }
    fn exclude_loaded(&self) -> bool {
        self.exclude_loaded
    }
}

impl FarConfig {
    /// Far edge of the covered area, in blocks from the camera (at least, also
    /// while the ring waits to [`recenter`](Self::recenter)).
    pub fn reach(&self) -> f64 {
        let tiles = (f64::from(self.radius) - self.recenter.max(0.0)).max(0.0);
        tiles * f64::from(self.tile_cells) * f64::from(1u32 << self.max_level)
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

/// The result of [`FarSelector::update_ready`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FarReadyChanges {
    /// Tiles swapped in and out this update (in tile order).
    pub changes: FarChanges,
    /// Wanted tiles that aren't ready yet, nearest first: fetch or build
    /// these.
    pub fetch: Vec<FarTile>,
    /// Shown tiles kept only until their replacements are ready.
    pub held: usize,
}

/// Picks far-terrain tiles and tracks which are shown.
#[derive(Clone, Debug)]
pub struct FarSelector {
    pub config: FarConfig,
    shown: BTreeSet<FarTile>,
    /// Centre of the root ring (coarsest-level tile), once an update ran.
    ring: Option<[i32; 2]>,
}

impl FarSelector {
    pub fn new(config: FarConfig) -> Self {
        Self {
            config,
            shown: BTreeSet::new(),
            ring: None,
        }
    }

    /// The coarsest-level tile the root ring is centred on, after an
    /// update.
    pub fn ring_center(&self) -> Option<[i32; 2]> {
        self.ring
    }

    fn top_size(&self) -> f64 {
        f64::from(self.config.tile_cells) * f64::from(1u32 << self.config.max_level)
    }

    fn camera_root(&self, camera: [f64; 2]) -> [i32; 2] {
        let top = self.top_size();
        [
            (camera[0] / top).floor() as i32,
            (camera[1] / top).floor() as i32,
        ]
    }

    /// Moves the ring centre when the camera left its tile by more than
    /// `recenter` tile sizes.
    fn recentre(&mut self, camera: [f64; 2]) -> [i32; 2] {
        let top = self.top_size();
        let margin = self.config.recenter.max(0.0) * top;
        let here = self.camera_root(camera);
        let center = match self.ring {
            Some([x, z]) => {
                let outside = |c: f64, t: i32| {
                    c < f64::from(t) * top - margin || c >= f64::from(t + 1) * top + margin
                };
                if outside(camera[0], x) || outside(camera[1], z) {
                    here
                } else {
                    [x, z]
                }
            }
            None => here,
        };
        self.ring = Some(center);
        center
    }

    /// The tiles currently shown.
    pub fn shown(&self) -> &BTreeSet<FarTile> {
        &self.shown
    }

    /// The tiles for a camera at block `(x, z)`, with the ring centred on
    /// the camera's tile and the config's split rule. `loaded(cx, cz)` says
    /// whether chunk column `(cx, cz)` draws as real chunks.
    pub fn select(&self, camera: [f64; 2], loaded: impl Fn(i32, i32) -> bool) -> BTreeSet<FarTile> {
        self.select_with(camera, loaded, &self.config)
    }

    /// Like [`select`](Self::select) with another [`FarPolicy`].
    pub fn select_with(
        &self,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        policy: &impl FarPolicy,
    ) -> BTreeSet<FarTile> {
        self.walk(self.camera_root(camera), camera, &loaded, policy)
    }

    fn walk(
        &self,
        [cx, cz]: [i32; 2],
        camera: [f64; 2],
        loaded: &impl Fn(i32, i32) -> bool,
        policy: &impl FarPolicy,
    ) -> BTreeSet<FarTile> {
        let r = self.config.radius as i32;
        let mut out = BTreeSet::new();
        for z in cz - r..=cz + r {
            for x in cx - r..=cx + r {
                let root = FarTile {
                    level: self.config.max_level,
                    x,
                    z,
                };
                Self::visit(root, camera, loaded, policy, &mut out);
            }
        }
        out
    }

    fn visit(
        tile: FarTile,
        camera: [f64; 2],
        loaded: &impl Fn(i32, i32) -> bool,
        policy: &impl FarPolicy,
        out: &mut BTreeSet<FarTile>,
    ) {
        if !policy.admit(tile) {
            return;
        }
        let mut any = false;
        if policy.exclude_loaded() {
            let (xs, zs) = tile.columns();
            let mut all = true;
            'columns: for z in zs[0]..zs[1] {
                for x in xs[0]..xs[1] {
                    let l = loaded(x, z);
                    any |= l;
                    all &= l;
                    if any && !all {
                        break 'columns;
                    }
                }
            }
            if all {
                return;
            }
        }
        if tile.level == 0 {
            out.insert(tile);
            return;
        }
        if any || policy.wanted_level(tile, camera) < tile.level {
            for child in tile.children() {
                Self::visit(child, camera, loaded, policy, out);
            }
        } else {
            out.insert(tile);
        }
    }

    /// Selects tiles for the camera and returns what changed since the last
    /// update (added and removed in tile order). The root ring follows
    /// [`FarConfig::recenter`].
    pub fn update(&mut self, camera: [f64; 2], loaded: impl Fn(i32, i32) -> bool) -> FarChanges {
        let policy = self.config;
        self.update_with(camera, loaded, &policy)
    }

    /// Like [`update`](Self::update) with another [`FarPolicy`].
    pub fn update_with(
        &mut self,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        policy: &impl FarPolicy,
    ) -> FarChanges {
        let center = self.recentre(camera);
        let next = self.walk(center, camera, &loaded, policy);
        let changes = FarChanges {
            added: next.difference(&self.shown).copied().collect(),
            removed: self.shown.difference(&next).copied().collect(),
        };
        self.shown = next;
        changes
    }

    /// Like [`update`](Self::update), but a wanted tile is shown only once
    /// `ready(tile)` says its data is there, and the tiles it replaces stay
    /// shown until then. Tiles that replace each other (a tile and its
    /// split children, or merged ones) swap together, all at once, so the
    /// shown tiles never overlap and never leave a hole that was covered.
    /// Tiles that replace nothing appear when ready; tiles that nothing
    /// replaces (now loaded, or out of range) go at once. Returns the swaps
    /// and the wanted tiles still to fetch, nearest first.
    pub fn update_ready(
        &mut self,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        ready: impl Fn(FarTile) -> bool,
    ) -> FarReadyChanges {
        let policy = self.config;
        self.update_ready_with(camera, loaded, &policy, ready)
    }

    /// Like [`update_ready`](Self::update_ready) with another [`FarPolicy`].
    pub fn update_ready_with(
        &mut self,
        camera: [f64; 2],
        loaded: impl Fn(i32, i32) -> bool,
        policy: &impl FarPolicy,
        ready: impl Fn(FarTile) -> bool,
    ) -> FarReadyChanges {
        let center = self.recentre(camera);
        let wanted = self.walk(center, camera, &loaded, policy);
        let added: Vec<FarTile> = wanted.difference(&self.shown).copied().collect();
        let removed: Vec<FarTile> = self.shown.difference(&wanted).copied().collect();
        // Group the tiles that overlap (one is an ancestor of the other)
        // into components that swap together.
        let mut parent: BTreeMap<FarTile, FarTile> = BTreeMap::new();
        fn find(parent: &mut BTreeMap<FarTile, FarTile>, t: FarTile) -> FarTile {
            let mut root = t;
            while let Some(&p) = parent.get(&root)
                && p != root
            {
                root = p;
            }
            parent.insert(t, root);
            root
        }
        for &t in added.iter().chain(&removed) {
            parent.insert(t, t);
        }
        let added_set: BTreeSet<FarTile> = added.iter().copied().collect();
        let removed_set: BTreeSet<FarTile> = removed.iter().copied().collect();
        let max = self.config.max_level.max(policy_levels(&added, &removed));
        for (tiles, others) in [(&added, &removed_set), (&removed, &added_set)] {
            for &t in tiles.iter() {
                for level in t.level + 1..=max {
                    let up = t.ancestor(level);
                    if others.contains(&up) {
                        let (a, b) = (find(&mut parent, t), find(&mut parent, up));
                        if a != b {
                            parent.insert(a.max(b), a.min(b));
                        }
                    }
                }
            }
        }
        // A component swaps once every tile it adds is ready.
        let mut blocked = BTreeSet::new();
        let mut fetch = Vec::new();
        for &t in &added {
            if !ready(t) {
                blocked.insert(find(&mut parent, t));
                fetch.push(t);
            }
        }
        let mut result = FarReadyChanges::default();
        for &t in &removed {
            if blocked.contains(&find(&mut parent, t)) {
                result.held += 1;
            } else {
                self.shown.remove(&t);
                result.changes.removed.push(t);
            }
        }
        for &t in &added {
            if !blocked.contains(&find(&mut parent, t)) {
                self.shown.insert(t);
                result.changes.added.push(t);
            }
        }
        let distance = |t: &FarTile| {
            let [x, z] = t.center(self.config.tile_cells);
            (x - camera[0]).hypot(z - camera[1])
        };
        fetch.sort_by(|a, b| distance(a).total_cmp(&distance(b)).then(a.cmp(b)));
        result.fetch = fetch;
        result
    }

    /// Forgets the shown tiles (the next update adds every tile) and the
    /// ring centre.
    pub fn clear(&mut self) {
        self.shown.clear();
        self.ring = None;
    }
}

/// The highest level among the tiles (a policy may change max_level
/// between updates).
fn policy_levels(added: &[FarTile], removed: &[FarTile]) -> u32 {
    added
        .iter()
        .chain(removed)
        .map(|t| t.level)
        .max()
        .unwrap_or(0)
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

    fn no_overlaps(tiles: &BTreeSet<FarTile>) {
        for a in tiles {
            for b in tiles {
                assert!(a == b || !a.overlaps(*b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn ready_gated_updates_hold_old_tiles_until_replacements_are_ready() {
        let mut sel = FarSelector::new(FarConfig::default());
        let none = |_: i32, _: i32| false;
        // Nothing ready: nothing shown, everything to fetch, nearest first.
        let first = sel.update_ready([0.0, 0.0], none, |_| false);
        assert!(first.changes.is_empty());
        let wanted = sel.select([0.0, 0.0], none);
        assert_eq!(first.fetch.len(), wanted.len());
        let d = |t: &FarTile| {
            let [x, z] = t.center(16);
            x.hypot(z)
        };
        assert!(first.fetch.windows(2).all(|w| d(&w[0]) <= d(&w[1])));
        // All ready: shown equals the plain selection.
        let all = sel.update_ready([0.0, 0.0], none, |_| true);
        assert_eq!(all.changes.added.len(), wanted.len());
        assert_eq!(sel.shown(), &wanted);
        // Move: tiles that split or merge wait for their replacements.
        let next = sel.select([300.0, 0.0], none);
        let ready_now: BTreeSet<FarTile> = next.iter().copied().filter(|t| t.x % 2 == 0).collect();
        let partial = sel.update_ready([300.0, 0.0], none, |t| ready_now.contains(&t));
        assert!(partial.held > 0 && !partial.fetch.is_empty());
        no_overlaps(sel.shown());
        // Every column covered before is still covered: no holes.
        let before = covered(&wanted);
        let after = covered(sel.shown());
        let next_covered = covered(&next);
        for column in before.keys() {
            if next_covered.contains_key(column) {
                assert_eq!(after.get(column), Some(&1), "hole at {column:?}");
            }
        }
        let done = sel.update_ready([300.0, 0.0], none, |_| true);
        assert_eq!(done.held, 0);
        assert!(done.fetch.is_empty());
        assert_eq!(sel.shown(), &next);
    }

    #[test]
    fn policies_pick_levels_and_may_keep_the_loaded_area() {
        let sel = FarSelector::new(FarConfig {
            max_level: 3,
            radius: 1,
            ..FarConfig::default()
        });
        let loaded = |x: i32, z: i32| x.abs() <= 1 && z.abs() <= 1;
        let policy = LogDistancePolicy {
            tile_cells: 16,
            unit: 16.0,
            base: 2.0,
            min_level: 0,
            max_level: 3,
            exclude_loaded: false,
        };
        let tiles = sel.select_with([8.0, 8.0], loaded, &policy);
        // Not excluded: the loaded columns are covered too, exactly once.
        let map = covered(&tiles);
        assert_eq!(map.get(&(0, 0)), Some(&1));
        assert!(map.values().all(|&n| n == 1));
        for t in &tiles {
            if t.level > 0 {
                assert!(policy.wanted_level(*t, [8.0, 8.0]) >= t.level);
            }
        }
        // A minimum level caps detail.
        let coarse = LogDistancePolicy {
            min_level: 2,
            ..policy
        };
        let tiles = sel.select_with([8.0, 8.0], loaded, &coarse);
        assert!(tiles.iter().all(|t| t.level >= 2));
    }

    /// Admits tiles that touch a square of `half` columns around column 0.
    struct Square {
        config: FarConfig,
        half: i32,
        asked: std::cell::RefCell<Vec<FarTile>>,
    }

    impl FarPolicy for Square {
        fn wanted_level(&self, tile: FarTile, camera: [f64; 2]) -> u32 {
            self.config.wanted_level(tile, camera)
        }
        fn admit(&self, tile: FarTile) -> bool {
            self.asked.borrow_mut().push(tile);
            self.inside(tile)
        }
    }

    impl Square {
        fn inside(&self, tile: FarTile) -> bool {
            let (xs, zs) = tile.columns();
            xs[0] < self.half && xs[1] > -self.half && zs[0] < self.half && zs[1] > -self.half
        }
    }

    #[test]
    fn admit_drops_tiles_whole_without_splitting_them() {
        let config = FarConfig {
            max_level: 3,
            radius: 2,
            ..FarConfig::default()
        };
        let sel = FarSelector::new(config);
        let none = |_: i32, _: i32| false;
        let square = Square {
            config,
            half: 13,
            asked: Default::default(),
        };
        let all = sel.select([8.0, 8.0], none);
        let tiles = sel.select_with([8.0, 8.0], none, &square);
        // Exactly the admitted tiles of the plain selection: dropping one
        // changes none of the others (a partly covered tile stays whole).
        let kept: BTreeSet<FarTile> = all
            .iter()
            .copied()
            .filter(|t| (t.level..=3).all(|l| square.inside(t.ancestor(l))))
            .collect();
        assert_eq!(tiles, kept);
        assert!(tiles.len() < all.len());
        assert!(tiles.iter().any(|t| {
            let (xs, _) = t.columns();
            t.level > 0 && xs[1] > 13
        }));
        // Parent first, and children only of admitted parents.
        square.asked.borrow_mut().clear();
        sel.select_with([8.0, 8.0], none, &square);
        let asked = square.asked.borrow();
        for (i, t) in asked.iter().enumerate() {
            if t.level < 3 {
                let parent = t.ancestor(t.level + 1);
                let at = asked[..i].iter().position(|p| *p == parent);
                assert!(at.is_some(), "{t:?} asked before its parent");
                assert!(square.inside(parent));
            }
        }
        drop(asked);
        // Shown tiles that stop being admitted go at once, ready or not.
        let mut sel = FarSelector::new(config);
        sel.update_ready([8.0, 8.0], none, |_| true);
        assert_eq!(sel.shown(), &all);
        let changes = sel.update_ready_with([8.0, 8.0], none, &square, |_| false);
        assert_eq!(changes.held, 0);
        assert!(changes.fetch.is_empty());
        assert_eq!(sel.shown(), &tiles);
        assert_eq!(changes.changes.removed.len(), all.len() - tiles.len());
        // update_with follows the same rule.
        let mut sel = FarSelector::new(config);
        sel.update_with([8.0, 8.0], none, &square);
        assert_eq!(sel.shown(), &tiles);
    }

    #[test]
    fn the_root_ring_moves_with_hysteresis() {
        let mut sel = FarSelector::new(FarConfig {
            recenter: 0.5,
            ..FarConfig::default()
        });
        let none = |_: i32, _: i32| false;
        sel.update([10.0, 10.0], none);
        assert_eq!(sel.ring_center(), Some([0, 0]));
        // One top tile is 256 blocks: just past its edge the ring stays.
        sel.update([300.0, 10.0], none);
        assert_eq!(sel.ring_center(), Some([0, 0]));
        // The far edge is at 768 blocks, one and a half tiles beyond the edge
        // of the last place where the ring stays.
        assert_eq!(sel.config.reach(), 1.5 * 256.0);
        sel.update([400.0, 10.0], none);
        assert_eq!(sel.ring_center(), Some([1, 0]));
        // Back across the edge, still inside the margin: no move.
        sel.update([200.0, 10.0], none);
        assert_eq!(sel.ring_center(), Some([1, 0]));
        sel.clear();
        assert_eq!(sel.ring_center(), None);
    }
}
