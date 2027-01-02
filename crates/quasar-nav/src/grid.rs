use crate::error::{NavError, NavResult};
use crate::graph::{Graph, Neighbor, SearchOptions, SearchOutcome, astar, dijkstra, smooth_path};
use std::sync::atomic::{AtomicU64, Ordering};

/// A number that no grid had before, so that different grids never look the
/// same by their version.
fn next_version() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The most dimensions a [`Grid`] can have. A cell of a grid with six has 728
/// neighbours, and each further one makes that three times as many.
pub const MAX_GRID_DIMENSIONS: usize = 6;

pub(crate) const MAX_CELLS: usize = 16_777_216;

/// What a step that changes several coordinates at once passes beside: the
/// cells where only some of them have changed. `deltas` are what each change
/// adds to a cell's index, and so are the results.
///
/// They are the same cells for the step back.
pub(crate) fn beside(deltas: &[isize]) -> impl Iterator<Item = isize> {
    (1..(1usize << deltas.len()) - 1).map(move |some| {
        let changed = |(axis, delta): (usize, &isize)| delta * (some >> axis & 1) as isize;
        deltas.iter().enumerate().map(changed).sum()
    })
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GridCell<const N: usize> {
    pub coords: [i32; N],
}

impl<const N: usize> GridCell<N> {
    pub const fn new(coords: [i32; N]) -> Self {
        Self { coords }
    }
}

impl GridCell<2> {
    pub const fn new2(x: i32, y: i32) -> Self {
        Self { coords: [x, y] }
    }
}

impl GridCell<3> {
    pub const fn new3(x: i32, y: i32, z: i32) -> Self {
        Self { coords: [x, y, z] }
    }
}

impl<const N: usize> std::fmt::Display for GridCell<N> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}", self.coords)
    }
}

/// Caller-owned N-dimensional grid graph with per-cell costs and invalidation.
/// [`version`](Self::version) changes whenever blocking or costs do.
///
/// It can have up to [`MAX_GRID_DIMENSIONS`] dimensions and 16,777,216 cells;
/// more is [`NavError::InvalidDimensions`].
#[derive(Clone, Debug)]
pub struct Grid<const N: usize> {
    dimensions: [u32; N],
    blocked: Vec<bool>,
    costs: Vec<f32>,
    /// No cell costs less.
    cheapest: f32,
    diagonal: bool,
    corner_cutting: bool,
    version: u64,
}

impl<const N: usize> Grid<N> {
    pub fn new(dimensions: [u32; N]) -> NavResult<Self> {
        Self::from_blocked(dimensions, vec![false; cell_count(dimensions)?])
    }

    pub fn from_blocked(dimensions: [u32; N], blocked: Vec<bool>) -> NavResult<Self> {
        let count = cell_count(dimensions)?;
        if blocked.len() != count {
            return Err(NavError::CellCountMismatch);
        }
        Ok(Self {
            dimensions,
            costs: vec![1.0; count],
            cheapest: 1.0,
            blocked,
            diagonal: true,
            corner_cutting: false,
            version: next_version(),
        })
    }

    pub(crate) fn diagonal_enabled(&self) -> bool {
        self.diagonal
    }
    pub(crate) fn corner_cutting_enabled(&self) -> bool {
        self.corner_cutting
    }
    pub(crate) fn blocked_at(&self, index: usize) -> bool {
        self.blocked[index]
    }
    pub(crate) fn cost_at(&self, index: usize) -> f32 {
        self.costs[index]
    }

    pub fn dimensions(&self) -> [u32; N] {
        self.dimensions
    }

    pub fn len(&self) -> usize {
        self.blocked.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocked.is_empty()
    }

    /// Goes up with every change. Two grids only have the same one when one
    /// is an unchanged copy of the other.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn set_diagonal(&mut self, diagonal: bool) {
        self.diagonal = diagonal;
        self.version = next_version();
    }

    /// Whether a diagonal step may pass beside blocked cells. Off by default:
    /// all cells between the two must be open, two for a step along two axes
    /// and six for one along three. So a step that is allowed is also allowed
    /// back.
    pub fn set_corner_cutting(&mut self, corner_cutting: bool) {
        self.corner_cutting = corner_cutting;
        self.version = next_version();
    }

    pub fn index(&self, cell: GridCell<N>) -> NavResult<usize> {
        let mut index = 0usize;
        let mut stride = 1usize;
        for axis in 0..N {
            let coordinate = cell.coords[axis];
            if coordinate < 0 || coordinate as u32 >= self.dimensions[axis] {
                return Err(NavError::OutOfBounds);
            }
            index += coordinate as usize * stride;
            stride *= self.dimensions[axis] as usize;
        }
        Ok(index)
    }

    pub fn cell(&self, index: usize) -> Option<GridCell<N>> {
        if index >= self.blocked.len() {
            return None;
        }
        let mut remainder = index;
        let mut coords = [0i32; N];
        for (axis, value) in coords.iter_mut().enumerate() {
            let dimension = self.dimensions[axis] as usize;
            *value = (remainder % dimension) as i32;
            remainder /= dimension;
        }
        Some(GridCell::new(coords))
    }

    pub fn is_blocked(&self, cell: GridCell<N>) -> bool {
        self.index(cell)
            .ok()
            .is_none_or(|index| self.blocked[index])
    }

    pub fn cost(&self, cell: GridCell<N>) -> Option<f32> {
        self.index(cell).ok().map(|index| self.costs[index])
    }

    /// Returns whether the state changed. A change gives it a new `version`.
    pub fn set_blocked(&mut self, cell: GridCell<N>, blocked: bool) -> NavResult<bool> {
        let index = self.index(cell)?;
        if self.blocked[index] == blocked {
            return Ok(false);
        }
        self.blocked[index] = blocked;
        self.version = next_version();
        Ok(true)
    }

    pub fn set_cost(&mut self, cell: GridCell<N>, cost: f32) -> NavResult<()> {
        if !cost.is_finite() || cost < 0.0 {
            return Err(NavError::InvalidCost);
        }
        let index = self.index(cell)?;
        if self.costs[index] != cost {
            self.costs[index] = cost;
            self.cheapest = self.cheapest.min(cost);
            self.version = next_version();
        }
        Ok(())
    }

    pub fn set_blocked_many(
        &mut self,
        cells: impl IntoIterator<Item = GridCell<N>>,
        blocked: bool,
    ) -> NavResult<usize> {
        let mut changed = 0;
        for cell in cells {
            changed += usize::from(self.set_blocked(cell, blocked)?);
        }
        Ok(changed)
    }

    /// Where one step from `cell` can lead, always in the same order. None
    /// for a cell outside the grid.
    pub fn neighbors_into(&self, cell: GridCell<N>, output: &mut Vec<Neighbor<GridCell<N>>>) {
        output.clear();
        let Ok(center) = self.index(cell) else {
            return;
        };
        let mut strides = [0isize; N];
        let mut stride = 1isize;
        for (slot, dimension) in strides.iter_mut().zip(self.dimensions) {
            *slot = stride;
            stride *= dimension as isize;
        }
        // Whether a one-step move of `delta` along `axis` stays inside.
        let inside = |axis: usize, delta: i32| {
            let value = cell.coords[axis] + delta;
            value >= 0 && (value as u32) < self.dimensions[axis]
        };
        'offsets: for linear in 0..3usize.pow(N as u32) {
            let mut digits = linear;
            let mut offset = [0i32; N];
            let mut nonzero = 0usize;
            let mut deltas = [0isize; N];
            let mut target_index = center as isize;
            for (axis, value) in offset.iter_mut().enumerate() {
                let digit = digits % 3;
                digits /= 3;
                if digit != 1 {
                    *value = digit as i32 - 1;
                    if !inside(axis, *value) {
                        continue 'offsets;
                    }
                    deltas[nonzero] = *value as isize * strides[axis];
                    target_index += deltas[nonzero];
                    nonzero += 1;
                }
            }
            if nonzero == 0 || (nonzero > 1 && !self.diagonal) {
                continue;
            }
            let index = target_index as usize;
            if self.blocked[index] {
                continue;
            }
            if nonzero > 1 && !self.may_pass(center as isize, &deltas[..nonzero]) {
                continue;
            }
            let mut target = cell.coords;
            for axis in 0..N {
                target[axis] += offset[axis];
            }
            let step = if nonzero > 1 {
                std::f32::consts::SQRT_2
            } else {
                1.0
            };
            output.push(Neighbor::new(
                GridCell::new(target),
                self.costs[index] * step,
            ));
        }
    }

    /// Whether the corner rule allows a step from the cell at `index`.
    fn may_pass(&self, index: isize, deltas: &[isize]) -> bool {
        self.corner_cutting || beside(deltas).all(|delta| !self.blocked[(index + delta) as usize])
    }

    pub fn find_path(
        &self,
        start: GridCell<N>,
        goal: GridCell<N>,
        options: SearchOptions,
    ) -> SearchOutcome<GridCell<N>> {
        if self.is_blocked(start) || self.is_blocked(goal) {
            return SearchOutcome::NotFound { visited: 0 };
        }
        astar(
            self,
            start,
            goal,
            |node| self.heuristic(node, goal),
            options,
        )
    }

    pub fn find_path_dijkstra(
        &self,
        start: GridCell<N>,
        goal: GridCell<N>,
        options: SearchOptions,
    ) -> SearchOutcome<GridCell<N>> {
        if self.is_blocked(start) || self.is_blocked(goal) {
            return SearchOutcome::NotFound { visited: 0 };
        }
        dijkstra(self, start, goal, options)
    }

    /// [`find_path`](Self::find_path) with only the corners of the way.
    ///
    /// It takes a straight line where [`line_of_sight`](Self::line_of_sight)
    /// allows it and the line is no dearer than the cells it replaces. The
    /// cost is that of the way before it was straightened.
    pub fn find_smoothed_path(
        &self,
        start: GridCell<N>,
        goal: GridCell<N>,
        options: SearchOptions,
    ) -> SearchOutcome<GridCell<N>> {
        let mut outcome = self.find_path(start, goal, options);
        if let SearchOutcome::Found(path) = &mut outcome {
            // What the way costs up to each of its cells, as `line_cost`
            // counts it: half a step in one cell and half in the next.
            let mut costs = vec![0.0; path.nodes.len()];
            for (i, pair) in path.nodes.windows(2).enumerate() {
                costs[i + 1] = costs[i] + self.line_cost(pair[0], pair[1]).unwrap_or(0.0);
            }
            let places: Vec<usize> = (0..path.nodes.len()).collect();
            let corners = smooth_path(&places, |a, b| {
                self.line_cost(path.nodes[a], path.nodes[b])
                    .is_some_and(|cost| cost <= (costs[b] - costs[a]) * (1.0 + 1e-6))
            });
            path.nodes = corners.into_iter().map(|i| path.nodes[i]).collect();
        }
        outcome
    }

    /// The least it can cost to get from one cell to another.
    pub fn heuristic(&self, start: GridCell<N>, goal: GridCell<N>) -> f32 {
        if N == 2 {
            let dx = (goal.coords[0] - start.coords[0]).abs() as f32;
            let dy = (goal.coords[1] - start.coords[1]).abs() as f32;
            let min = dx.min(dy);
            let max = dx.max(dy);
            return (max + (std::f32::consts::SQRT_2 - 1.0) * min) * self.cheapest;
        }
        let mut maximum = 0i32;
        for axis in 0..N {
            maximum = maximum.max((goal.coords[axis] - start.coords[axis]).abs());
        }
        maximum as f32 * self.cheapest
    }

    /// Whether the straight line between the middles of two cells is free:
    /// every cell it passes through is open, and unless corner cutting is on,
    /// so are those beside it where it goes exactly through a corner.
    pub fn line_of_sight(&self, start: GridCell<N>, goal: GridCell<N>) -> bool {
        self.line_cost(start, goal).is_some()
    }

    /// What the ground costs along a [line of sight](Self::line_of_sight), by
    /// how far it goes through each cell. `None` when something is in the way.
    fn line_cost(&self, start: GridCell<N>, goal: GridCell<N>) -> Option<f64> {
        let mut index = self.index(start).ok()? as isize;
        self.index(goal).ok()?;
        if self.blocked[index as usize] {
            return None;
        }
        let mut strides = [0isize; N];
        let mut lengths = [0i64; N];
        let mut stride = 1isize;
        for axis in 0..N {
            let way = goal.coords[axis] - start.coords[axis];
            strides[axis] = stride * way.signum() as isize;
            lengths[axis] = i64::from(way.abs());
            stride *= self.dimensions[axis] as isize;
        }
        let length = lengths.iter().map(|l| (l * l) as f64).sum::<f64>().sqrt();
        // The line leaves its `k`th cell along an axis at `(2k + 1) / 2n` of
        // its way, when it crosses `n` of them.
        let mut crossed = [0i64; N];
        let (mut cost, mut before) = (0.0, 0.0);
        loop {
            let mut next: Option<(i64, i64)> = None;
            for axis in 0..N {
                let (at, of) = (2 * crossed[axis] + 1, lengths[axis]);
                if crossed[axis] < of && next.is_none_or(|(a, o)| at * o < a * of) {
                    next = Some((at, of));
                }
            }
            let here = f64::from(self.costs[index as usize]);
            let Some((at, of)) = next else {
                return Some(cost + here * (1.0 - before) * length);
            };
            let part = at as f64 / (2 * of) as f64;
            cost += here * (part - before) * length;
            before = part;
            let from = index;
            let mut deltas = [0isize; N];
            let mut count = 0;
            for axis in 0..N {
                let same = (2 * crossed[axis] + 1) * of == at * lengths[axis];
                if crossed[axis] < lengths[axis] && same {
                    crossed[axis] += 1;
                    index += strides[axis];
                    deltas[count] = strides[axis];
                    count += 1;
                }
            }
            if self.blocked[index as usize] || !self.may_pass(from, &deltas[..count]) {
                return None;
            }
        }
    }
}

impl<const N: usize> Graph for Grid<N> {
    type Node = GridCell<N>;
    fn neighbors(&self, node: Self::Node, output: &mut Vec<Neighbor<Self::Node>>) {
        self.neighbors_into(node, output);
    }
    fn dense_len(&self) -> usize {
        self.blocked.len()
    }
    fn dense_index(&self, node: Self::Node) -> Option<usize> {
        self.index(node).ok()
    }
    fn dense_node(&self, index: usize) -> Option<Self::Node> {
        self.cell(index)
    }
}

fn cell_count<const N: usize>(dimensions: [u32; N]) -> NavResult<usize> {
    if N > MAX_GRID_DIMENSIONS {
        return Err(NavError::InvalidDimensions);
    }
    let mut count = 1usize;
    for dimension in dimensions {
        if dimension == 0 {
            return Err(NavError::InvalidDimensions);
        }
        count = count
            .checked_mul(dimension as usize)
            .ok_or(NavError::InvalidDimensions)?;
    }
    if count == 0 || count > MAX_CELLS {
        return Err(NavError::InvalidDimensions);
    }
    Ok(count)
}

#[cfg(feature = "spatial")]
impl Grid<2> {
    /// Blocks or frees every cell that an AABB reaches into. Returns the
    /// number of cells whose state changed.
    pub fn set_aabb_blocked(
        &mut self,
        aabb: quasar_spatial::Aabb<2>,
        blocked: bool,
    ) -> NavResult<usize> {
        let first = aabb.min.map(|v| v.floor().max(0.0) as u32);
        let end = [0, 1].map(|i| (aabb.max[i].ceil().max(0.0) as u32).min(self.dimensions[i]));
        let mut changed = 0;
        for y in first[1]..end[1] {
            for x in first[0]..end[0] {
                changed +=
                    usize::from(self.set_blocked(GridCell::new2(x as i32, y as i32), blocked)?);
            }
        }
        Ok(changed)
    }
}
