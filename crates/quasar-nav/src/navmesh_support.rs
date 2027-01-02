//! Triangle navigation meshes: point location, A* over triangles and a
//! funnel pass that pulls the corridor into a straight path.
//!
//! `Crowd::mesh` makes one from the colliders of a physics world. Walkable
//! triangles from elsewhere (Recast, a level editor) go to [`NavMesh::new`].
//! Meshes are Y-up: paths are straightened in the XZ plane and keep the
//! heights of the mesh vertices they bend around.
//!
//! Searches use [`astar`] over the triangle adjacency graph, so
//! they share its determinism, limits and cancellation.
use crate::{Graph, NavError, NavResult, Neighbor, SearchOptions, SearchOutcome, astar};
use quasar_core::FxHashMap;

/// A walkable triangle mesh with precomputed edge adjacency.
///
/// With the feature `serde` it can be saved and loaded, as its `vertices` and
/// `triangles`.
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "Corners", into = "Corners")
)]
pub struct NavMesh {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    /// For each triangle and edge `i` (vertices `i` and `i + 1`), the
    /// triangle on the other side.
    neighbors: Vec<[Option<u32>; 3]>,
    centroids: Vec<[f32; 3]>,
    squares: Squares,
}

/// What a file has of a mesh.
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct Corners {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

#[cfg(feature = "serde")]
impl TryFrom<Corners> for NavMesh {
    type Error = NavError;

    fn try_from(from: Corners) -> NavResult<Self> {
        Self::new(from.vertices, from.triangles)
    }
}

#[cfg(feature = "serde")]
impl From<NavMesh> for Corners {
    fn from(mesh: NavMesh) -> Self {
        Self {
            vertices: mesh.vertices,
            triangles: mesh.triangles,
        }
    }
}

/// The triangles over each square of the ground, to find them by place.
#[derive(Clone, Debug, Default)]
struct Squares {
    least: [f32; 2],
    side: f32,
    count: [usize; 2],
    /// Where each square's triangles start; one more for the end.
    starts: Vec<u32>,
    triangles: Vec<u32>,
}

impl Squares {
    fn new(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Self {
        let bounds = |points: &mut dyn Iterator<Item = [f32; 3]>| {
            let nothing = [[f32::INFINITY; 2], [f32::NEG_INFINITY; 2]];
            points.fold(nothing, |[a, b], p| {
                let p = [p[0], p[2]];
                let least = [a[0].min(p[0]), a[1].min(p[1])];
                [least, [b[0].max(p[0]), b[1].max(p[1])]]
            })
        };
        let corners = |t: &[u32; 3]| t.map(|v| vertices[v as usize]);
        let [least, most] = bounds(&mut triangles.iter().flat_map(corners));
        let wide = [most[0] - least[0], most[1] - least[1]];
        // About as many squares as triangles, however long and thin it is.
        let side = (wide[0] * wide[1] / triangles.len().max(1) as f32).sqrt();
        let side = side.max(wide[0].max(wide[1]) / 4096.0);
        if !(side.is_finite() && side > 0.0) {
            return Self::default();
        }
        let mut squares = Self {
            least,
            side,
            count: wide.map(|w| (w / side) as usize + 1),
            ..Self::default()
        };
        let mut lists = vec![Vec::new(); squares.count[0] * squares.count[1]];
        for (i, triangle) in triangles.iter().enumerate() {
            let [from, to] = bounds(&mut corners(triangle).into_iter());
            for square in squares.touched(from, to) {
                lists[square].push(i as u32);
            }
        }
        squares.starts.push(0);
        for list in lists {
            squares.triangles.extend(list);
            squares.starts.push(squares.triangles.len() as u32);
        }
        squares
    }

    fn touched(&self, from: [f32; 2], to: [f32; 2]) -> impl Iterator<Item = usize> + use<> {
        let count = self.count;
        let at = |v: f32, i: usize| {
            let square = ((v - self.least[i]) / self.side).max(0.0) as usize;
            square.min(count[i].saturating_sub(1))
        };
        let (x, z) = (at(from[0], 0)..=at(to[0], 0), at(from[1], 1)..=at(to[1], 1));
        // Of a mesh without triangles none.
        let all = (count[0] > 0).then_some(());
        all.into_iter().flat_map(move |()| {
            let x = x.clone();
            z.clone()
                .flat_map(move |z| x.clone().map(move |x| z * count[0] + x))
        })
    }

    /// The triangles that may touch an area, some more than once.
    fn near(&self, from: [f32; 2], to: [f32; 2]) -> impl Iterator<Item = u32> {
        self.touched(from, to).flat_map(|square| {
            let range = self.starts[square] as usize..self.starts[square + 1] as usize;
            self.triangles[range].iter().copied()
        })
    }
}

impl NavMesh {
    /// Builds a mesh. Triangles must index existing vertices, be
    /// non-degenerate, and share each edge with at most one other triangle.
    pub fn new(vertices: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>) -> NavResult<Self> {
        let invalid = |message: String| NavError::Navmesh(message);
        if vertices.iter().flatten().any(|value| !value.is_finite()) {
            return Err(invalid("vertex coordinates must be finite".into()));
        }
        if triangles.len() >= u32::MAX as usize {
            return Err(invalid("too many triangles".into()));
        }
        let mut edges: FxHashMap<(u32, u32), (u32, usize)> = FxHashMap::default();
        let mut neighbors = vec![[None; 3]; triangles.len()];
        let mut centroids = Vec::with_capacity(triangles.len());
        for (index, triangle) in triangles.iter().enumerate() {
            if triangle.iter().any(|v| *v as usize >= vertices.len()) {
                return Err(invalid(format!(
                    "triangle {index} indexes a missing vertex"
                )));
            }
            let [a, b, c] = triangle.map(|v| vertices[v as usize]);
            if area2_xz(a, b, c).abs() <= f32::EPSILON {
                return Err(invalid(format!("triangle {index} is degenerate in XZ")));
            }
            centroids.push(std::array::from_fn(|axis| {
                (a[axis] + b[axis] + c[axis]) / 3.0
            }));
            for edge in 0..3 {
                let (p, q) = (triangle[edge], triangle[(edge + 1) % 3]);
                let key = (p.min(q), p.max(q));
                match edges.insert(key, (index as u32, edge)) {
                    None => {}
                    Some((other, other_edge)) => {
                        if neighbors[other as usize][other_edge].is_some()
                            || neighbors[index][edge].is_some()
                        {
                            return Err(invalid(format!(
                                "edge {p}-{q} is shared by more than two triangles"
                            )));
                        }
                        neighbors[other as usize][other_edge] = Some(index as u32);
                        neighbors[index][edge] = Some(other);
                    }
                }
            }
        }
        Ok(Self {
            squares: Squares::new(&vertices, &triangles),
            vertices,
            triangles,
            neighbors,
            centroids,
        })
    }

    pub fn vertices(&self) -> &[[f32; 3]] {
        &self.vertices
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// The triangle under `point` (XZ containment), choosing the one whose
    /// plane is vertically closest when several overlap (stacked floors).
    pub fn locate(&self, point: [f32; 3]) -> Option<u32> {
        if !point.iter().all(|value| value.is_finite()) {
            return None;
        }
        let mut best: Option<(f32, u32)> = None;
        let at = [point[0], point[2]];
        for index in self.squares.near(at, at) {
            let [a, b, c] = self.corners(index);
            let Some(height) = height_at(a, b, c, point) else {
                continue;
            };
            let gap = (height - point[1]).abs();
            if best.is_none_or(|(current, _)| gap < current) {
                best = Some((gap, index));
            }
        }
        best.map(|(_, index)| index)
    }

    /// The place on the mesh nearest to `point`, if there is one within
    /// `reach`. For whoever may stand a little off the mesh.
    ///
    /// On a slope that is not the place straight below, which
    /// [`locate`](Self::locate) goes by. Of several that are equally near it
    /// is the one on the first triangle.
    pub fn nearest(&self, point: [f32; 3], reach: f32) -> Option<[f32; 3]> {
        if !point.iter().chain([&reach]).all(|value| value.is_finite()) {
            return None;
        }
        let at = |by: f32| [point[0] + by, point[2] + by];
        let mut best: Option<(f32, u32, [f32; 3])> = None;
        for index in self.squares.near(at(-reach), at(reach)) {
            let place = nearest_on(self.corners(index), point);
            let far = distance(place, point);
            if far <= reach && best.is_none_or(|(f, i, _)| (far, index) < (f, i)) {
                best = Some((far, index, place));
            }
        }
        best.map(|(.., place)| place)
    }

    fn corners(&self, triangle: u32) -> [[f32; 3]; 3] {
        self.triangles[triangle as usize].map(|v| self.vertices[v as usize])
    }

    /// Triangles from the one under `from` to the one under `to`.
    pub fn find_corridor(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        options: SearchOptions,
    ) -> Option<Vec<u32>> {
        let start = self.locate(from)?;
        let goal = self.locate(to)?;
        let target = self.centroids[goal as usize];
        match astar(
            self,
            start,
            goal,
            |triangle| distance(self.centroids[triangle as usize], target),
            options,
        ) {
            SearchOutcome::Found(path) => Some(path.nodes),
            _ => None,
        }
    }

    /// A straight path from `from` to `to` through the mesh: the corridor,
    /// pulled taut with the funnel algorithm. Returns `None` when either end
    /// is off the mesh or no corridor connects them.
    pub fn find_path(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        options: SearchOptions,
    ) -> Option<Vec<[f32; 3]>> {
        let corridor = self.find_corridor(from, to, options)?;
        Some(self.straighten(from, to, &corridor))
    }

    /// Left and right portal points between consecutive corridor triangles,
    /// as seen walking from `from` toward `to`.
    fn portals(&self, from: [f32; 3], to: [f32; 3], corridor: &[u32]) -> Vec<([f32; 3], [f32; 3])> {
        let mut portals = Vec::with_capacity(corridor.len() + 1);
        portals.push((from, from));
        for pair in corridor.windows(2) {
            let (current, next) = (pair[0] as usize, pair[1]);
            let Some(edge) = self.neighbors[current]
                .iter()
                .position(|neighbor| *neighbor == Some(next))
            else {
                continue;
            };
            let triangle = self.triangles[current];
            let p = self.vertices[triangle[edge] as usize];
            let q = self.vertices[triangle[(edge + 1) % 3] as usize];
            // Orient each portal the way the funnel expects (left inward of
            // right as seen from this triangle).
            let centre = self.centroids[current];
            if triarea2(centre, p, q) >= 0.0 {
                portals.push((p, q));
            } else {
                portals.push((q, p));
            }
        }
        portals.push((to, to));
        portals
    }

    /// Simple stupid funnel algorithm in XZ.
    fn straighten(&self, from: [f32; 3], to: [f32; 3], corridor: &[u32]) -> Vec<[f32; 3]> {
        let portals = self.portals(from, to, corridor);
        let mut path = vec![from];
        let (mut apex, mut left, mut right) = (from, portals[0].0, portals[0].1);
        let (mut left_index, mut right_index) = (0usize, 0usize);
        let mut index = 1usize;
        while index < portals.len() {
            let (portal_left, portal_right) = portals[index];
            // Tighten the right side.
            if triarea2(apex, right, portal_right) <= 0.0 {
                if same_xz(apex, right) || triarea2(apex, left, portal_right) > 0.0 {
                    right = portal_right;
                    right_index = index;
                } else {
                    // Right crossed left: the left point becomes a corner.
                    push_point(&mut path, left);
                    apex = left;
                    let apex_index = left_index;
                    (left, right) = (apex, apex);
                    (left_index, right_index) = (apex_index, apex_index);
                    index = apex_index + 1;
                    continue;
                }
            }
            // Tighten the left side.
            if triarea2(apex, left, portal_left) >= 0.0 {
                if same_xz(apex, left) || triarea2(apex, right, portal_left) < 0.0 {
                    left = portal_left;
                    left_index = index;
                } else {
                    push_point(&mut path, right);
                    apex = right;
                    let apex_index = right_index;
                    (left, right) = (apex, apex);
                    (left_index, right_index) = (apex_index, apex_index);
                    index = apex_index + 1;
                    continue;
                }
            }
            index += 1;
        }
        push_point(&mut path, to);
        path
    }
}

impl Graph for NavMesh {
    type Node = u32;
    fn neighbors(&self, node: u32, output: &mut Vec<Neighbor<u32>>) {
        output.clear();
        let from = self.centroids[node as usize];
        for neighbor in self.neighbors[node as usize].iter().flatten() {
            let cost = distance(from, self.centroids[*neighbor as usize]);
            output.push(Neighbor::new(*neighbor, cost));
        }
    }
    fn dense_len(&self) -> usize {
        self.triangles.len()
    }
    fn dense_index(&self, node: u32) -> Option<usize> {
        ((node as usize) < self.triangles.len()).then_some(node as usize)
    }
    fn dense_node(&self, index: usize) -> Option<u32> {
        (index < self.triangles.len()).then_some(index as u32)
    }
}

/// Twice the signed area of `abc` projected on XZ.
fn area2_xz(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2])
}

/// The funnel's signed area (Mikko Mononen's "simple stupid funnel"
/// convention) in XZ.
fn triarea2(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    (c[0] - a[0]) * (b[2] - a[2]) - (b[0] - a[0]) * (c[2] - a[2])
}

fn same_xz(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).abs() <= 1e-6 && (a[2] - b[2]).abs() <= 1e-6
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn push_point(path: &mut Vec<[f32; 3]>, point: [f32; 3]) {
    if path.last() != Some(&point) {
        path.push(point);
    }
}

/// The place on a triangle that is nearest to `point`.
fn nearest_on(corners: [[f32; 3]; 3], point: [f32; 3]) -> [f32; 3] {
    type V = [f64; 3];
    let sub = |a: V, b: V| -> V { std::array::from_fn(|i| a[i] - b[i]) };
    let dot = |a: V, b: V| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: V, b: V| -> V {
        std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            a[j] * b[k] - a[k] * b[j]
        })
    };
    let point = point.map(f64::from);
    let [a, b, c] = corners.map(|corner| corner.map(f64::from));
    let edges = [(a, b), (b, c), (c, a)];
    let normal = cross(sub(b, a), sub(c, a));
    let inside = |(p, q)| dot(cross(normal, sub(q, p)), sub(point, p)) >= 0.0;
    if edges.into_iter().all(inside) {
        let off = dot(normal, sub(point, a)) / dot(normal, normal);
        return std::array::from_fn(|i| (point[i] - normal[i] * off) as f32);
    }
    let [first, rest @ ..] = edges.map(|(p, q)| {
        let way = sub(q, p);
        let part = (dot(sub(point, p), way) / dot(way, way)).clamp(0.0, 1.0);
        let place: V = std::array::from_fn(|i| p[i] + way[i] * part);
        let off = sub(place, point);
        (dot(off, off), place)
    });
    let nearer = |a: (f64, V), b: (f64, V)| if b.0 < a.0 { b } else { a };
    rest.into_iter().fold(first, nearer).1.map(|v| v as f32)
}

/// Height of the triangle's plane at `point`'s XZ, when `point` lies inside
/// the triangle in XZ (edges included).
fn height_at(a: [f32; 3], b: [f32; 3], c: [f32; 3], point: [f32; 3]) -> Option<f32> {
    let area = area2_xz(a, b, c);
    let wa = area2_xz(b, c, point) / area;
    let wb = area2_xz(c, a, point) / area;
    let wc = 1.0 - wa - wb;
    const EPS: f32 = -1e-5;
    (wa >= EPS && wb >= EPS && wc >= EPS).then(|| wa * a[1] + wb * b[1] + wc * c[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3x3 square of unit cells (two triangles each) with the middle
    /// cell removed: a ring around a hole.
    fn ring() -> NavMesh {
        ring_with_heights(|_| 0.0)
    }

    fn ring_with_heights(height: impl Fn(f32) -> f32) -> NavMesh {
        let mut vertices = Vec::new();
        for z in 0..4 {
            for x in 0..4 {
                vertices.push([x as f32, height(x as f32), z as f32]);
            }
        }
        let at = |x: u32, z: u32| z * 4 + x;
        let mut triangles = Vec::new();
        for z in 0..3 {
            for x in 0..3 {
                if (x, z) == (1, 1) {
                    continue;
                }
                triangles.push([at(x, z), at(x + 1, z), at(x + 1, z + 1)]);
                triangles.push([at(x, z), at(x + 1, z + 1), at(x, z + 1)]);
            }
        }
        NavMesh::new(vertices, triangles).unwrap()
    }

    #[test]
    fn straight_line_inside_one_row() {
        let mesh = ring();
        let path = mesh
            .find_path([0.2, 0.0, 0.5], [2.8, 0.0, 0.5], SearchOptions::default())
            .unwrap();
        assert_eq!(path, vec![[0.2, 0.0, 0.5], [2.8, 0.0, 0.5]]);
    }

    #[test]
    fn path_bends_around_the_hole_at_its_corners() {
        let mesh = ring();
        let from = [0.5, 0.0, 1.5];
        let to = [2.5, 0.0, 1.5];
        let path = mesh.find_path(from, to, SearchOptions::default()).unwrap();
        assert_eq!(path.first(), Some(&from));
        assert_eq!(path.last(), Some(&to));
        // Two corners of the hole, both on the same side.
        assert_eq!(path.len(), 4, "{path:?}");
        let corners = &path[1..3];
        assert!(
            corners == [[1.0, 0.0, 1.0], [2.0, 0.0, 1.0]]
                || corners == [[1.0, 0.0, 2.0], [2.0, 0.0, 2.0]],
            "{path:?}"
        );
        // Every segment stays out of the hole.
        for segment in path.windows(2) {
            let middle = [
                (segment[0][0] + segment[1][0]) / 2.0,
                0.0,
                (segment[0][2] + segment[1][2]) / 2.0,
            ];
            assert!(mesh.locate(middle).is_some(), "{path:?}");
        }
    }

    #[test]
    fn off_mesh_and_bad_meshes_are_rejected() {
        let mesh = ring();
        assert!(mesh.locate([1.5, 0.0, 1.5]).is_none());
        assert!(
            mesh.find_path([1.5, 0.0, 1.5], [0.5, 0.0, 0.5], SearchOptions::default())
                .is_none()
        );
        assert!(NavMesh::new(vec![[0.0; 3]; 3], vec![[0, 1, 2]]).is_err());
        assert!(NavMesh::new(vec![[0.0; 3]], vec![[0, 1, 2]]).is_err());
    }

    #[test]
    fn heights_follow_the_mesh() {
        let mesh = ring_with_heights(|x| x * 2.0);
        let (from, to) = ([0.5, 1.0, 1.5], [2.5, 5.0, 1.5]);
        let path = mesh.find_path(from, to, SearchOptions::default()).unwrap();
        let heights: Vec<f32> = path.iter().map(|p| p[1]).collect();
        assert_eq!(heights, [1.0, 2.0, 4.0, 5.0], "{path:?}");
    }

    #[test]
    fn the_nearest_place_on_a_slope_is_not_straight_below() {
        let slope = vec![
            [-10.0, -10.0, -10.0],
            [10.0, 10.0, -10.0],
            [10.0, 10.0, 10.0],
        ];
        for triangle in [[0, 1, 2], [2, 1, 0]] {
            let mesh = NavMesh::new(slope.clone(), vec![triangle]).unwrap();
            // Inside, past the upper edge, and past a corner.
            for (point, place) in [
                ([0.0, 2.0, -2.0], [1.0, 1.0, -2.0]),
                ([11.0, 11.0, 0.0], [10.0, 10.0, 0.0]),
                ([12.0, 10.0, 12.0], [10.0, 10.0, 10.0]),
            ] {
                let far = distance(point, place);
                let found = mesh.nearest(point, far + 0.01).unwrap();
                assert!(distance(found, place) < 1e-5, "{found:?} {place:?}");
                assert_eq!(mesh.nearest(point, far - 0.01), None);
            }
        }
    }

    #[test]
    fn nearest_agrees_with_trying_many_places() {
        let mut rng = quasar_core::Rng::seed_from_u64(3);
        let mut value = |size: f32| (rng.next_f32() - 0.5) * size;
        for _ in 0..200 {
            let mut vertices = Vec::new();
            let mut triangles = Vec::new();
            while triangles.len() < 6 {
                let corners: [[f32; 3]; 3] = std::array::from_fn(|_| [(); 3].map(|()| value(8.0)));
                let [a, b, c] = corners;
                if area2_xz(a, b, c).abs() > 1.0 {
                    let first = vertices.len() as u32;
                    vertices.extend(corners);
                    triangles.push([first, first + 1, first + 2]);
                }
            }
            let mesh = NavMesh::new(vertices, triangles).unwrap();
            let point = [(); 3].map(|()| value(12.0));
            let mut least = f32::INFINITY;
            for index in 0..6 {
                let [a, b, c] = mesh.corners(index);
                for (i, j) in (0..=40).flat_map(|i| (0..=40 - i).map(move |j| (i, j))) {
                    let (u, v) = (i as f32 / 40.0, j as f32 / 40.0);
                    let place =
                        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * u + (c[k] - a[k]) * v);
                    least = least.min(distance(place, point));
                }
            }
            let found = distance(mesh.nearest(point, 100.0).unwrap(), point);
            assert!(
                found <= least + 1e-4 && found > least - 0.3,
                "{found} {least}"
            );
            // Looking at fewer triangles misses none.
            assert_eq!(mesh.nearest(point, found), mesh.nearest(point, 100.0));
            assert_eq!(mesh.nearest(point, found * 0.999), None);
        }
    }

    #[test]
    fn equally_near_places_are_on_the_first_triangle() {
        let floor = |y: f32| [[0.0, y, 0.0], [4.0, y, 0.0], [0.0, y, 4.0]];
        let vertices = [floor(2.0), floor(0.0)].concat();
        let mesh = NavMesh::new(vertices, vec![[0, 1, 2], [3, 4, 5]]).unwrap();
        let found = |y, reach| mesh.nearest([1.0, y, 1.0], reach);
        assert_eq!(found(1.0, 1.0), Some([1.0, 2.0, 1.0]));
        assert_eq!(found(1.0, 50.0), Some([1.0, 2.0, 1.0]));
        assert_eq!(found(0.9, 5.0), Some([1.0, 0.0, 1.0]));
        assert_eq!(found(0.0, 0.0), Some([1.0, 0.0, 1.0]));
        for reach in [-1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(found(0.0, reach), None);
        }
    }

    #[test]
    fn a_point_is_on_the_nearest_of_two_floors() {
        let floor = |y: f32| [[0.0, y, 0.0], [4.0, y, 0.0], [0.0, y, 4.0]];
        let vertices = [floor(0.0), floor(3.0)].concat();
        let mesh = NavMesh::new(vertices, vec![[0, 1, 2], [3, 4, 5]]).unwrap();
        assert_eq!(mesh.locate([1.0, 1.0, 1.0]), Some(0));
        assert_eq!(mesh.locate([1.0, 2.0, 1.0]), Some(1));
    }
}
