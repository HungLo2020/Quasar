//! Shapes that light bounces off, sorted so that rays find what they hit
//! fast.
use super::*;
use quasar_math::Vec3;
use std::sync::atomic::{AtomicU64, Ordering};

/// Triangles in a group that is not split further.
const LEAF: usize = 4;
/// Places a split is tried at.
const BINS: usize = 12;
/// Below this many splits, both sides get as many triangles, so that rays
/// never have to remember more than [`DEEPEST`] places.
const FREE_DEPTH: usize = 16;
/// How many groups are in each other at most.
pub(crate) const DEEPEST: usize = 40;

/// A box with either two boxes in it, that are next to each other in the list,
/// or things. As the shader has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Node {
    pub min: [f32; 3],
    /// The first box or thing in it.
    pub first: u32,
    pub max: [f32; 3],
    /// How many things; 0 if there are boxes.
    pub count: u32,
}

impl Node {
    pub fn around(&self) -> Around {
        Around {
            min: self.min.into(),
            max: self.max.into(),
        }
    }

    pub fn write(&self, shift: u32, out: &mut Vec<u8>) {
        for (corner, number) in [(self.min, self.first + shift), (self.max, self.count)] {
            out.extend(corner.into_iter().flat_map(f32::to_ne_bytes));
            out.extend(number.to_ne_bytes());
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Around {
    pub min: Vec3,
    pub max: Vec3,
}

impl Around {
    pub const NOTHING: Self = Self {
        min: Vec3::INFINITY,
        max: Vec3::NEG_INFINITY,
    };

    pub fn with(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn point(p: Vec3) -> Self {
        Self { min: p, max: p }
    }

    fn middle(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Half its surface: how likely a ray hits it.
    pub fn area(&self) -> f32 {
        let size = (self.max - self.min).max(Vec3::ZERO);
        size.x * size.y + size.y * size.z + size.z * size.x
    }
}

/// Sorts things into boxes: the boxes, and the order the things have in them.
pub(crate) fn sorted(all: &[Around]) -> (Vec<Node>, Vec<u32>) {
    let mut order: Vec<u32> = (0..all.len() as u32).collect();
    let empty = Node {
        min: [0.0; 3],
        first: 0,
        max: [0.0; 3],
        count: 0,
    };
    let mut nodes = vec![empty];
    if all.is_empty() {
        return (nodes, order);
    }
    let mut todo = vec![(0usize, 0usize, all.len(), 0usize)];
    while let Some((at, start, end, depth)) = todo.pop() {
        let part = &mut order[start..end];
        let mut whole = Around::NOTHING;
        let mut middles = Around::NOTHING;
        for &i in part.iter() {
            whole = whole.with(all[i as usize]);
            middles = middles.with(Around::point(all[i as usize].middle()));
        }
        let split = (part.len() > LEAF).then(|| split(all, part, &middles, depth));
        nodes[at] = Node {
            min: whole.min.to_array(),
            max: whole.max.to_array(),
            first: start as u32,
            count: part.len() as u32,
        };
        if let Some(split) = split {
            let first = nodes.len();
            nodes[at].first = first as u32;
            nodes[at].count = 0;
            nodes.extend([empty; 2]);
            todo.push((first, start, start + split, depth + 1));
            todo.push((first + 1, start + split, end, depth + 1));
        }
    }
    (nodes, order)
}

/// Puts what belongs in the first box in front, and says how much that is.
fn split(all: &[Around], part: &mut [u32], middles: &Around, depth: usize) -> usize {
    let size = middles.max - middles.min;
    let axis = (0..3).fold(0, |a, b| if size[b] > size[a] { b } else { a });
    let place = |i: u32| all[i as usize].middle()[axis];
    if depth < FREE_DEPTH && size[axis] > 0.0 {
        let scale = BINS as f32 / size[axis];
        let bin = |i: u32| (((place(i) - middles.min[axis]) * scale) as usize).min(BINS - 1);
        let mut bins = [(Around::NOTHING, 0usize); BINS];
        for &i in part.iter() {
            let bin = &mut bins[bin(i)];
            *bin = (bin.0.with(all[i as usize]), bin.1 + 1);
        }
        let mut after = [0.0f32; BINS];
        let (mut sum, mut count) = (Around::NOTHING, 0);
        for i in (1..BINS).rev() {
            (sum, count) = (sum.with(bins[i].0), count + bins[i].1);
            after[i] = if count > 0 {
                sum.area() * count as f32
            } else {
                0.0
            };
        }
        let (mut sum, mut count) = (Around::NOTHING, 0);
        let mut best = (f32::INFINITY, 0);
        for i in 0..BINS - 1 {
            (sum, count) = (sum.with(bins[i].0), count + bins[i].1);
            if count > 0 && count < part.len() {
                let cost = sum.area() * count as f32 + after[i + 1];
                if cost < best.0 {
                    best = (cost, i + 1);
                }
            }
        }
        if best.0.is_finite() {
            let mut front = 0;
            for i in 0..part.len() {
                if bin(part[i]) < best.1 {
                    part.swap(i, front);
                    front += 1;
                }
            }
            return front;
        }
    }
    let half = part.len() / 2;
    part.select_nth_unstable_by(half, |a, b| place(*a).total_cmp(&place(*b)));
    half
}

struct Shape {
    id: u64,
    nodes: Vec<Node>,
    /// Three corners each.
    triangles: Vec<[[f32; 3]; 3]>,
}

/// A shape that light bounces off, for a [`BounceThing`]. Making one takes a
/// while for large meshes, so keep it; clones share it.
#[derive(Clone)]
pub struct BounceMesh(std::sync::Arc<Shape>);

impl std::fmt::Debug for BounceMesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BounceMesh({} triangles)", self.0.triangles.len())
    }
}

impl PartialEq for BounceMesh {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl BounceMesh {
    /// From corners and three numbers of corners for each triangle. Triangles
    /// that are broken or have no surface are left out.
    pub fn new(corners: &[[f32; 3]], indices: &[u32]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let corner = |i: u32| corners.get(i as usize).copied();
        let mut triangles: Vec<[[f32; 3]; 3]> = indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|&[a, b, c]| Some([corner(a)?, corner(b)?, corner(c)?]))
            .filter(|t| {
                let [a, b, c] = t.map(Vec3::from);
                let area = (b - a).cross(c - a).length_squared();
                area.is_finite() && area > 0.0
            })
            .collect();
        let around: Vec<Around> = triangles
            .iter()
            .map(|t| {
                let points = t.iter().map(|p| Around::point(Vec3::from(*p)));
                points.fold(Around::NOTHING, Around::with)
            })
            .collect();
        let (nodes, order) = sorted(&around);
        triangles = order.iter().map(|&i| triangles[i as usize]).collect();
        Self(std::sync::Arc::new(Shape {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            nodes,
            triangles,
        }))
    }

    pub fn from_data(data: &MeshData) -> Self {
        let corners: Vec<_> = data.vertices.iter().map(|v| v.position).collect();
        Self::new(&corners, &data.indices)
    }

    pub fn triangles(&self) -> usize {
        self.0.triangles.len()
    }

    /// The box around it.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        (self.0.nodes[0].min, self.0.nodes[0].max)
    }

    pub(crate) fn id(&self) -> u64 {
        self.0.id
    }

    pub(crate) fn nodes(&self) -> &[Node] {
        &self.0.nodes
    }

    pub(crate) fn corners(&self) -> &[[[f32; 3]; 3]] {
        &self.0.triangles
    }

    /// How large it is once `place` has moved it.
    pub(crate) fn around(&self, place: &quasar_math::Affine3A) -> Around {
        let whole = self.0.nodes[0];
        let ends = [whole.min, whole.max];
        (0..8).fold(Around::NOTHING, |a, i| {
            let corner = Vec3::from_array(std::array::from_fn(|k| ends[(i >> k) & 1][k]));
            a.with(Around::point(place.transform_point3(corner)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every box holds what is in it, everything is in one, and none is too
    /// deep for the shader.
    fn check(all: &[Around]) {
        let (nodes, order) = sorted(all);
        let mut seen = vec![false; all.len()];
        let mut todo = vec![(0usize, 1usize)];
        while let Some((at, depth)) = todo.pop() {
            assert!(depth <= DEEPEST, "{depth} deep");
            let node = nodes[at];
            let holds = |min: Vec3, max: Vec3| {
                min.cmpge(Vec3::from(node.min)).all() && max.cmple(Vec3::from(node.max)).all()
            };
            if node.count == 0 {
                for i in [node.first as usize, node.first as usize + 1] {
                    assert!(holds(nodes[i].min.into(), nodes[i].max.into()));
                    todo.push((i, depth + 1));
                }
            } else {
                assert!(node.count as usize <= LEAF);
                for &i in &order[node.first as usize..][..node.count as usize] {
                    assert!(!std::mem::replace(&mut seen[i as usize], true));
                    assert!(holds(all[i as usize].min, all[i as usize].max));
                }
            }
        }
        assert!(seen.into_iter().all(|s| s));
    }

    #[test]
    fn everything_is_in_a_box_that_holds_it() {
        let ball = BounceMesh::from_data(&MeshData::sphere(1.0, 24, 48));
        assert!(ball.triangles() > 2000);
        let around = |t: &[[f32; 3]; 3]| {
            let points = t.iter().map(|p| Around::point(Vec3::from(*p)));
            points.fold(Around::NOTHING, Around::with)
        };
        check(&ball.corners().iter().map(around).collect::<Vec<_>>());
        // All in one place, and each twice as far as the one before.
        check(&[Around::point(Vec3::ONE); 1000]);
        let far = |i: i32| Around::point(Vec3::X * 2f32.powi(i));
        check(&(-60..60).map(far).collect::<Vec<_>>());
    }

    #[test]
    fn broken_triangles_are_left_out() {
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [f32::NAN; 3]];
        let mesh = BounceMesh::new(&corners, &[0, 1, 2, 0, 0, 1, 0, 1, 3, 0, 1, 9, 0]);
        assert_eq!(mesh.triangles(), 1);
        assert_eq!(BounceMesh::new(&[], &[]).triangles(), 0);
    }
}
