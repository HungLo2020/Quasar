use quasar_core::{FxHashMap, FxHashSet};
use std::{
    cmp::Ordering,
    collections::BinaryHeap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
};

/// Weighted directed/undirected graph edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Neighbor<N> {
    pub node: N,
    pub cost: f32,
}

impl<N> Neighbor<N> {
    pub const fn new(node: N, cost: f32) -> Self {
        Self { node, cost }
    }
}

/// Caller-owned graph. Neighbors are generated on demand; games can adapt
/// tilemaps, voxel chunks, waypoint graphs or navigation meshes.
pub trait Graph {
    type Node: Copy + Eq + std::hash::Hash + Ord;
    fn neighbors(&self, node: Self::Node, output: &mut Vec<Neighbor<Self::Node>>);

    /// Number of nodes when every node maps to a dense index below it
    /// (grids, fixed node arrays). Zero (the default) means the graph is
    /// sparse and searches keep their state in hash maps.
    fn dense_len(&self) -> usize {
        0
    }

    /// Dense index of `node`, below [`Graph::dense_len`]. Graphs that report
    /// a non-zero `dense_len` must return `Some` for every node that
    /// [`Graph::neighbors`] can produce; searches then keep their state in
    /// flat arrays, which is several times faster than hashing. Results are
    /// identical either way.
    fn dense_index(&self, node: Self::Node) -> Option<usize> {
        let _ = node;
        None
    }

    /// The node at a dense index; the inverse of [`Graph::dense_index`].
    fn dense_node(&self, index: usize) -> Option<Self::Node> {
        let _ = index;
        None
    }
}

/// Per-search bookkeeping: best known cost, predecessor and closed flag.
trait SearchState<N: Copy> {
    fn best(&self, node: N) -> f64;
    fn improve(&mut self, node: N, cost: f64, from: Option<N>);
    /// Marks `node` closed; returns false when it already was.
    fn close(&mut self, node: N) -> bool;
    fn is_closed(&self, node: N) -> bool;
    fn came_from(&self, node: N) -> Option<N>;
}

struct HashState<N> {
    best: FxHashMap<N, f64>,
    came_from: FxHashMap<N, N>,
    closed: FxHashSet<N>,
}

impl<N: Copy + Eq + std::hash::Hash> SearchState<N> for HashState<N> {
    fn best(&self, node: N) -> f64 {
        *self.best.get(&node).unwrap_or(&f64::INFINITY)
    }
    fn improve(&mut self, node: N, cost: f64, from: Option<N>) {
        self.best.insert(node, cost);
        if let Some(from) = from {
            self.came_from.insert(node, from);
        }
    }
    fn close(&mut self, node: N) -> bool {
        self.closed.insert(node)
    }
    fn is_closed(&self, node: N) -> bool {
        self.closed.contains(&node)
    }
    fn came_from(&self, node: N) -> Option<N> {
        self.came_from.get(&node).copied()
    }
}

const UNSEEN: u8 = 0;
const OPEN: u8 = 1;
const CLOSED: u8 = 2;

/// Flat-array state for dense graphs. Every array starts as zeroed
/// allocations, so memory is only committed for the cells a search reaches.
struct DenseState<'g, G: Graph> {
    graph: &'g G,
    state: Vec<u8>,
    best: Vec<f64>,
    /// Predecessor's dense index plus one; zero means none.
    came_from: Vec<u32>,
}

impl<G: Graph> DenseState<'_, G> {
    fn slot(&self, node: G::Node) -> usize {
        self.graph
            .dense_index(node)
            .filter(|index| *index < self.state.len())
            .expect("Graph::dense_index must cover every node a dense graph yields")
    }
}

impl<G: Graph> SearchState<G::Node> for DenseState<'_, G> {
    fn best(&self, node: G::Node) -> f64 {
        let slot = self.slot(node);
        if self.state[slot] == UNSEEN {
            f64::INFINITY
        } else {
            self.best[slot]
        }
    }
    fn improve(&mut self, node: G::Node, cost: f64, from: Option<G::Node>) {
        let slot = self.slot(node);
        if self.state[slot] == UNSEEN {
            self.state[slot] = OPEN;
        }
        self.best[slot] = cost;
        if let Some(from) = from {
            self.came_from[slot] = self.slot(from) as u32 + 1;
        }
    }
    fn close(&mut self, node: G::Node) -> bool {
        let slot = self.slot(node);
        let newly = self.state[slot] != CLOSED;
        if newly {
            if self.state[slot] == UNSEEN {
                self.best[slot] = f64::INFINITY;
            }
            self.state[slot] = CLOSED;
        }
        newly
    }
    fn is_closed(&self, node: G::Node) -> bool {
        self.state[self.slot(node)] == CLOSED
    }
    fn came_from(&self, node: G::Node) -> Option<G::Node> {
        match self.came_from[self.slot(node)] {
            0 => None,
            from => self.graph.dense_node(from as usize - 1),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub max_visited: usize,
    pub max_cost: f64,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            max_visited: 1_000_000,
            max_cost: f64::MAX,
            cancel: None,
        }
    }
}

impl SearchOptions {
    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }
    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(AtomicOrdering::Acquire))
    }
    fn cost_limit(&self) -> f64 {
        if self.max_cost.is_finite() && self.max_cost >= 0.0 {
            self.max_cost
        } else {
            f64::MAX
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path<N> {
    pub nodes: Vec<N>,
    pub cost: f64,
    /// Nodes closed during the search that produced this path.
    pub visited: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SearchOutcome<N> {
    Found(Path<N>),
    NotFound { visited: usize },
    Cancelled { visited: usize },
    LimitReached { visited: usize },
}

impl<N> SearchOutcome<N> {
    pub fn path(self) -> Option<Path<N>> {
        match self {
            Self::Found(path) => Some(path),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Open<N> {
    total: f64,
    cost: f64,
    node: N,
    sequence: u64,
}

impl<N: Ord> PartialEq for Open<N> {
    fn eq(&self, other: &Self) -> bool {
        self.total.to_bits() == other.total.to_bits()
            && self.cost.to_bits() == other.cost.to_bits()
            && self.node == other.node
            && self.sequence == other.sequence
    }
}
impl<N: Ord> Eq for Open<N> {}
impl<N: Ord> PartialOrd for Open<N> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<N: Ord> Ord for Open<N> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .total
            .total_cmp(&self.total)
            // Among equal f-values, prefer the node closest to the goal. This
            // avoids expanding a large equal-cost plateau across the map.
            .then_with(|| self.cost.total_cmp(&other.cost))
            .then_with(|| other.node.cmp(&self.node))
            .then_with(|| other.sequence.cmp(&self.sequence))
    }
}

/// A* with caller-defined heuristic. For optimality the heuristic must be
/// consistent: zero at the goal and `h(u) <= cost(u, v) + h(v)` for every edge
/// from `u` to `v`. Closed nodes are not reopened, so merely not overestimating
/// is insufficient. Use [`dijkstra`] or a zero heuristic when unsure.
/// Invalid/negative heuristic values are treated as zero. Negative or
/// non-finite edge costs are skipped; zero-cost edges are valid.
pub fn astar<G, F>(
    graph: &G,
    start: G::Node,
    goal: G::Node,
    heuristic: F,
    options: SearchOptions,
) -> SearchOutcome<G::Node>
where
    G: Graph,
    F: Fn(G::Node) -> f32,
{
    let len = graph.dense_len();
    // Predecessors are stored as u32 indexes.
    let dense = len > 0
        && len < u32::MAX as usize
        && graph.dense_node(0).is_some()
        && graph.dense_index(start).is_some_and(|index| index < len)
        && graph.dense_index(goal).is_some_and(|index| index < len);
    if dense {
        let mut state = DenseState {
            graph,
            state: vec![UNSEEN; len],
            best: vec![0.0; len],
            came_from: vec![0; len],
        };
        search(graph, start, Some(goal), heuristic, options, &mut state)
    } else {
        let mut state = HashState {
            best: FxHashMap::default(),
            came_from: FxHashMap::default(),
            closed: FxHashSet::default(),
        };
        search(graph, start, Some(goal), heuristic, options, &mut state)
    }
    .0
}

/// A path that may stop short of the goal; see [`astar_toward`].
#[derive(Clone, Debug, PartialEq)]
pub struct Toward<N> {
    pub path: Path<N>,
    /// Whether it ends at the goal.
    pub reached: bool,
}

/// Like [`astar`], but when the goal can't be reached (or `goal` is `None`)
/// the path leads to the visited node that `heuristic` rates nearest to it.
/// `None` only when cancelled.
pub fn astar_toward<G, F>(
    graph: &G,
    start: G::Node,
    goal: Option<G::Node>,
    heuristic: F,
    options: SearchOptions,
) -> Option<Toward<G::Node>>
where
    G: Graph,
    F: Fn(G::Node) -> f32,
{
    let mut state = HashState {
        best: FxHashMap::default(),
        came_from: FxHashMap::default(),
        closed: FxHashSet::default(),
    };
    let (outcome, nearest) = search(graph, start, goal, heuristic, options, &mut state);
    let visited = match outcome {
        SearchOutcome::Found(path) => {
            return Some(Toward {
                path,
                reached: true,
            });
        }
        SearchOutcome::Cancelled { .. } => return None,
        SearchOutcome::NotFound { visited } | SearchOutcome::LimitReached { visited } => visited,
    };
    let end = nearest.unwrap_or(start);
    Some(Toward {
        path: Path {
            nodes: trace(&state, end),
            cost: finite_or_zero(state.best(end)),
            visited,
        },
        reached: false,
    })
}

/// The nodes that lead to `end`, first to last.
fn trace<N: Copy>(state: &impl SearchState<N>, end: N) -> Vec<N> {
    let mut nodes = vec![end];
    let mut current = end;
    while let Some(previous) = state.came_from(current) {
        nodes.push(previous);
        current = previous;
    }
    nodes.reverse();
    nodes
}

/// Also returns the closed node with the lowest heuristic.
fn search<G, F, S>(
    graph: &G,
    start: G::Node,
    goal: Option<G::Node>,
    heuristic: F,
    options: SearchOptions,
    state: &mut S,
) -> (SearchOutcome<G::Node>, Option<G::Node>)
where
    G: Graph,
    F: Fn(G::Node) -> f32,
    S: SearchState<G::Node>,
{
    if options.cancelled() {
        return (SearchOutcome::Cancelled { visited: 0 }, None);
    }
    if Some(start) == goal {
        let path = Path {
            nodes: vec![start],
            cost: 0.0,
            visited: 1,
        };
        return (SearchOutcome::Found(path), Some(start));
    }
    if options.max_visited == 0 {
        return (SearchOutcome::LimitReached { visited: 0 }, None);
    }
    let heuristic = |node: G::Node| {
        let value = heuristic(node);
        if value.is_finite() && value > 0.0 {
            f64::from(value)
        } else {
            0.0
        }
    };
    let mut open = BinaryHeap::new();
    let mut sequence = 0u64;
    state.improve(start, 0.0, None);
    open.push(Open {
        total: heuristic(start),
        cost: 0.0,
        node: start,
        sequence,
    });
    let mut neighbors = Vec::new();
    let mut visited = 0usize;
    let mut pruned_by_cost = false;
    let mut nearest: Option<(f64, G::Node)> = None;
    while let Some(entry) = open.pop() {
        if options.cancelled() {
            return (SearchOutcome::Cancelled { visited }, None);
        }
        if !state.close(entry.node) {
            continue;
        }
        visited += 1;
        if visited > options.max_visited {
            return (
                SearchOutcome::LimitReached { visited },
                nearest.map(|(_, node)| node),
            );
        }
        if Some(entry.node) == goal {
            let path = Path {
                nodes: trace(state, entry.node),
                cost: finite_or_zero(state.best(entry.node)),
                visited,
            };
            return (SearchOutcome::Found(path), Some(entry.node));
        }
        let left = entry.total - entry.cost;
        if nearest.is_none_or(|(least, _)| left < least) {
            nearest = Some((left, entry.node));
        }
        let current_cost = state.best(entry.node);
        neighbors.clear();
        graph.neighbors(entry.node, &mut neighbors);
        for neighbor in &neighbors {
            if !neighbor.cost.is_finite() || neighbor.cost < 0.0 {
                continue;
            }
            if state.is_closed(neighbor.node) {
                continue;
            }
            let cost = current_cost + f64::from(neighbor.cost);
            if cost > options.cost_limit() {
                pruned_by_cost = true;
                continue;
            }
            if cost < state.best(neighbor.node) {
                state.improve(neighbor.node, cost, Some(entry.node));
                sequence = sequence.wrapping_add(1);
                open.push(Open {
                    total: cost + heuristic(neighbor.node),
                    cost,
                    node: neighbor.node,
                    sequence,
                });
            }
        }
    }
    let outcome = if pruned_by_cost {
        SearchOutcome::LimitReached { visited }
    } else {
        SearchOutcome::NotFound { visited }
    };
    (outcome, nearest.map(|(_, node)| node))
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// Dijkstra optimality without a heuristic.
pub fn dijkstra<G: Graph>(
    graph: &G,
    start: G::Node,
    goal: G::Node,
    options: SearchOptions,
) -> SearchOutcome<G::Node> {
    astar(graph, start, goal, |_| 0.0, options)
}

/// Greedy string-pulling. `line_of_sight` must be symmetric and conservative
/// for the game's collision model.
pub fn smooth_path<N: Copy>(path: &[N], line_of_sight: impl Fn(N, N) -> bool) -> Vec<N> {
    if path.len() <= 2 {
        return path.to_vec();
    }
    let mut result = Vec::with_capacity(path.len());
    result.push(path[0]);
    let mut index = 0usize;
    while index + 1 < path.len() {
        // Twice as far each time while it is in sight, then in between.
        let sees = |candidate: usize| line_of_sight(path[index], path[candidate]);
        let (mut furthest, mut hidden) = (index + 1, path.len());
        let mut ahead = 2;
        while furthest + 1 < hidden {
            let candidate = (index + ahead).min(hidden - 1);
            if sees(candidate) {
                furthest = candidate;
                ahead *= 2;
            } else {
                hidden = candidate;
                break;
            }
        }
        while furthest + 1 < hidden {
            let candidate = furthest.midpoint(hidden);
            if sees(candidate) {
                furthest = candidate;
            } else {
                hidden = candidate;
            }
        }
        result.push(path[furthest]);
        index = furthest;
    }
    result
}
