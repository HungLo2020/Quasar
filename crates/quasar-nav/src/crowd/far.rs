//! Long ways: from tile to tile first, and only then from place to place.
//!
//! A tile knows where one can go on to the tiles beside it, and how far it is
//! between those gates. A search over them looks at a few gates where one over
//! the places would look at hundreds.

use super::links::{Hop, Hops};
use super::map::{DETOUR, Places, Spot, TILE, Tile, View, tile_of};
use crate::{Graph, Neighbor, SearchOptions, astar_toward};
use quasar_core::FxHashSet;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// The ways through a tile.
pub(super) struct Ways {
    /// Where ways come in from other tiles, or go out to them.
    gates: Vec<Spot>,
    /// Which gate leads out to where, and how far that is.
    out: Vec<(u16, Neighbor<Spot>)>,
    /// How far it is from each gate to each other one inside of the tile.
    /// Infinite where there is no way.
    far: Vec<f32>,
}

impl Ways {
    pub fn new(view: &View, at: (i32, i32)) -> Self {
        let mut ways = Self {
            gates: Vec::new(),
            out: Vec::new(),
            far: Vec::new(),
        };
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            for (from, to) in crossings(view, at, (dx, dz)) {
                let gate = ways.gate(from);
                ways.out.push((gate, to));
            }
            for (_, to) in crossings(view, (at.0 + dx, at.1 + dz), (-dx, -dz)) {
                ways.gate(to.node);
            }
        }
        // Links are taken from the tile they start in.
        let ends = view.hops().into_iter().flat_map(Hops::ends);
        let mut ends: Vec<_> = ends.filter(|end| tile_of(end.column) == at).collect();
        ends.sort_unstable();
        ends.into_iter().for_each(|end| _ = ways.gate(end));
        if ways.gates.len() > 1 {
            let inside = Inside::new(view, at);
            for from in &ways.gates {
                if inside.open {
                    let gates = ways.gates.iter();
                    ways.far.extend(gates.map(|to| view.across(*from, *to)));
                    continue;
                }
                let far = inside.from(*from);
                let gates = ways.gates.iter();
                ways.far.extend(gates.map(|to| far[inside.tile.index(*to)]));
            }
        } else {
            ways.far.resize(ways.gates.len(), 0.0);
        }
        ways
    }

    fn gate(&mut self, spot: Spot) -> u16 {
        let known = self.gates.iter().position(|g| *g == spot);
        known.unwrap_or_else(|| {
            self.gates.push(spot);
            self.gates.len() - 1
        }) as u16
    }
}

/// Where one can go from a tile to the one beside it: the middle of every
/// stretch along which that is so.
fn crossings(view: &View, at: (i32, i32), (dx, dz): (i32, i32)) -> Vec<(Spot, Neighbor<Spot>)> {
    let both = |a: Spot, b: Spot| {
        let one = |a: Spot, b: Spot| {
            let by = (b.column.0 - a.column.0, b.column.1 - a.column.1);
            view.step((a, view.height(a)), by.0, by.1)
                .is_some_and(|(to, _)| to == b)
        };
        one(a, b) && one(b, a)
    };
    let mut stretches: Vec<Vec<(Spot, Neighbor<Spot>)>> = Vec::new();
    for i in 0..TILE {
        let along = |d: i32| if d == 0 { i } else { (d.max(0)) * (TILE - 1) };
        let column = (at.0 * TILE + along(dx), at.1 * TILE + along(dz));
        for spot in view.spots(column) {
            let Some((to, cost)) = view.go((spot, view.height(spot)), dx, dz) else {
                continue;
            };
            let to = Neighbor::new(to, cost);
            let goes_on = stretches.iter_mut().find(|stretch| {
                stretch.last().is_some_and(|(a, b)| {
                    let beside = (a.column.0 - column.0).abs() + (a.column.1 - column.1).abs() == 1;
                    beside && both(*a, spot) && both(b.node, to.node)
                })
            });
            match goes_on {
                Some(stretch) => stretch.push((spot, to)),
                None => stretches.push(vec![(spot, to)]),
            }
        }
    }
    let middles = stretches.iter().map(|s| s[s.len() / 2]);
    middles.collect()
}

/// The places in a tile and the steps between them.
struct Inside {
    tile: std::sync::Arc<Tile>,
    steps: Vec<[(u16, f32); 8]>,
    /// Nothing is in the way in it.
    open: bool,
}

const NOWHERE: u16 = u16::MAX;

impl Inside {
    fn new(view: &View, at: (i32, i32)) -> Self {
        let tile = view.tile(at);
        let mut steps = vec![[(NOWHERE, 0.0); 8]; tile.len()];
        let mut to = Vec::with_capacity(8);
        for i in 0..TILE * TILE {
            let column = (at.0 * TILE + i % TILE, at.1 * TILE + i / TILE);
            for spot in tile.spots(column) {
                to.clear();
                view.steps_in(&tile, at, (spot, tile.height(spot)), &mut to);
                for (slot, to) in steps[tile.index(spot)].iter_mut().zip(&to) {
                    *slot = (tile.index(to.node) as u16, to.cost);
                }
            }
        }
        let side = (TILE - 2) as usize;
        let inner = steps.iter().filter(|s| s[7].0 != NOWHERE).count();
        let open = tile.len() == (TILE * TILE) as usize && inner == side * side;
        Self { tile, steps, open }
    }

    /// How far it is from a place to every other one.
    fn from(&self, spot: Spot) -> Vec<f32> {
        let mut far = vec![f32::INFINITY; self.steps.len()];
        let mut open = BinaryHeap::new();
        far[self.tile.index(spot)] = 0.0;
        open.push(Reverse((0u32, self.tile.index(spot) as u16)));
        while let Some(Reverse((cost, at))) = open.pop() {
            // Bits of numbers above 0 are in the order of the numbers.
            let cost = f32::from_bits(cost);
            if cost > far[usize::from(at)] {
                continue;
            }
            for (to, more) in self.steps[usize::from(at)] {
                if to == NOWHERE {
                    break;
                }
                let cost = cost + more;
                if cost < far[usize::from(to)] {
                    far[usize::from(to)] = cost;
                    open.push(Reverse((cost.to_bits(), to)));
                }
            }
        }
        far
    }
}

/// All gates, and both ends of a way.
struct Gates<'a, 'm> {
    view: &'a View<'m>,
    start: Spot,
    first: Vec<Neighbor<Spot>>,
    goal: Option<Spot>,
    /// The gates of the goal's tile, and how far it is from each.
    last: Vec<Neighbor<Spot>>,
    /// The links, and the kinds of those to take.
    hops: Option<(&'a Hops<Spot>, u32)>,
}

impl Graph for Gates<'_, '_> {
    type Node = Spot;

    fn neighbors(&self, node: Spot, output: &mut Vec<Neighbor<Spot>>) {
        self.walk(node, output);
        if let Some((hops, kinds)) = self.hops {
            hops.neighbors(node, kinds, output);
        }
    }
}

impl Gates<'_, '_> {
    /// Where one can go without links.
    fn walk(&self, node: Spot, output: &mut Vec<Neighbor<Spot>>) {
        if node == self.start {
            output.extend_from_slice(&self.first);
        }
        if let Some(goal) = self.goal {
            let ends = self.last.iter().filter(|gate| gate.node == node);
            output.extend(ends.map(|gate| Neighbor::new(goal, gate.cost)));
        }
        let ways = self.view.ways(tile_of(node.column));
        let Some(i) = ways.gates.iter().position(|gate| *gate == node) else {
            return;
        };
        let out = ways.out.iter().filter(|(gate, _)| usize::from(*gate) == i);
        output.extend(out.map(|(_, to)| *to));
        let far = &ways.far[i * ways.gates.len()..];
        let others = ways.gates.iter().zip(far);
        output.extend(
            others
                .filter(|(gate, cost)| cost.is_finite() && **gate != node)
                .map(|(gate, cost)| Neighbor::new(*gate, *cost)),
        );
    }
}

/// The gates the exact way is looked for at a time.
const STAGE: usize = 8;

/// A way from place to place that was found from tile to tile.
pub(super) struct Far {
    pub nodes: Vec<Spot>,
    pub reached: bool,
    /// It gave up before it got there.
    pub cut_short: bool,
    /// The nodes from which a link leads to the next one.
    pub hops: Vec<(usize, Hop<Spot>)>,
}

/// Looks for a way between two places, at no more than `most` gates. `left` is
/// how far it is to the goal, about.
pub(super) fn corridor(
    view: &View,
    start: Spot,
    goal: Option<Spot>,
    left: impl Fn(Spot) -> f32,
    most: usize,
    hops: Option<(&Hops<Spot>, u32)>,
) -> Option<Far> {
    let gates_of = |at: (i32, i32)| view.ways(at).gates.clone();
    let from = tile_of(start.column);
    let inside = Inside::new(view, from);
    let far = inside.from(start);
    let reached = |to: Spot| {
        let cost = far[inside.tile.index(to)];
        cost.is_finite().then(|| Neighbor::new(to, cost))
    };
    let mut first: Vec<_> = gates_of(from).into_iter().filter_map(reached).collect();
    let mut last = Vec::new();
    if let Some(goal) = goal {
        let to = tile_of(goal.column);
        if to == from {
            first.extend(reached(goal));
        }
        let inside = Inside::new(view, to);
        last.extend(gates_of(to).into_iter().filter_map(|gate| {
            let cost = inside.from(gate)[inside.tile.index(goal)];
            cost.is_finite().then(|| Neighbor::new(gate, cost))
        }));
    }
    let gates = Gates {
        view,
        start,
        first,
        goal,
        last,
        hops,
    };
    let options = SearchOptions {
        max_visited: most,
        ..Default::default()
    };
    let found = astar_toward(&gates, start, goal, |s| left(s) * DETOUR, options)?;
    let mut far = Far {
        nodes: vec![start],
        reached: found.reached,
        cut_short: !found.reached && found.path.visited > most,
        hops: Vec::new(),
    };
    let way = found.path.nodes;
    let taken = match hops {
        Some((hops, kinds)) => hops.taken(&way, kinds, |spot, near| gates.walk(spot, near)),
        None => Vec::new(),
    };
    // Every part between two links on its own.
    let mut first = 0;
    for (last, hop) in taken {
        exact(view, &way[first..=last], &mut far.nodes)?;
        far.hops.push((far.nodes.len() - 1, hop));
        far.nodes.push(hop.to);
        first = last + 1;
    }
    exact(view, &way[first..], &mut far.nodes)?;
    if !far.reached && !far.cut_short {
        // The place nearest to the goal need not be a gate.
        let end = *far.nodes.last()?;
        let only = around(&[end]);
        let places = Places {
            view,
            only: Some(&only),
            hops: None,
        };
        let end = astar_toward(&places, end, goal, left, SearchOptions::default())?;
        far.nodes.extend(end.path.nodes.into_iter().skip(1));
    }
    Some(far)
}

/// Puts the exact way along some gates after the one to the first of them.
fn exact(view: &View, gates: &[Spot], way: &mut Vec<Spot>) -> Option<()> {
    // In stages. Each looks twice as far as it goes, so that
    // the way does not bend for gates it need not go through.
    let last = gates.len() - 1;
    let (mut from, mut before) = (0, 0);
    while from < last {
        let (next, to) = ((from + STAGE).min(last), (from + 2 * STAGE).min(last));
        // With the tiles of the stage before: the rest of its way is one.
        let only = around(&gates[before..=to]);
        before = from;
        let end = gates[to];
        let mut nodes = near(view, *way.last()?, end, &only)?;
        from = next;
        if to == last {
            from = last;
        } else {
            let away = |spot: &Spot| {
                let by = |i: fn((i32, i32)) -> i32| (i(spot.column) - i(gates[next].column)).pow(2);
                by(|c| c.0) + by(|c| c.1)
            };
            let cut = (0..nodes.len()).min_by_key(|i| away(&nodes[*i]))?;
            nodes.truncate(cut + 1);
        }
        way.extend(nodes.into_iter().skip(1));
    }
    Some(())
}

/// The tiles some gates are in, and those that touch them.
fn around(gates: &[Spot]) -> FxHashSet<(i32, i32)> {
    let tiles = gates.iter().flat_map(|gate| {
        let (x, z) = tile_of(gate.column);
        (-1..=1).flat_map(move |dx| (-1..=1).map(move |dz| (x + dx, z + dz)))
    });
    tiles.collect()
}

/// The way to a place that can be reached inside of some tiles.
fn near(view: &View, from: Spot, to: Spot, only: &FxHashSet<(i32, i32)>) -> Option<Vec<Spot>> {
    let places = Places {
        view,
        only: Some(only),
        hops: None,
    };
    let left = |spot| view.across(spot, to) * DETOUR;
    let found = astar_toward(&places, from, Some(to), left, SearchOptions::default())?;
    Some(found.path.nodes)
}

#[cfg(test)]
mod tests {
    use super::super::links::{Link, Links};
    use super::super::map::{Fit, Ground, Map, Route};
    use super::*;
    use quasar_math::Vec3;
    use std::sync::Arc;

    /// Level ground with holes in it.
    struct Plan<F>(F);

    impl<F: Fn([f32; 2]) -> bool + Send + Sync> Ground for Plan<F> {
        #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
        fn areas(&self) -> super::super::Areas {
            super::super::Areas::new()
        }

        fn tile(&self, _: &Fit, cell: f32, at: (i32, i32)) -> Tile {
            Tile::new(at, cell, |at, floors| {
                if (self.0)(at) {
                    floors.push(0.0);
                }
            })
        }

        #[cfg(feature = "crowd2d")]
        fn column(&self, _: &Fit, _: f32) -> super::super::side::Column {
            Default::default()
        }

        #[cfg(feature = "crowd2d")]
        fn tiles(&self) -> Option<[f32; 2]> {
            None
        }
    }

    fn map(free: impl Fn([f32; 2]) -> bool + Send + Sync + 'static) -> Map {
        let fit = Fit {
            radius: 0.5,
            height: 2.0,
            step: 0.3,
            slope: 0.8,
            wade: 1.0,
            layers: [u32::MAX; 2],
        };
        Map::new(Arc::new(Plan(free)), Arc::default(), fit, 1.0, false)
    }

    fn length(route: &Route) -> f32 {
        let pairs = route.points.windows(2);
        pairs.map(|p| p[0].distance(p[1])).sum()
    }

    /// The whole way at once, over all places.
    fn at_once(map: &Map, from: Vec3, to: Vec3) -> Option<f32> {
        let view = map.view();
        let (start, goal) = (view.near(from, 2.0, true)?, view.near(to, 4.0, false)?);
        let places = Places {
            view: &view,
            only: None,
            hops: None,
        };
        let left = |spot| view.across(spot, goal);
        let found = astar_toward(&places, start, Some(goal), left, SearchOptions::default())?;
        found.reached.then_some(found.path.cost as f32)
    }

    /// Blocks of 4 by 4 with walls between them, some of them open.
    fn rooms(seed: u32, open: u32) -> impl Fn([f32; 2]) -> bool + Send + Sync {
        move |[x, z]| {
            let (x, z) = (x.floor() as i32, z.floor() as i32);
            if !(0..300).contains(&x) || !(0..300).contains(&z) {
                return false;
            }
            let (left, back) = (x % 5 == 0, z % 5 == 0);
            let door = |way: u32| {
                let mut hash = seed ^ way;
                for v in [x / 5, z / 5] {
                    hash = (hash ^ v as u32).wrapping_mul(0x9E37_79B1);
                    hash ^= hash >> 15;
                }
                hash % 100 < open
            };
            match (left, back) {
                (false, false) => true,
                (true, true) => false,
                (true, false) => door(1),
                (false, true) => door(2),
            }
        }
    }

    #[test]
    fn long_ways_get_there_and_are_short() {
        let (from, to) = (Vec3::new(2.5, 0.0, 2.5), Vec3::new(297.5, 0.0, 292.5));
        let mut found = 0;
        for seed in 0..12 {
            // From mazes that often have no way through to open ones.
            let map = map(rooms(seed, 52 + seed * 4));
            let route = map.route(from, to, 1_000_000, 0).unwrap();
            let shortest = at_once(&map, from, to);
            assert_eq!(route.reached, shortest.is_some(), "{seed}");
            for pair in route.points.windows(2) {
                assert!(map.open(pair[0], pair[1]), "{seed}: {pair:?}");
            }
            if let Some(shortest) = shortest {
                found += 1;
                // The shortest over the grid turns by 45 degrees only.
                assert!(length(&route) < shortest * 1.12, "{seed}");
            }
        }
        assert!((5..12).contains(&found), "{found}");
    }

    #[test]
    fn ways_over_links_are_short_too() {
        let (mut reached, mut taken) = (0, 0);
        for seed in 0..16u32 {
            let mut hash = seed + 1;
            let mut next = |most: u32| {
                hash = hash.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (hash >> 8) % most
            };
            let mut place = || Vec3::new(next(60) as f32, 0.0, next(60) as f32) * 5.0 + 2.5;
            let links = (0..80).map(|id| {
                let (from, to) = (place(), place());
                let link = Link {
                    from: from.with_y(0.0),
                    to: to.with_y(0.0),
                    both_ways: id % 3 == 0,
                    cost: [0.0, 0.3, 1.0, 2.0][id % 4],
                    kinds: u32::from(id % 5 == 0),
                    ..Default::default()
                };
                (id as u64, link)
            });
            let links: Vec<_> = links.collect();
            let mut map = map(rooms(seed, 50 + seed * 3));
            map.links = Arc::new(Links::new(links.iter().copied()));
            let (from, to) = (Vec3::new(2.5, 0.0, 2.5), Vec3::new(297.5, 0.0, 292.5));
            let route = map.route(from, to, 1_000_000, 0).unwrap();
            let view = map.view();
            let places = Places {
                view: &view,
                only: None,
                hops: map.hops().map(|hops| (hops, 0)),
            };
            let start = view.near(from, 2.0, true).unwrap();
            let goal = view.near(to, 4.0, false);
            let found = astar_toward(&places, start, goal, |_| 0.0, SearchOptions::default());
            let found = found.unwrap();
            assert_eq!(route.reached, found.reached, "{seed}");
            let mut length = length(&route);
            for ride in &route.links {
                let (from, to) = (route.points[ride.at], route.points[ride.at + 1]);
                let (_, link) = links[ride.link as usize];
                assert!([link.from, link.to] == [from, to] || link.both_ways);
                assert!([link.from, link.to] == [from, to] || [link.to, link.from] == [from, to]);
                assert_eq!(link.kinds, 0);
                length += ride.cost - from.distance(to);
            }
            for (i, pair) in route.points.windows(2).enumerate() {
                let ride = route.links.iter().any(|ride| ride.at == i);
                assert!(ride || map.open(pair[0], pair[1]), "{seed}: {pair:?}");
            }
            if found.reached {
                reached += 1;
                taken += route.links.len();
                let shortest = found.path.cost as f32;
                assert!(length < shortest * 1.15, "{seed}: {length} {shortest}");
            }
        }
        assert!(reached >= 8 && taken > 12, "{reached} {taken}");
    }

    #[test]
    fn a_door_far_away_opens_and_closes() {
        let wall = |door: bool| move |[x, z]: [f32; 2]| x.floor() != 150.0 || (door && z < 1.0);
        let inside = |[x, z]: [f32; 2]| (0.0..300.0).contains(&x) && (0.0..200.0).contains(&z);
        let field = |door| move |at: [f32; 2]| inside(at) && wall(door)(at);
        let (from, to) = (Vec3::new(5.5, 0.0, 190.5), Vec3::new(295.5, 0.0, 190.5));
        let shut = map(field(false));
        assert!(!shut.route(from, to, 1_000_000, 0).unwrap().reached);
        let door = [[[150.0, 0.0], [151.0, 1.0]]];
        let open = shut.renewed(Arc::new(Plan(field(true))), Arc::default(), &door);
        let route = open.route(from, to, 1_000_000, 0).unwrap();
        assert_eq!(
            route,
            map(field(true)).route(from, to, 1_000_000, 0).unwrap()
        );
        assert!(route.reached);
        let shut = open.renewed(Arc::new(Plan(field(false))), Arc::default(), &door);
        assert!(!shut.route(from, to, 1_000_000, 0).unwrap().reached);
        // Whoever still looks at the world as it was is not disturbed.
        assert_eq!(open.route(from, to, 1_000_000, 0).unwrap(), route);
    }

    #[test]
    fn it_forgets_where_nobody_goes() {
        let map = map(|_| true);
        for i in 0..40 {
            let at = Vec3::new(0.0, 0.0, i as f32 * 1000.0);
            for tile in 0..1024 {
                map.view().tile((tile % 32, tile / 32 + i * 64));
            }
            assert!(map.route(at, at + Vec3::X * 9.0, 100, 0).unwrap().reached);
        }
        let (least, most) = (super::super::map::KEPT / 2, super::super::map::KEPT * 5 / 4);
        assert!(
            (least..most).contains(&map.known_tiles()),
            "{}",
            map.known_tiles()
        );
    }
}
