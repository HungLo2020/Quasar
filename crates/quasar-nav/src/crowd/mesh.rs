//! Triangles over the places an agent can be.
//!
//! Each tile of the map is cut into regions: places that hang together, no two
//! of them above each other. The outline of a region follows its walls as
//! straight as it can without leaving it, and touches other regions along
//! exactly the edges they have too. Triangles fill the outlines.

use super::map::{Spot, TILE, View, tile_of};
use super::outline::{Corner, fill, straight_border, straight_wall};
use quasar_core::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::sync::Arc;

/// What a mesh is made of: its corners, and three of them for each triangle.
pub(super) type Triangles = (Vec<[f32; 3]>, Vec<[u32; 3]>);

/// The tile a region is in, and which one of that tile it is.
type Region = ((i32, i32), u16);

/// The ways to the four columns beside one, against the clock.
const SIDES: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

/// The region of every place in a tile.
type Regions = Arc<[u16]>;

/// The places beside one, on each side.
type Beside = [Option<Spot>; 4];

const NONE: u16 = u16::MAX;

/// Covers everything between two places, of which every column between
/// `least` and `most` belongs to it.
pub(super) fn mesh(view: &View, least: [f32; 3], most: [f32; 3]) -> Triangles {
    let column = |at: [f32; 3]| view.column([at[0], at[2]]);
    let mut maker = Maker {
        view,
        least: column(least),
        most: column(most),
        heights: [least[1], most[1]],
        regions: RefCell::default(),
        steps: RefCell::default(),
        corners: FxHashMap::default(),
        sides: FxHashMap::default(),
        made: Triangles::default(),
        #[cfg(test)]
        of: Vec::new(),
    };
    maker.all();
    maker.made
}

struct Maker<'a, 'm> {
    view: &'a View<'m>,
    least: (i32, i32),
    most: (i32, i32),
    heights: [f32; 2],
    /// The region of every place in a tile.
    regions: RefCell<FxHashMap<(i32, i32), Regions>>,
    /// What is beside every place in a tile.
    steps: RefCell<FxHashMap<(i32, i32), Vec<Beside>>>,
    /// The corners of columns that are in the mesh, with their heights.
    corners: FxHashMap<(i32, i32), Vec<(f32, u32)>>,
    /// How many triangles have the side between two corners.
    sides: FxHashMap<(u32, u32), u8>,
    made: Triangles,
    /// The region of every triangle.
    #[cfg(test)]
    of: Vec<Region>,
}

/// An edge of a column with the end of its region, from a corner to the next.
#[derive(Clone, Copy)]
struct Edge {
    corner: Corner,
    beyond: Option<Region>,
}

impl Maker<'_, '_> {
    fn all(&mut self) {
        let (from, to) = (tile_of(self.least), tile_of(self.most));
        for z in from.1..=to.1 {
            for x in from.0..=to.0 {
                self.tile((x, z));
            }
        }
    }

    /// Whether a place is to be covered.
    fn counts(&self, spot: Spot) -> bool {
        let (x, z) = spot.column;
        let height = self.view.height(spot);
        (self.least.0..=self.most.0).contains(&x)
            && (self.least.1..=self.most.1).contains(&z)
            && (self.heights[0]..=self.heights[1]).contains(&height)
            && !self.view.is_deep(spot)
    }

    /// The place beside another one, if one can go there and back.
    fn beside(&self, spot: Spot, side: usize) -> Option<Spot> {
        let at = tile_of(spot.column);
        let index = self.view.tile(at).index(spot);
        if let Some(known) = self.steps.borrow().get(&at) {
            return known[index][side];
        }
        let tile = self.view.tile(at);
        let mut steps = vec![[None; 4]; tile.len()];
        for i in 0..TILE * TILE {
            let column = (at.0 * TILE + i % TILE, at.1 * TILE + i / TILE);
            for spot in tile.spots(column).filter(|spot| self.counts(*spot)) {
                steps[tile.index(spot)] = [0, 1, 2, 3].map(|side| self.look_beside(spot, side));
            }
        }
        let to = steps[index][side];
        self.steps.borrow_mut().insert(at, steps);
        to
    }

    fn look_beside(&self, spot: Spot, side: usize) -> Option<Spot> {
        let (dx, dz) = SIDES[side];
        let go = |from: Spot, dx, dz| self.view.step((from, self.view.height(from)), dx, dz);
        let (to, _) = go(spot, dx, dz)?;
        let back = go(to, -dx, -dz).is_some_and(|(back, _)| back == spot);
        (back && self.counts(to)).then_some(to)
    }

    /// The regions of the places in a tile.
    fn regions(&self, at: (i32, i32)) -> Regions {
        if let Some(known) = self.regions.borrow().get(&at) {
            return known.clone();
        }
        let tile = self.view.tile(at);
        let columns = (0..TILE * TILE).map(|i| (at.0 * TILE + i % TILE, at.1 * TILE + i / TILE));
        let spots = columns.flat_map(|column| tile.spots(column));
        let spots: Vec<Spot> = spots.filter(|spot| self.counts(*spot)).collect();
        let mut regions = vec![NONE; tile.len()];
        let mut parts = vec![(spots, TILE)];
        let mut count = 0;
        while let Some((spots, side)) = parts.pop() {
            for part in self.apart(spots) {
                let columns: FxHashSet<_> = part.iter().map(|spot| spot.column).collect();
                if columns.len() == part.len() {
                    part.iter().for_each(|s| regions[tile.index(*s)] = count);
                    count += 1;
                    continue;
                }
                // Some of it is above the rest, as on a winding stair. Each
                // quarter is a part of its own then.
                let half = side / 2;
                let quarter = |spot: &Spot| {
                    let (x, z) = spot.column;
                    (x.rem_euclid(side) < half, z.rem_euclid(side) < half)
                };
                for which in [(true, true), (true, false), (false, true), (false, false)] {
                    let spots = part.iter().copied().filter(|spot| quarter(spot) == which);
                    parts.push((spots.collect(), half));
                }
            }
        }
        let regions: Regions = regions.into();
        self.regions.borrow_mut().insert(at, regions.clone());
        regions
    }

    /// Sorts places into those that hang together.
    fn apart(&self, spots: Vec<Spot>) -> Vec<Vec<Spot>> {
        let mut left: FxHashSet<Spot> = spots.iter().copied().collect();
        let mut parts = Vec::new();
        for first in spots {
            if !left.remove(&first) {
                continue;
            }
            let mut part = vec![first];
            let mut next = 0;
            while let Some(spot) = part.get(next).copied() {
                next += 1;
                let beside = (0..4).filter_map(|side| self.beside(spot, side));
                part.extend(beside.filter(|to| left.remove(to)));
            }
            parts.push(part);
        }
        parts
    }

    fn region(&self, spot: Spot) -> Region {
        let at = tile_of(spot.column);
        (at, self.regions(at)[self.view.tile(at).index(spot)])
    }

    fn tile(&mut self, at: (i32, i32)) {
        let tile = self.view.tile(at);
        let regions = self.regions(at);
        let mut seen: FxHashSet<(Spot, usize)> = FxHashSet::default();
        let mut outlines: FxHashMap<u16, Vec<Vec<Edge>>> = FxHashMap::default();
        for i in 0..TILE * TILE {
            let column = (at.0 * TILE + i % TILE, at.1 * TILE + i / TILE);
            for spot in tile.spots(column) {
                let region = regions[tile.index(spot)];
                if region == NONE {
                    continue;
                }
                for side in 0..4 {
                    if self.edge(spot, side).is_ok() && !seen.contains(&(spot, side)) {
                        let outline = self.follow(spot, side, &mut seen);
                        outlines.entry(region).or_default().push(outline);
                    }
                }
            }
        }
        let mut outlines: Vec<_> = outlines.into_iter().collect();
        outlines.sort_unstable_by_key(|(region, _)| *region);
        for (_region, outlines) in outlines {
            let slack = self.view.rise() / 2.0;
            let lines = |straight: bool| {
                let lines = outlines.iter().map(|o| line(o, slack, straight));
                lines.collect::<Vec<_>>()
            };
            // Where walls are so near that their straight lines cross, they
            // are followed exactly.
            let filled = fill(&lines(true)).or_else(|| fill(&lines(false)));
            if filled.as_ref().is_none_or(|f| f.is_empty()) {
                eprintln!("FAILED {at:?} {_region}");
                for o in &outlines {
                    eprintln!(
                        "  {:?}",
                        o.iter()
                            .map(|e| (
                                e.corner.at,
                                (e.corner.height * 100.0) as i32,
                                e.beyond.map(|b| (b.0.0 - at.0, b.0.1 - at.1, b.1))
                            ))
                            .collect::<Vec<_>>()
                    );
                    eprintln!(
                        "   -> {:?}",
                        line(o, self.view.rise() / 2.0, true)
                            .iter()
                            .map(|e| (e.at, (e.height * 1000.0) as i32))
                            .collect::<Vec<_>>()
                    );
                }
            }
            for triangle in filled.unwrap_or_default() {
                let mut triangle = triangle.map(|corner| self.corner(corner));
                let sides = |[a, b, c]: [u32; 3]| [(a, b), (b, c), (c, a)];
                let side = |(a, b): (u32, u32)| (a.min(b), a.max(b));
                if sides(triangle)
                    .iter()
                    .any(|s| self.sides.get(&side(*s)) == Some(&2))
                {
                    // Three can't share a side.
                    triangle = triangle.map(|corner| {
                        let own = self.made.0[corner as usize];
                        self.made.0.push(own);
                        self.made.0.len() as u32 - 1
                    });
                }
                for own in sides(triangle) {
                    *self.sides.entry(side(own)).or_default() += 1;
                }
                self.made.1.push(triangle);
                #[cfg(test)]
                self.of.push((at, _region));
            }
        }
    }

    /// What is behind the edge of a place on a side, or the next place of the
    /// same region.
    fn edge(&self, spot: Spot, side: usize) -> Result<Option<Region>, Spot> {
        let Some(to) = self.beside(spot, side) else {
            return Ok(None);
        };
        let region = self.region(to);
        if region == self.region(spot) {
            Err(to)
        } else {
            Ok(Some(region))
        }
    }

    /// Goes along the edge of a region once around, with the region to the
    /// left.
    fn follow(&self, spot: Spot, side: usize, seen: &mut FxHashSet<(Spot, usize)>) -> Vec<Edge> {
        let mut outline = Vec::new();
        let (mut at, mut to) = (spot, side);
        loop {
            match self.edge(at, to) {
                Ok(beyond) => {
                    if !seen.insert((at, to)) {
                        return outline;
                    }
                    let (x, z) = at.column;
                    let (dx, dz) = [(1, 0), (1, 1), (0, 1), (0, 0)][to];
                    outline.push(Edge {
                        corner: self.height_at(at, (x + dx, z + dz)),
                        beyond,
                    });
                    to = (to + 1) % 4;
                }
                Err(next) => {
                    at = next;
                    to = (to + 3) % 4;
                }
            }
        }
    }

    /// The height at a corner of a column: the middle of those of all places
    /// around it that one can go to. It is the same from each of them.
    fn height_at(&self, spot: Spot, corner: (i32, i32)) -> Corner {
        let touches = |spot: &Spot| {
            let (x, z) = (corner.0 - spot.column.0, corner.1 - spot.column.1);
            (0..=1).contains(&x) && (0..=1).contains(&z)
        };
        let mut around = vec![spot];
        let mut next = 0;
        while let Some(at) = around.get(next).copied() {
            next += 1;
            for to in (0..4).filter_map(|side| self.beside(at, side)) {
                if touches(&to) && !around.contains(&to) {
                    around.push(to);
                }
            }
        }
        around.sort_unstable();
        let heights = around.iter().map(|spot| self.view.height(*spot));
        Corner {
            at: corner,
            height: heights.sum::<f32>() / around.len() as f32,
        }
    }

    /// The number of a corner in the mesh.
    fn corner(&mut self, corner: Corner) -> u32 {
        let known = self.corners.entry(corner.at).or_default();
        let same = known.iter().find(|(h, _)| (h - corner.height).abs() < 1e-3);
        if let Some((_, index)) = same {
            return *index;
        }
        let index = self.made.0.len() as u32;
        known.push((corner.height, index));
        let [x, z] = [corner.at.0, corner.at.1].map(|v| v as f32 * self.view.cell());
        self.made.0.push([x, corner.height, z]);
        index
    }
}

/// The corners that are left of an outline.
fn line(outline: &[Edge], slack: f32, straight: bool) -> Vec<Corner> {
    let count = outline.len();
    let before = |i: usize| &outline[(i + count - 1) % count];
    // Where something else begins behind the edge there has to be a corner:
    // what is there has one too.
    let mut fixed: Vec<usize> = (0..count)
        .filter(|i| before(*i).beyond != outline[*i].beyond)
        .collect();
    if fixed.is_empty() {
        let by = |i: &usize| (outline[*i].corner.at, *i);
        let ends = [(0..count).min_by_key(by), (0..count).max_by_key(by)];
        fixed.extend(ends.into_iter().flatten());
        fixed.sort_unstable();
    }
    let mut line = Vec::new();
    for (i, from) in fixed.iter().enumerate() {
        let to = fixed.get(i + 1).map_or(fixed[0] + count, |to| *to);
        let part: Vec<_> = (*from..=to).map(|i| outline[i % count].corner).collect();
        let mut part = match outline[*from].beyond {
            Some(_) => straight_border(&part, slack),
            None => straight_wall(&part, slack, straight),
        };
        // The next part starts with it.
        part.pop();
        line.extend(part);
    }
    // The wall between two borders was a slit.
    line.dedup_by_key(|corner| corner.at);
    line
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::Graph;
    use crate::navmesh_support::NavMesh;
    use quasar_physics::dim3::PhysicsWorld;
    use quasar_physics::rapier3d::prelude::*;

    /// Walls, boxes, ramps and stairs anywhere, some above others.
    fn level(seed: u64) -> PhysicsWorld {
        let mut seed = seed;
        let mut next = move |from: f32, to: f32| {
            let next = seed.wrapping_mul(6_364_136_223_846_793_005);
            seed = next.wrapping_add(1_442_695_040_888_963_407);
            from + (seed >> 40) as f32 / (1u64 << 24) as f32 * (to - from)
        };
        let mut world = PhysicsWorld::default();
        let ground = ColliderBuilder::cuboid(12.0, 0.5, 12.0);
        world.insert_collider(ground.translation(Vector::new(0.0, -0.5, 0.0)), None);
        for i in 0..26 {
            let at = Vector::new(next(-11.0, 11.0), next(-0.2, 3.5), next(-11.0, 11.0));
            let (half, tilt) = match i % 3 {
                0 => ([next(0.1, 0.4), 1.5, next(1.0, 5.0)], 0.0),
                1 => ([next(0.3, 3.0), 0.15, next(0.3, 3.0)], 0.0),
                _ => ([next(0.8, 2.0), 0.1, next(2.0, 5.0)], next(-0.7, 0.7)),
            };
            let turn = if i % 2 == 0 { next(0.0, 3.0) } else { 0.0 };
            let turn = Rotation::from_rotation_y(turn) * Rotation::from_rotation_x(tilt);
            let shape = ColliderBuilder::cuboid(half[0], half[1], half[2]);
            world.insert_collider(shape.position(Pose::from_parts(at, turn)), None);
        }
        world
    }

    fn groups(count: usize, pairs: impl Iterator<Item = (usize, usize)>) -> Vec<usize> {
        let mut group: Vec<usize> = (0..count).collect();
        fn root(group: &mut [usize], mut i: usize) -> usize {
            while group[i] != i {
                group[i] = group[group[i]];
                i = group[i];
            }
            i
        }
        for (a, b) in pairs {
            let (a, b) = (root(&mut group, a), root(&mut group, b));
            group[a] = b;
        }
        (0..count).map(|i| root(&mut group, i)).collect()
    }

    #[test]
    fn a_mesh_is_where_agents_can_be() {
        let mut broken = 0;
        for seed in 0..24 {
            let mut crowd = Crowd::<u32>::default();
            crowd.look_3d(&level(seed), &|_| Thing::Ground);
            let map = crowd
                .map_for(fit(&Abilities::default(), [u32::MAX; 2]))
                .unwrap();
            let view = map.view();

            // All places, and which hang together.
            let sides = (view.column([-13.0; 2]).0, view.column([13.0; 2]).0);
            let columns =
                (sides.0..=sides.1).flat_map(|z| (sides.0..=sides.1).map(move |x| (x, z)));
            let spots: Vec<Spot> = columns.flat_map(|column| view.spots(column)).collect();
            let number: FxHashMap<Spot, usize> =
                spots.iter().enumerate().map(|(i, s)| (*s, i)).collect();
            let mut maker = Maker {
                view: &view,
                least: (sides.0, sides.0),
                most: (sides.1, sides.1),
                heights: [-9.0, 20.0],
                regions: RefCell::default(),
                steps: RefCell::default(),
                corners: FxHashMap::default(),
                sides: FxHashMap::default(),
                made: Triangles::default(),
                of: Vec::new(),
            };
            maker.all();
            let (vertices, triangles) = maker.made.clone();
            let made = NavMesh::new(vertices, triangles).unwrap();
            let pairs = spots.iter().enumerate().flat_map(|(i, spot)| {
                let beside = (0..4).filter_map(|side| maker.beside(*spot, side));
                beside.map(|to| (i, number[&to])).collect::<Vec<_>>()
            });
            let places = groups(spots.len(), pairs);
            let mut neighbors = Vec::new();
            let pairs = (0..made.triangles().len()).flat_map(|i| {
                Graph::neighbors(&made, i as u32, &mut neighbors);
                neighbors
                    .iter()
                    .map(|to| (i, to.node as usize))
                    .collect::<Vec<_>>()
            });
            let islands = groups(made.triangles().len(), pairs);

            // What hangs together on the ground does so in the mesh.
            let mut islands_of: FxHashMap<Region, usize> = FxHashMap::default();
            for (region, island) in maker.of.iter().zip(&islands) {
                islands_of.entry(*region).or_insert(*island);
            }
            let (mut covered, mut apart) = (0, false);
            let mut same: FxHashMap<usize, usize> = FxHashMap::default();
            for (spot, place) in spots.iter().zip(&places) {
                let island = islands_of[&maker.region(*spot)];
                apart |= *same.entry(*place).or_insert(island) != island;
                let cell = view.cell();
                let (x, z) = (spot.column.0 as f32 + 0.5, spot.column.1 as f32 + 0.5);
                let near = made.nearest([x * cell, view.height(*spot), z * cell], view.rise());
                covered += usize::from(near.is_some());
            }
            broken += usize::from(apart);
            let part = covered as f32 / spots.len() as f32;
            assert!(part > 0.99, "{seed}: {part}");
            for triangle in made.triangles() {
                let [a, b, c] = triangle.map(|v| Vec3::from(made.vertices()[v as usize]));
                for part in [
                    [0.8, 0.1, 0.1],
                    [0.1, 0.8, 0.1],
                    [0.1, 0.1, 0.8],
                    [0.34, 0.33, 0.33],
                ] {
                    let at = a * part[0] + b * part[1] + c * part[2];
                    // Lines cut corners by less than a column.
                    let (x, z) = view.column([at.x, at.z]);
                    let around = (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| (x + dx, z + dz)));
                    let near = around
                        .flat_map(|column| view.spots(column))
                        .map(|spot| (view.height(spot) - at.y).abs())
                        .fold(f32::MAX, f32::min);
                    assert!(near < view.rise() * 1.5, "{seed}: {at:?} {near}");
                }
            }
        }
        // Two layers can touch in the same corner. That takes a heap of planks
        // like these.
        assert!(broken <= 2, "{broken}");
    }
}
