//! Which squares of a terrain to draw how finely, seen from where.
//!
//! The land is cut into squares of [`TILE`] by [`TILE`] cells. Near the eye
//! the cells are as fine as the land; with every step away from it they are
//! twice as wide. A square turns into the coarser one that takes its place
//! while the eye goes away from it, so nothing jumps and there are no gaps.
use crate::land::{Area, Land};
use quasar_math::Vec3;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Cells along a side of a square.
pub const TILE: i32 = 32;
/// Points along a side.
const POINTS: usize = TILE as usize + 1;
/// The largest squares are `2^12` times as wide as the finest.
const LEVELS: u32 = 13;
/// How many squares' widths a level reaches from the eye.
const REACH: f32 = 5.0;
/// From where on it turns into the next level, of its reach.
pub(crate) const TURNS_FROM: f32 = 0.75;
/// How long a square that comes late takes to show its detail.
const APPEARS: f32 = 0.4;
/// Updates that a square is kept for after it was last of use.
const KEPT: u64 = 120;

/// A square: its size, and where it is in squares of that size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Node {
    /// Its cells are `2^level` points wide.
    pub level: u32,
    pub x: i32,
    pub z: i32,
}

impl Node {
    /// Points from one of its points to the next.
    pub fn step(&self) -> i32 {
        1 << self.level
    }

    /// The points it covers.
    pub fn area(&self) -> Area {
        let wide = TILE << self.level;
        let from = (self.x * wide, self.z * wide);
        Area {
            from,
            to: (from.0 + wide, from.1 + wide),
        }
    }

    pub fn parent(&self) -> Node {
        Node {
            level: self.level + 1,
            x: self.x >> 1,
            z: self.z >> 1,
        }
    }

    fn children(&self) -> [Node; 4] {
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, z)| Node {
            level: self.level - 1,
            x: self.x * 2 + x,
            z: self.z * 2 + z,
        })
    }

    /// Whether any of it is part of the land.
    fn is_on(&self, land: &Land) -> bool {
        let Some([w, d]) = land.size() else {
            return true;
        };
        let half = [w, d].map(|s| (s / land.spacing() / 2.0).round() as i32);
        let area = self.area();
        area.from.0 < half[0]
            && area.to.0 > -half[0]
            && area.from.1 < half[1]
            && area.to.1 > -half[1]
    }

    /// How far a place on the plane is from it.
    fn distance(&self, spacing: f32, x: f32, z: f32) -> f32 {
        let area = self.area();
        let away = |v: f32, from: i32, to: i32| {
            (from as f32 * spacing - v)
                .max(v - to as f32 * spacing)
                .max(0.0)
        };
        let dx = away(x, area.from.0, area.to.0);
        let dz = away(z, area.from.1, area.to.1);
        (dx * dx + dz * dz).sqrt()
    }
}

/// What it takes to draw a square: 33 by 33 points, along X first.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub node: Node,
    pub heights: Vec<f32>,
    /// Which way each point faces, from 0 for -1 to 255 for 1. The fourth is
    /// 255 where there is a hole in the cell that begins at the point.
    pub facing: Vec<[u8; 4]>,
    /// How thickly each ground lies over those before it, from 0 to 255.
    pub layers: [Vec<[u8; 4]>; 2],
    /// Its lowest and highest height.
    pub range: [f32; 2],
}

impl Tile {
    /// Works it out, which takes about a thousand points of the land.
    pub fn build(land: &Land, node: Node) -> Self {
        let step = node.step();
        let from = node.area().from;
        // One more point around it, to see which way the edge faces.
        let wide = POINTS + 2;
        let mut around = Vec::with_capacity(wide * wide);
        for j in -1..=TILE + 1 {
            for i in -1..=TILE + 1 {
                around.push(land.point(from.0 + i * step, from.1 + j * step));
            }
        }
        let count = POINTS * POINTS;
        let mut tile = Self {
            node,
            heights: Vec::with_capacity(count),
            facing: Vec::with_capacity(count),
            layers: [Vec::with_capacity(count), Vec::with_capacity(count)],
            range: [f32::MAX, f32::MIN],
        };
        let far = 2.0 * step as f32 * land.spacing();
        for j in 0..=TILE {
            for i in 0..=TILE {
                let at = (j as usize + 1) * wide + i as usize + 1;
                let height = around[at];
                let normal = Vec3::new(
                    around[at - 1] - around[at + 1],
                    far,
                    around[at - wide] - around[at + wide],
                )
                .normalize();
                let (px, pz) = (from.0 + i * step, from.1 + j * step);
                let hole = land.is_hole(px + step / 2, pz + step / 2);
                let unit = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u8;
                tile.heights.push(height);
                tile.facing.push([
                    unit(normal.x),
                    unit(normal.y),
                    unit(normal.z),
                    if hole { 255 } else { 0 },
                ]);
                let layers = land.layers(px, pz, height, normal);
                let [a, b, c, d, e, f, g, h] = layers.map(|t| (t * 255.0).round() as u8);
                tile.layers[0].push([a, b, c, d]);
                tile.layers[1].push([e, f, g, h]);
                tile.range = [tile.range[0].min(height), tile.range[1].max(height)];
            }
        }
        tile
    }
}

/// How far and how finely a terrain is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetailSettings {
    /// How far one sees, in units.
    pub distance: f32,
    /// How far detail reaches: 2 is twice as far as 1.
    pub detail: f32,
}

impl Default for DetailSettings {
    fn default() -> Self {
        Self {
            distance: 4000.0,
            detail: 1.0,
        }
    }
}

/// A square to draw.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub tile: Arc<Tile>,
    /// The one it turns into further away. The largest have none.
    pub parent: Option<Arc<Tile>>,
    /// From how far on it turns into the parent, and where it is done.
    pub turns: [f32; 2],
    /// How much of the parent it is at least, because it has just come.
    pub late: f32,
}

struct Kept {
    /// `None` while it is on its way for the first time.
    tile: Option<Arc<Tile>>,
    /// The land changed since it was made.
    stale: bool,
    asked: bool,
    used: u64,
    /// Seconds since it is drawn.
    shown: Option<f32>,
}

/// Keeps the squares for one terrain seen from one place.
#[derive(Default)]
pub struct Detail {
    kept: HashMap<Node, Kept>,
    drawn: Vec<Drawn>,
    updates: u64,
    above: f32,
    settings: DetailSettings,
}

impl Detail {
    pub fn new() -> Self {
        Self::default()
    }

    /// Finds out what to draw from `eye`, in the terrain's space, `seconds`
    /// after the last time. Returns the squares that are missing or out of
    /// date, the most urgent first. Make them with [`Tile::build`] and hand
    /// them to [`Self::insert`]; each is asked for once.
    pub fn update(
        &mut self,
        land: &Land,
        eye: Vec3,
        settings: DetailSettings,
        seconds: f32,
    ) -> Vec<Node> {
        self.updates += 1;
        self.settings = DetailSettings {
            distance: sensible(settings.distance, 16.0, 200_000.0),
            detail: sensible(settings.detail, 0.25, 8.0),
        };
        let above = (eye.y - land.surface(eye.x, eye.z).0).abs();
        self.above = above;
        let view = View {
            land,
            x: eye.x,
            z: eye.z,
            above,
            first: TILE as f32 * land.spacing() * REACH * self.settings.detail,
        };
        let mut roots = Vec::new();
        let mut top = 0;
        while top + 1 < LEVELS && view.reach(top) < self.settings.distance {
            top += 1;
        }
        let wide = (TILE << top) as f32 * land.spacing();
        let cells = |v: f32| {
            let from = ((v - self.settings.distance) / wide).floor() as i32;
            let to = ((v + self.settings.distance) / wide).floor() as i32;
            from..=to
        };
        for z in cells(eye.z) {
            for x in cells(eye.x) {
                let node = Node { level: top, x, z };
                if node.is_on(land)
                    && node.distance(land.spacing(), eye.x, eye.z) < self.settings.distance
                {
                    roots.push(node);
                }
            }
        }

        let mut wanted = Vec::new();
        let mut next = roots.clone();
        while let Some(node) = next.pop() {
            wanted.push(node);
            if view.splits(node) {
                next.extend(node.children().into_iter().filter(|c| c.is_on(land)));
            }
        }
        for &node in &wanted {
            let kept = self.kept.entry(node).or_insert(Kept {
                tile: None,
                stale: true,
                asked: false,
                used: 0,
                shown: None,
            });
            kept.used = self.updates;
        }

        // Late ones grow out of what was there instead of them.
        let first_time = self.drawn.is_empty();
        let mut drawn = HashSet::new();
        for root in roots {
            self.draw(&view, root, &mut drawn);
        }
        for (node, kept) in &mut self.kept {
            kept.shown = match kept.shown {
                _ if !drawn.contains(node) => None,
                Some(t) => Some(t + seconds.max(0.0)),
                None if first_time => Some(APPEARS),
                None => Some(0.0),
            };
        }
        let mut order: Vec<Node> = drawn.into_iter().collect();
        order.sort_unstable();
        self.drawn = order
            .into_iter()
            .map(|node| {
                let kept = &self.kept[&node];
                let parent = self.kept.get(&node.parent());
                let reach = view.reach(node.level);
                Drawn {
                    tile: kept.tile.clone().expect("only those are drawn"),
                    parent: parent.and_then(|p| p.tile.clone()),
                    turns: [reach * TURNS_FROM, reach * 0.98],
                    late: 1.0 - (kept.shown.unwrap_or(0.0) / APPEARS).min(1.0),
                }
            })
            .collect();

        let updates = self.updates;
        self.kept.retain(|_, k| k.used + KEPT > updates);
        let mut missing: Vec<Node> = wanted
            .into_iter()
            .filter(|n| self.kept[n].stale && !self.kept[n].asked)
            .collect();
        // What replaces a finer one first, then from coarse to fine and from
        // near to far.
        missing.sort_by(|a, b| {
            let new = |n: &Node| self.kept[n].tile.is_none();
            let far = |n: &Node| n.distance(land.spacing(), eye.x, eye.z);
            new(a)
                .cmp(&new(b))
                .then(b.level.cmp(&a.level))
                .then(far(a).total_cmp(&far(b)))
                .then(a.cmp(b))
        });
        for node in &missing {
            let kept = self.kept.get_mut(node).expect("wanted");
            (kept.asked, kept.stale) = (true, false);
        }
        missing
    }

    fn draw(&self, view: &View<'_>, node: Node, out: &mut HashSet<Node>) {
        let there = |n: &Node| self.kept.get(n).is_some_and(|k| k.tile.is_some());
        if view.splits(node) {
            let children = node.children();
            let on = || children.iter().filter(|c| c.is_on(view.land));
            if on().all(there) {
                on().for_each(|c| self.draw(view, *c, out));
                return;
            }
        }
        if there(&node) {
            out.insert(node);
        }
    }

    /// Takes in a square that was asked for.
    pub fn insert(&mut self, tile: Tile) {
        if let Some(kept) = self.kept.get_mut(&tile.node) {
            kept.tile = Some(Arc::new(tile));
            kept.asked = false;
        }
    }

    /// A square that was asked for doesn't come. It is asked for again.
    pub fn failed(&mut self, node: Node) {
        if let Some(kept) = self.kept.get_mut(&node) {
            (kept.asked, kept.stale) = (false, true);
        }
    }

    /// Whether a square was of use in the last update.
    pub fn is_wanted(&self, node: Node) -> bool {
        self.kept.get(&node).is_some_and(|k| k.used == self.updates)
    }

    /// The land changed there: the squares that show it are made again, and
    /// shown as they are until then.
    pub fn changed(&mut self, area: Area) {
        for (node, kept) in &mut self.kept {
            if node.area().touches(&area.grown(node.step())) {
                kept.stale = true;
            }
        }
    }

    /// Everything is made again at once, and nothing is shown until then:
    /// for another land.
    pub fn clear(&mut self) {
        self.kept.clear();
        self.drawn.clear();
    }

    /// What to draw, as of the last update.
    pub fn drawn(&self) -> &[Drawn] {
        &self.drawn
    }

    /// How high the eye was above the ground, which counts as distance.
    pub fn above(&self) -> f32 {
        self.above
    }

    /// Whether squares are still on their way.
    pub fn is_loading(&self) -> bool {
        self.kept
            .values()
            .any(|k| k.used == self.updates && (k.asked || k.stale))
    }

    /// How many squares are kept.
    pub fn len(&self) -> usize {
        self.kept.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    /// The coarsest and finest level that is drawn.
    pub fn levels(&self) -> BTreeMap<u32, usize> {
        let mut levels = BTreeMap::new();
        for d in &self.drawn {
            *levels.entry(d.tile.node.level).or_default() += 1;
        }
        levels
    }
}

fn sensible(v: f32, low: f32, high: f32) -> f32 {
    if v.is_finite() {
        v.clamp(low, high)
    } else {
        low
    }
}

struct View<'a> {
    land: &'a Land,
    x: f32,
    z: f32,
    /// How far the eye is above the ground.
    above: f32,
    /// How far the finest level reaches.
    first: f32,
}

impl View<'_> {
    fn reach(&self, level: u32) -> f32 {
        self.first * (1u64 << level) as f32
    }

    /// Whether something finer has to take the place of `node`.
    fn splits(&self, node: Node) -> bool {
        let flat = node.distance(self.land.spacing(), self.x, self.z);
        node.level > 0 && flat.hypot(self.above) < self.reach(node.level - 1)
    }
}
