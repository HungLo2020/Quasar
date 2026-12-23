//! An axis-aligned split tree over solid bounds (the collision BSP).
//!
//! Splits are axis planes at the median solid center; solids straddling a
//! split go to both sides, as in Quake and Call of Duty leaf brush lists.
//! Queries visit candidates in ascending solid order, so results never
//! depend on tree shape.

use super::geom::Aabb;
use super::map::Solid;

#[derive(Debug, Clone)]
enum Node {
    Leaf(Vec<usize>),
    Split {
        axis: usize,
        value: f32,
        children: [usize; 2],
    },
}

/// The collision tree.
#[derive(Debug, Clone)]
pub struct CollisionTree {
    nodes: Vec<Node>,
    bounds: Aabb,
}

const LEAF_SIZE: usize = 4;
const MAX_DEPTH: usize = 32;

impl CollisionTree {
    pub(crate) fn build(solids: &[Solid]) -> Self {
        let bounds = solids.iter().fold(Aabb::EMPTY, |a, s| a.union(&s.bounds));
        let mut tree = Self {
            nodes: Vec::new(),
            bounds,
        };
        let items: Vec<usize> = (0..solids.len()).collect();
        tree.split(solids, items, 0);
        tree
    }

    fn split(&mut self, solids: &[Solid], items: Vec<usize>, depth: usize) -> usize {
        let index = self.nodes.len();
        if items.len() <= LEAF_SIZE || depth >= MAX_DEPTH {
            self.nodes.push(Node::Leaf(items));
            return index;
        }
        let mut centers = Aabb::EMPTY;
        for &i in &items {
            centers.include(solids[i].bounds.center());
        }
        let extent = centers.max - centers.min;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {
            0
        } else if extent.y >= extent.z {
            1
        } else {
            2
        };
        let mut keys: Vec<f32> = items
            .iter()
            .map(|&i| solids[i].bounds.center()[axis])
            .collect();
        keys.sort_by(f32::total_cmp);
        let value = keys[keys.len() / 2];
        let left: Vec<usize> = items
            .iter()
            .copied()
            .filter(|&i| solids[i].bounds.min[axis] <= value)
            .collect();
        let right: Vec<usize> = items
            .iter()
            .copied()
            .filter(|&i| solids[i].bounds.max[axis] >= value)
            .collect();
        if left.len() == items.len() && right.len() == items.len() {
            self.nodes.push(Node::Leaf(items));
            return index;
        }
        self.nodes.push(Node::Leaf(Vec::new()));
        let l = self.split(solids, left, depth + 1);
        let r = self.split(solids, right, depth + 1);
        self.nodes[index] = Node::Split {
            axis,
            value,
            children: [l, r],
        };
        index
    }

    /// Calls `visit` once per solid whose leaf region overlaps `query`, in
    /// ascending solid order.
    pub(crate) fn query(&self, query: &Aabb, visit: &mut dyn FnMut(usize)) {
        if self.nodes.is_empty() || !self.bounds.overlaps(query) {
            return;
        }
        let mut found = Vec::new();
        let mut stack = vec![0];
        while let Some(n) = stack.pop() {
            match &self.nodes[n] {
                Node::Leaf(items) => found.extend_from_slice(items),
                Node::Split {
                    axis,
                    value,
                    children,
                } => {
                    if query.min[*axis] <= *value {
                        stack.push(children[0]);
                    }
                    if query.max[*axis] >= *value {
                        stack.push(children[1]);
                    }
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        for i in found {
            visit(i);
        }
    }

    /// Number of nodes (for diagnostics).
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}
