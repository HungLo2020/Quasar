//! Where an agent of one size can stand, and ways between those places.
//!
//! The world is cut into square columns. Each has the heights of the floors
//! an agent can stand on in it; in 2D there is one, at 0. Columns are looked
//! at in tiles of [`TILE`] by [`TILE`] when a search first gets there, so
//! nothing has to know how large the level is.

use super::far::{Ways, corridor};
use super::links::{Hops, Links};
use crate::{Graph, Neighbor, SearchOptions, astar_toward, smooth_path};
use quasar_core::{FxHashMap, FxHashSet};
use quasar_math::Vec3;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Columns along the side of a tile.
pub(super) const TILE: i32 = 16;

/// Tiles along the side of a [`Block`].
const BLOCK: i32 = 16;

/// How many tiles of a map are kept, about: 40 MB of them.
pub(super) const KEPT: usize = 16384;

/// How many places a search looks at before it goes from tile to tile.
const NEAR: usize = 2000;

/// How much longer than over open ground ways are taken to be. A little more
/// finds one close to the shortest several times sooner.
pub(super) const DETOUR: f32 = 1.1;

/// How many places looking at a gate counts for.
const GATES: usize = 4;

/// How much of an agent's radius has to fit, so that rounding does not close
/// a gap that is just wide enough.
pub(super) const SLACK: f32 = 0.95;

/// The least and most of a tile on the ground plane, with `room` around it.
pub(super) fn bounds(at: (i32, i32), cell: f32, room: f32) -> ([f32; 2], [f32; 2]) {
    let size = cell * TILE as f32;
    let least = [at.0 as f32 * size - room, at.1 as f32 * size - room];
    (least, least.map(|v| v + size + 2.0 * room))
}

/// See [`Fit::key`].
pub(super) type FitKey = [u32; 7];

/// Everything about an agent that says where it fits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
    pub radius: f32,
    pub height: f32,
    pub step: f32,
    /// Radians.
    pub slope: f32,
    /// The deepest water it goes into.
    pub wade: f32,
    /// The collision layers it is in and those it meets.
    pub layers: [u32; 2],
}

impl Fit {
    /// To look it up by.
    pub fn key(&self) -> FitKey {
        [
            self.radius.to_bits(),
            self.height.to_bits(),
            self.step.to_bits(),
            self.slope.to_bits(),
            self.wade.to_bits(),
            self.layers[0],
            self.layers[1],
        ]
    }

    /// Whether it collides with something in and meeting these layers.
    pub fn meets(&self, layers: [u32; 2]) -> bool {
        self.layers[0] & layers[1] != 0 && self.layers[1] & layers[0] != 0
    }
}

/// The heights of the floors in the columns of a tile, lowest first.
#[derive(Default)]
pub(super) struct Tile {
    /// Where each column's floors start; one more for the end.
    starts: Vec<u32>,
    floors: Vec<f32>,
    /// Which floors are too deep under water. Empty when none is.
    deep: Vec<bool>,
}

impl Tile {
    /// Asks `floors` for every column, given its middle on the ground plane.
    pub fn new(at: (i32, i32), cell: f32, mut floors: impl FnMut([f32; 2], &mut Vec<f32>)) -> Self {
        let mut tile = Self::default();
        for i in 0..TILE * TILE {
            tile.starts.push(tile.floors.len() as u32);
            let x = at.0 * TILE + i % TILE;
            let z = at.1 * TILE + i / TILE;
            let from = tile.floors.len();
            floors(middle((x, z), cell), &mut tile.floors);
            tile.floors[from..].sort_unstable_by(f32::total_cmp);
            // A column fits 255 floors.
            tile.floors.truncate(from + 255);
        }
        tile.starts.push(tile.floors.len() as u32);
        tile
    }

    /// Marks the floors for which `deep` is true.
    #[cfg(feature = "water")]
    pub fn flood(&mut self, at: (i32, i32), cell: f32, deep: impl Fn(Vec3) -> bool) {
        let mut marks = Vec::with_capacity(self.floors.len());
        for i in 0..TILE * TILE {
            let column = (at.0 * TILE + i % TILE, at.1 * TILE + i / TILE);
            let [x, z] = middle(column, cell);
            let floors = self.floors(column).iter();
            marks.extend(floors.map(|y| deep(Vec3::new(x, *y, z))));
        }
        if marks.contains(&true) {
            self.deep = marks;
        }
    }

    fn range(&self, column: (i32, i32)) -> std::ops::Range<usize> {
        let i = (column.0.rem_euclid(TILE) + column.1.rem_euclid(TILE) * TILE) as usize;
        self.starts[i] as usize..self.starts[i + 1] as usize
    }

    fn floors(&self, column: (i32, i32)) -> &[f32] {
        &self.floors[self.range(column)]
    }

    /// How many places there are.
    pub fn len(&self) -> usize {
        self.floors.len()
    }

    /// Which of the places in this tile it is.
    pub fn index(&self, spot: Spot) -> usize {
        self.range(spot.column).start + usize::from(spot.floor)
    }

    pub fn height(&self, spot: Spot) -> f32 {
        self.floors[self.index(spot)]
    }

    pub fn spots(&self, column: (i32, i32)) -> impl Iterator<Item = Spot> + use<> {
        let floors = self.range(column).len() as u8;
        (0..floors).map(move |floor| Spot { column, floor })
    }

    fn is_deep(&self, spot: Spot) -> bool {
        !self.deep.is_empty() && self.deep[self.index(spot)]
    }

    /// The floor in a column nearest to `height`, if it is no more than
    /// `rise` away.
    fn beside(&self, column: (i32, i32), height: f32, rise: f32) -> Option<(Spot, f32)> {
        let floors = self.floors(column).iter().enumerate();
        let (floor, to) =
            floors.min_by(|a, b| (a.1 - height).abs().total_cmp(&(b.1 - height).abs()))?;
        let floor = floor as u8;
        ((to - height).abs() <= rise).then_some((Spot { column, floor }, *to))
    }
}

/// The tile a column is in.
pub(super) fn tile_of(column: (i32, i32)) -> (i32, i32) {
    (column.0.div_euclid(TILE), column.1.div_euclid(TILE))
}

pub(super) fn middle(column: (i32, i32), cell: f32) -> [f32; 2] {
    [
        (column.0 as f32 + 0.5) * cell,
        (column.1 as f32 + 0.5) * cell,
    ]
}

/// What stands in the world, as it was when it was last looked at.
pub(super) trait Ground: Send + Sync {
    fn tile(&self, fit: &Fit, cell: f32, at: (i32, i32)) -> Tile;

    /// The areas of all that stands there.
    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    fn areas(&self) -> super::Areas;

    /// What is above and below a place, for a world seen from the side.
    #[cfg(feature = "crowd2d")]
    fn column(&self, fit: &Fit, x: f32) -> super::side::Column;

    /// How wide the tiles of a tile map are, and where one starts.
    #[cfg(feature = "crowd2d")]
    fn tiles(&self) -> Option<[f32; 2]>;
}

/// A floor in a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Spot {
    pub column: (i32, i32),
    pub floor: u8,
}

/// What is known of a tile.
#[derive(Clone)]
struct Known {
    tile: Arc<Tile>,
    ways: Option<Arc<Ways>>,
}

/// The known tiles of one part of the world. Maps from before and after a
/// change share those in which nothing changed.
#[derive(Default)]
struct Block {
    tiles: Mutex<FxHashMap<(i32, i32), Known>>,
    /// The last search that came by.
    used: AtomicU64,
}

impl Block {
    fn tiles(&self) -> std::sync::MutexGuard<'_, FxHashMap<(i32, i32), Known>> {
        self.tiles.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The places an agent of one size can be.
pub(super) struct Map {
    ground: Arc<dyn Ground>,
    pub fit: Fit,
    pub cell: f32,
    pub flat: bool,
    /// How much higher or lower the next column can be.
    rise: f32,
    blocks: Mutex<FxHashMap<(i32, i32), Arc<Block>>>,
    /// How many searches there were.
    searches: AtomicU64,
    pub links: Arc<Links>,
    /// Found when a search first needs them.
    hops: OnceLock<Hops<Spot>>,
}

/// A way from one place to another.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Route {
    /// The start and every corner up to the end, on the ground.
    pub points: Vec<Vec3>,
    /// Whether it gets there, or only as near as possible.
    pub reached: bool,
    /// It is the start of a way that is longer than one search: look again
    /// at its end.
    pub goes_on: bool,
    /// The points from which a link leads to the next one.
    pub links: Vec<Ride>,
}

impl Route {
    /// The part from one of its points on.
    pub fn after(&self, first: usize) -> Self {
        let links = self.links.iter().filter(|ride| ride.at >= first);
        Self {
            points: self.points[first..].to_vec(),
            links: links.map(|ride| ride.later(-(first as isize))).collect(),
            ..*self
        }
    }

    /// The way over this one and on over another that starts where it ends.
    pub fn and(mut self, rest: Self) -> Self {
        let by = self.points.len() as isize - 1;
        self.points.extend(&rest.points[1..]);
        self.links
            .extend(rest.links.iter().map(|ride| ride.later(by)));
        Self {
            points: self.points,
            links: self.links,
            ..rest
        }
    }
}

/// A link on a [`Route`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ride {
    /// The point at which it starts.
    pub at: usize,
    pub link: u64,
    pub cost: f32,
    pub waits: bool,
}

impl Ride {
    fn later(self, by: isize) -> Self {
        Self {
            at: self.at.saturating_add_signed(by),
            ..self
        }
    }
}

/// A world position on the ground plane, and its height above it.
pub(super) fn flatten(flat: bool, at: Vec3) -> ([f32; 2], f32) {
    if flat {
        ([at.x, at.y], 0.0)
    } else {
        ([at.x, at.z], at.y)
    }
}

/// The opposite of [`flatten`].
pub(super) fn raise(flat: bool, at: [f32; 2], height: f32) -> Vec3 {
    if flat {
        Vec3::new(at[0], at[1], 0.0)
    } else {
        Vec3::new(at[0], height, at[1])
    }
}

impl Map {
    pub fn new(
        ground: Arc<dyn Ground>,
        links: Arc<Links>,
        fit: Fit,
        cell: f32,
        flat: bool,
    ) -> Self {
        Self {
            ground,
            fit,
            cell,
            flat,
            rise: fit.step.max(cell * fit.slope.tan()) + 1e-3,
            blocks: Mutex::default(),
            searches: AtomicU64::new(0),
            links,
            hops: OnceLock::new(),
        }
    }

    /// The same for a changed world: keeps what is known of it outside of
    /// the `changed` areas (least and most on the ground plane).
    pub fn renewed(
        &self,
        ground: Arc<dyn Ground>,
        links: Arc<Links>,
        changed: &[[[f32; 2]; 2]],
    ) -> Self {
        let room = self.fit.radius + self.cell;
        // The ways through a tile go on into those beside it.
        let wide = room + self.cell * TILE as f32;
        let touched = |(least, most): ([f32; 2], [f32; 2])| {
            let mut areas = changed.iter();
            areas.any(|[a, b]| (0..2).all(|i| a[i] <= most[i] && b[i] >= least[i]))
        };
        let size = self.cell * (TILE * BLOCK) as f32;
        let renew = |(at, block): (&(i32, i32), &Arc<Block>)| {
            let least = [at.0 as f32 * size - wide, at.1 as f32 * size - wide];
            if !touched((least, least.map(|v| v + size + 2.0 * wide))) {
                return (*at, block.clone());
            }
            let mut tiles = block.tiles().clone();
            tiles.retain(|at, known| {
                if touched(bounds(*at, self.cell, wide)) {
                    known.ways = None;
                }
                !touched(bounds(*at, self.cell, room))
            });
            let block = Block {
                tiles: Mutex::new(tiles),
                used: AtomicU64::new(block.used.load(Ordering::Relaxed)),
            };
            (*at, Arc::new(block))
        };
        Self {
            blocks: Mutex::new(self.blocks().iter().map(renew).collect()),
            searches: AtomicU64::new(self.searches.load(Ordering::Relaxed)),
            ground,
            links,
            hops: OnceLock::new(),
            fit: self.fit,
            cell: self.cell,
            flat: self.flat,
            rise: self.rise,
        }
    }

    fn blocks(&self) -> std::sync::MutexGuard<'_, FxHashMap<(i32, i32), Arc<Block>>> {
        self.blocks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn block(&self, tile: (i32, i32)) -> Arc<Block> {
        let at = (tile.0.div_euclid(BLOCK), tile.1.div_euclid(BLOCK));
        self.blocks().entry(at).or_default().clone()
    }

    fn tile(&self, at: (i32, i32)) -> Arc<Tile> {
        let block = self.block(at);
        let now = self.searches.load(Ordering::Relaxed);
        block.used.store(now, Ordering::Relaxed);
        if let Some(known) = block.tiles().get(&at) {
            return known.tile.clone();
        }
        // Without the lock: two searches may both do it, with one outcome.
        let tile = Arc::new(self.ground.tile(&self.fit, self.cell, at));
        let known = Known { tile, ways: None };
        block.tiles().entry(at).or_insert(known).tile.clone()
    }

    pub fn known_tiles(&self) -> usize {
        let blocks = self.blocks();
        blocks.values().map(|block| block.tiles().len()).sum()
    }

    /// Forgets the parts of the world nobody came by for the longest time,
    /// when it knows too much.
    fn tidy(&self) {
        let mut tiles = self.known_tiles();
        if tiles <= KEPT {
            return;
        }
        let mut blocks = self.blocks();
        let used = |block: &Arc<Block>| block.used.load(Ordering::Relaxed);
        let mut oldest: Vec<_> = blocks.iter().map(|(at, b)| (used(b), *at)).collect();
        oldest.sort_unstable();
        // Not what the last search used, however much that is.
        let now = self.searches.load(Ordering::Relaxed);
        for (_, at) in oldest.into_iter().filter(|(used, _)| *used < now) {
            if tiles <= KEPT {
                break;
            }
            tiles -= blocks.remove(&at).map_or(0, |block| block.tiles().len());
        }
    }

    pub(super) fn view(&self) -> View<'_> {
        View {
            map: self,
            tiles: RefCell::default(),
        }
    }

    /// Where the links are for agents of this size. `None` when there are none.
    pub fn hops(&self) -> Option<&Hops<Spot>> {
        if self.links.is_empty() {
            return None;
        }
        Some(self.hops.get_or_init(|| {
            let view = self.view();
            Hops::new(&self.links, |at| {
                let spot = view.near(at, 4.0, false)?;
                let off = (view.height(spot) - flatten(self.flat, at).1).abs();
                (off <= self.fit.height).then_some(spot)
            })
        }))
    }

    /// The way from one place to another over links of these `kinds`. `None`
    /// when `from` is nowhere an agent can be.
    pub fn route(&self, from: Vec3, to: Vec3, most: usize, kinds: u32) -> Option<Route> {
        self.searches.fetch_add(1, Ordering::Relaxed);
        let route = self.look_for_route(from, to, most, kinds);
        self.tidy();
        route
    }

    fn look_for_route(&self, from: Vec3, to: Vec3, most: usize, kinds: u32) -> Option<Route> {
        let view = self.view();
        let start = view.near(from, 2.0, true)?;
        let goal = view.near(to, 4.0, false);
        let (end, height) = match goal {
            Some(goal) => (middle(goal.column, self.cell), view.height(goal)),
            None => flatten(self.flat, to),
        };
        let hops = self.hops();
        let direct = |spot: Spot| view.left(spot, end, height) * DETOUR;
        let across = |a: Spot, b: Spot| view.across(a, b) * DETOUR;
        let cuts = hops.map_or_else(Vec::new, |h| h.shortcuts(kinds, direct, across));
        let left = |spot: Spot| {
            let ways = cuts.iter().map(|(from, left)| across(spot, *from) + left);
            ways.fold(direct(spot), f32::min)
        };
        // Without a goal it only looks for a place nearer than here.
        let most = if goal.is_some() { most } else { most / 8 };
        let options = SearchOptions {
            max_visited: most.min(NEAR),
            ..Default::default()
        };
        let places = Places {
            view: &view,
            only: None,
            hops: hops.map(|hops| (hops, kinds)),
        };
        let found = astar_toward(&places, start, goal, left, options)?;
        let mut cut_short = !found.reached && found.path.visited > most.min(NEAR);
        let (mut nodes, mut reached) = (found.path.nodes, found.reached);
        let mut taken = match hops {
            Some(hops) => hops.taken(&nodes, kinds, |spot, near| places.walk(spot, near)),
            None => Vec::new(),
        };
        if cut_short && most > NEAR {
            let hops = hops.map(|hops| (hops, kinds));
            let way = corridor(&view, start, goal, left, most / GATES, hops)?;
            (nodes, reached, cut_short) = (way.nodes, way.reached, way.cut_short);
            taken = way.hops;
        }
        // Every part between two links on its own.
        let mut corners = Vec::new();
        let mut rides = Vec::new();
        let mut first = 0;
        for (last, hop) in &taken {
            corners.extend(smooth_path(&nodes[first..=*last], |a, b| {
                view.straight(a, b)
            }));
            rides.push(Ride {
                at: corners.len() - 1,
                link: hop.link,
                cost: hop.cost,
                waits: hop.waits,
            });
            first = last + 1;
        }
        corners.extend(smooth_path(&nodes[first..], |a, b| view.straight(a, b)));
        let mut points: Vec<Vec3> = corners
            .iter()
            .map(|s| raise(self.flat, middle(s.column, self.cell), view.height(*s)))
            .collect();
        let own = |at: Vec3, spot: Spot| {
            let (at, _) = flatten(self.flat, at);
            (view.column(at) == spot.column).then(|| raise(self.flat, at, view.height(spot)))
        };
        if let Some(exact) = own(from, start) {
            points[0] = exact;
        }
        if reached
            && let (Some(goal), Some(last)) = (goal, points.last_mut())
            && let Some(exact) = own(to, goal)
        {
            if rides
                .last()
                .is_some_and(|ride| ride.at + 2 == corners.len())
            {
                points.push(exact);
            } else {
                *last = exact;
            }
        }
        for (ride, (_, hop)) in rides.iter().zip(&taken) {
            for (i, end) in (ride.at..).zip(hop.ends) {
                points[i] = own(end, corners[i]).unwrap_or(points[i]);
            }
        }
        if points.len() == 1 {
            // Both ends are in one column.
            let only = if reached {
                goal.and_then(|g| own(to, g)).unwrap_or(points[0])
            } else {
                points[0]
            };
            points.push(only);
        }
        // Only when it brought the agent nearer, so that this comes to an end.
        let nearer = left(start) - nodes.last().map_or(0.0, |end| left(*end));
        Some(Route {
            goes_on: cut_short && !reached && goal.is_some() && nearer > self.fit.radius * 4.0,
            points,
            reached,
            links: rides,
        })
    }

    /// The height of the ground under a place an agent can be.
    pub fn ground(&self, at: Vec3) -> Option<f32> {
        let view = self.view();
        view.under(at).map(|spot| view.height(spot))
    }

    /// Whether an agent at `from` can go straight to `to`.
    pub fn open(&self, from: Vec3, to: Vec3) -> bool {
        let view = self.view();
        let (Some(from), (to, _)) = (view.under(from), flatten(self.flat, to)) else {
            // It is somewhere odd already.
            return true;
        };
        view.walk(from, view.column(to)).is_some()
    }
}

/// A look at a map that remembers the tiles it saw.
pub(super) struct View<'a> {
    map: &'a Map,
    tiles: RefCell<FxHashMap<(i32, i32), Arc<Tile>>>,
}

impl View<'_> {
    fn with<R>(&self, column: (i32, i32), f: impl FnOnce(&[f32]) -> R) -> R {
        self.with_tile(column, |tile| f(tile.floors(column)))
    }

    /// Whether a place is too deep under water: agents get out of there, but
    /// don't go in.
    pub fn is_deep(&self, spot: Spot) -> bool {
        self.with_tile(spot.column, |tile| tile.is_deep(spot))
    }

    fn with_tile<R>(&self, column: (i32, i32), f: impl FnOnce(&Tile) -> R) -> R {
        let at = tile_of(column);
        let mut tiles = self.tiles.borrow_mut();
        f(tiles.entry(at).or_insert_with(|| self.map.tile(at)))
    }

    pub fn tile(&self, at: (i32, i32)) -> Arc<Tile> {
        let mut tiles = self.tiles.borrow_mut();
        tiles.entry(at).or_insert_with(|| self.map.tile(at)).clone()
    }

    pub fn hops(&self) -> Option<&Hops<Spot>> {
        self.map.hops()
    }

    /// The ways through a tile.
    pub fn ways(&self, at: (i32, i32)) -> Arc<Ways> {
        let block = self.map.block(at);
        let known = block.tiles().get(&at).and_then(|known| known.ways.clone());
        known.unwrap_or_else(|| {
            let ways = Arc::new(Ways::new(self, at));
            if let Some(known) = block.tiles().get_mut(&at) {
                known.ways = Some(ways.clone());
            }
            ways
        })
    }

    pub fn spots(&self, column: (i32, i32)) -> impl Iterator<Item = Spot> + use<> {
        self.with_tile(column, |tile| tile.spots(column))
    }

    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    pub fn cell(&self) -> f32 {
        self.map.cell
    }

    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    pub fn rise(&self) -> f32 {
        self.map.rise
    }

    pub fn column(&self, at: [f32; 2]) -> (i32, i32) {
        let [x, z] = at.map(|v| (v / self.map.cell).floor() as i32);
        (x, z)
    }

    pub fn height(&self, spot: Spot) -> f32 {
        self.with(spot.column, |floors| floors[usize::from(spot.floor)])
    }

    /// The floor under `height` in a column.
    fn below(&self, column: (i32, i32), height: f32) -> Option<Spot> {
        let most = height + self.map.fit.step + 1e-3;
        self.with(column, |floors| {
            let floor = floors.iter().rposition(|h| *h <= most)?;
            Some(Spot {
                column,
                floor: floor as u8,
            })
        })
    }

    fn under(&self, at: Vec3) -> Option<Spot> {
        let (at, height) = flatten(self.map.flat, at);
        self.below(self.column(at), height)
    }

    /// The place to stand nearest to `at`, up to `reach` times the agent's
    /// radius away. Under deep water only if `deep`.
    pub fn near(&self, at: Vec3, reach: f32, deep: bool) -> Option<Spot> {
        let fits = |spot: &Spot| deep || !self.is_deep(*spot);
        if let Some(spot) = self.under(at).filter(fits) {
            return Some(spot);
        }
        let (at, height) = flatten(self.map.flat, at);
        let column = self.column(at);
        let rings = (self.map.fit.radius * reach / self.map.cell).ceil() as i32 + 1;
        let mut best: Option<(f32, Spot)> = None;
        for dz in -rings..=rings {
            for dx in -rings..=rings {
                let column = (column.0 + dx, column.1 + dz);
                let to = middle(column, self.map.cell);
                let far = (to[0] - at[0]).powi(2) + (to[1] - at[1]).powi(2);
                if best.is_some_and(|(least, _)| far >= least) {
                    continue;
                }
                if let Some(spot) = self.below(column, height).filter(fits) {
                    best = Some((far, spot));
                }
            }
        }
        best.map(|(_, spot)| spot)
    }

    /// One step to a column that touches this one, not cutting corners.
    pub fn step(&self, from: (Spot, f32), dx: i32, dz: i32) -> Option<(Spot, f32)> {
        let rise = self.map.rise;
        let beside = |column, height| {
            self.with_tile(column, |tile: &Tile| tile.beside(column, height, rise))
        };
        step(beside, |spot| self.is_deep(spot), from, dx, dz)
    }

    /// Like [`step`](Self::step), with how far it is instead of the height.
    pub fn go(&self, from: (Spot, f32), dx: i32, dz: i32) -> Option<(Spot, f32)> {
        let (to, height) = self.step(from, dx, dz)?;
        Some((to, self.length(dx, dz, height - from.1)))
    }

    /// How far it is over the grid with nothing in between.
    fn left(&self, spot: Spot, end: [f32; 2], height: f32) -> f32 {
        let at = middle(spot.column, self.map.cell);
        let (x, z) = ((at[0] - end[0]).abs(), (at[1] - end[1]).abs());
        let across = x.max(z) + (std::f32::consts::SQRT_2 - 1.0) * x.min(z);
        across.hypot(self.height(spot) - height)
    }

    /// The same between two places.
    pub fn across(&self, from: Spot, to: Spot) -> f32 {
        self.left(from, middle(to.column, self.map.cell), self.height(to))
    }

    fn length(&self, dx: i32, dz: i32, up: f32) -> f32 {
        let across = self.map.cell * self.map.cell * (dx * dx + dz * dz) as f32;
        (across + up * up).sqrt()
    }

    /// The steps from a place in a tile that stay in it.
    pub fn steps_in(
        &self,
        tile: &Tile,
        at: (i32, i32),
        from: (Spot, f32),
        output: &mut Vec<Neighbor<Spot>>,
    ) {
        let rise = self.map.rise;
        for (dx, dz) in AROUND {
            let to = (from.0.column.0 + dx, from.0.column.1 + dz);
            if tile_of(to) != at {
                continue;
            }
            let beside = |column, height| tile.beside(column, height, rise);
            if let Some((to, height)) = step(beside, |spot| tile.is_deep(spot), from, dx, dz) {
                output.push(Neighbor::new(to, self.length(dx, dz, height - from.1)));
            }
        }
    }

    /// Goes straight to a column, and returns the floor it ends on.
    fn walk(&self, from: Spot, to: (i32, i32)) -> Option<Spot> {
        let (dx, dz) = (to.0 - from.column.0, to.1 - from.column.1);
        let start = from.column;
        let mut at = (from, self.height(from));
        let steps = dx.abs().max(dz.abs()) * 2;
        for i in 1..=steps {
            // Rounded.
            let part = |d: i32| {
                let twice = 2 * i64::from(d) * i64::from(i) + i64::from(steps);
                twice.div_euclid(2 * i64::from(steps)) as i32
            };
            let next = (start.0 + part(dx), start.1 + part(dz));
            let now = at.0.column;
            if next != now {
                at = self.step(at, next.0 - now.0, next.1 - now.1)?;
            }
        }
        Some(at.0)
    }

    fn straight(&self, from: Spot, to: Spot) -> bool {
        self.walk(from, to.column) == Some(to)
    }
}

/// The columns around one.
const AROUND: [(i32, i32); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

fn step(
    beside: impl Fn((i32, i32), f32) -> Option<(Spot, f32)>,
    deep: impl Fn(Spot) -> bool,
    from: (Spot, f32),
    dx: i32,
    dz: i32,
) -> Option<(Spot, f32)> {
    let (x, z) = from.0.column;
    let to = if dx != 0 && dz != 0 {
        let a = beside((x + dx, z), from.1)?;
        let b = beside((x, z + dz), from.1)?;
        let to = beside((x + dx, z + dz), a.1)?;
        let other = beside((x + dx, z + dz), b.1)?;
        if to.0 != other.0 {
            return None;
        }
        to
    } else {
        beside((x + dx, z + dz), from.1)?
    };
    (!deep(to.0) || deep(from.0)).then_some(to)
}

/// Every place, or `only` those in some tiles.
pub(super) struct Places<'a, 'm> {
    pub view: &'a View<'m>,
    pub only: Option<&'a FxHashSet<(i32, i32)>>,
    /// The links, and the kinds of those to take.
    pub hops: Option<(&'a Hops<Spot>, u32)>,
}

impl Graph for Places<'_, '_> {
    type Node = Spot;

    fn neighbors(&self, node: Spot, output: &mut Vec<Neighbor<Spot>>) {
        self.walk(node, output);
        if let Some((hops, kinds)) = self.hops {
            hops.neighbors(node, kinds, output);
        }
    }
}

impl Places<'_, '_> {
    /// Where one can go without links.
    pub fn walk(&self, node: Spot, output: &mut Vec<Neighbor<Spot>>) {
        let here = (node, self.view.height(node));
        let at = tile_of(node.column);
        self.view.with_tile(node.column, |tile| {
            self.view.steps_in(tile, at, here, output);
        });
        let (x, z) = node.column;
        let inside = |v: i32| (1..TILE - 1).contains(&v.rem_euclid(TILE));
        if inside(x) && inside(z) {
            return;
        }
        for (dx, dz) in AROUND {
            let to = tile_of((x + dx, z + dz));
            if to == at || self.only.is_some_and(|only| !only.contains(&to)) {
                continue;
            }
            if let Some((to, cost)) = self.view.go(here, dx, dz) {
                output.push(Neighbor::new(to, cost));
            }
        }
    }
}
