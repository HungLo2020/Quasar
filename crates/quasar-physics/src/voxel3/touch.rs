//! Where two grids of blocks touch.
//!
//! Parry looks at every block near the other grid in every step, although
//! only edges and corners can touch something: a flat side on a flat side is
//! held by the corners of the smaller one. Here each chunk knows its edges and
//! corners, and how far its blocks reach.
use super::EDGE;
use quasar_math::{IVec3, Mat3, Vec3};
use rapier3d::geometry::{ContactData, ContactManifoldData, NarrowPhase, SharedShape};
use rapier3d::math::Pose;
use rapier3d::parry::bounding_volume::Aabb;
use rapier3d::parry::query::details::{NormalConstraints, ShapeCastOptions};
use rapier3d::parry::query::{
    ClosestPoints, Contact, ContactManifold, ContactManifoldsWorkspace, DefaultQueryDispatcher,
    NonlinearRigidMotion, PersistentQueryDispatcher, QueryDispatcher, ShapeCastHit, ShapeDistance,
    ShapeIntersection, TrackedContact, TypedWorkspaceData, Unsupported, WorkspaceData,
};
use rapier3d::parry::shape::{Cuboid, Shape};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

/// A Rapier narrow phase that knows the chunks of a [`VoxelGrid`], so that
/// large ones cost little where they touch each other. The worlds in
/// [`dim3`](crate::dim3) have it. Give it to a Rapier world that you make
/// yourself: without it everything is the same, but slower.
///
/// ```
/// use quasar_physics::rapier3d::prelude::*;
///
/// let world = PhysicsWorld {
///     narrow_phase: quasar_physics::voxel3::narrow_phase(),
///     ..PhysicsWorld::default()
/// };
/// # let _ = world;
/// ```
///
/// [`VoxelGrid`]: super::VoxelGrid
pub fn narrow_phase() -> NarrowPhase {
    NarrowPhase::with_query_dispatcher(Dispatcher)
}

type Manifold = ContactManifold<ContactManifoldData, ContactData>;

/// No block, in [`Edges::sides`].
const NONE: u8 = 1 << 6;
/// All sides are covered.
const INSIDE: u8 = NONE - 1;
/// Nothing that only rests on something is as deep in it.
const DEEP: f32 = 0.01;
/// How far beside a point to look for what it is on, as a part of a block.
const ASIDE: f32 = 0.01;
/// A point may be this far outside a block that it counts for.
const SLACK: f32 = 0.01;

/// What can touch something in a chunk of whole blocks.
pub(super) struct Edges {
    /// The size of a cell.
    scale: Vec3,
    /// The box around its blocks that have an open side, from the first to
    /// the last.
    first: IVec3,
    last: IVec3,
    /// The covered sides of each block, two bits for each axis: up, then
    /// down.
    sides: Box<[u8; (EDGE * EDGE * EDGE) as usize]>,
    /// Blocks at a corner, then those at an edge.
    corners: Vec<IVec3>,
    edges: Vec<IVec3>,
    /// Its blocks in as few boxes as is easy, once something fast needs them.
    boxes: OnceLock<Arc<[Aabb]>>,
}

/// Along how many axes a block has an open side: 3 at a corner, 2 at an edge
/// and 1 in a flat side.
fn open_axes(sides: u8) -> usize {
    (0..3).filter(|axis| sides >> (axis * 2) & 3 != 3).count()
}

impl Edges {
    /// Each block with its covered sides.
    pub(super) fn new(scale: Vec3, blocks: impl Iterator<Item = (IVec3, u8)>) -> Self {
        let mut all = Self {
            scale,
            first: IVec3::MAX,
            last: IVec3::MIN,
            sides: Box::new([NONE; (EDGE * EDGE * EDGE) as usize]),
            corners: Vec::new(),
            edges: Vec::new(),
            boxes: OnceLock::new(),
        };
        for (at, sides) in blocks.filter(|(_, sides)| *sides != INSIDE) {
            all.sides[super::grid::index(at)] = sides;
            (all.first, all.last) = (all.first.min(at), all.last.max(at));
            match open_axes(sides) {
                3 => all.corners.push(at),
                2 => all.edges.push(at),
                _ => {}
            }
        }
        all
    }

    /// The box around everything, by its middle and half its size.
    fn around(&self) -> (Vec3, Vec3) {
        let (from, to) = (self.first.as_vec3(), (self.last + 1).as_vec3());
        (
            (from + to) / 2.0 * self.scale,
            (to - from) / 2.0 * self.scale,
        )
    }

    /// The cells that a box reaches, if there are any.
    fn cells(&self, middle: Vec3, half: Vec3) -> Option<[IVec3; 2]> {
        let first = ((middle - half) / self.scale).floor().as_ivec3();
        let last = ((middle + half) / self.scale).floor().as_ivec3();
        let (first, last) = (first.max(self.first), last.min(self.last));
        first.cmple(last).all().then_some([first, last])
    }

    /// Grows each box along x, then z, then y.
    fn boxes(&self) -> Arc<[Aabb]> {
        let mut left: Vec<bool> = self.sides.iter().map(|sides| *sides != NONE).collect();
        let mut boxes = Vec::new();
        for first in cells_in(self.first, self.last) {
            if !left[super::grid::index(first)] {
                continue;
            }
            let mut last = first;
            for way in [IVec3::X, IVec3::Z, IVec3::Y] {
                loop {
                    let next = (first * (1 - way) + (last + 1) * way, last + way);
                    let is_free = (last + way).max_element() < EDGE
                        && cells_in(next.0, next.1).all(|c| left[super::grid::index(c)]);
                    if !is_free {
                        break;
                    }
                    last += way;
                }
            }
            for cell in cells_in(first, last) {
                left[super::grid::index(cell)] = false;
            }
            let [from, to] = [first, last + 1].map(|c| c.as_vec3() * self.scale);
            boxes.push(Aabb::new(from, to));
        }
        boxes.into()
    }

    /// Whether there is nothing where the surface goes on from a point of it
    /// towards another one. The blocks beside the corner of a shaft are joined
    /// to one that covers the shaft, which something as wide as it would
    /// catch on.
    fn is_hole(&self, point: Vec3, to: Vec3, inside: Vec3) -> bool {
        let way = (to - point).normalize_or_zero();
        if way == Vec3::ZERO {
            return false;
        }
        let near = self.scale.min_element() * ASIDE;
        let at = ((point + (way * 2.0 + inside) * near) / self.scale).floor();
        let at = at.as_ivec3();
        // What is next to the chunk isn't known.
        within(at, [IVec3::ZERO, IVec3::splat(EDGE - 1)]) && self.sides(at) == NONE
    }

    fn sides(&self, at: IVec3) -> u8 {
        self.sides[super::grid::index(at)]
    }

    fn middle(&self, at: IVec3) -> Vec3 {
        (at.as_vec3() + 0.5) * self.scale
    }
}

/// The edges of shapes that are in use, by where the shape is in memory. The
/// colliders have to be Parry's own voxels, which everything can work with,
/// and those have no room for this.
static KNOWN: LazyLock<RwLock<HashMap<usize, Arc<Edges>>>> = LazyLock::new(RwLock::default);

/// Keeps the edges of a shape known.
pub(super) struct Known {
    /// Nothing else gets the same place while this is here.
    _shape: SharedShape,
    place: usize,
}

fn place_of(shape: &dyn Shape) -> usize {
    std::ptr::from_ref(shape).cast::<()>().addr()
}

/// The blocks of a chunk in a few boxes.
pub(super) fn boxes_of(shape: &dyn Shape) -> Option<Arc<[Aabb]>> {
    shape.as_voxels()?;
    let known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    let edges = known.get(&place_of(shape))?.clone();
    drop(known);
    Some(edges.boxes.get_or_init(|| edges.boxes()).clone())
}

impl Known {
    pub(super) fn new(shape: &SharedShape, edges: Edges) -> Self {
        let place = place_of(&*shape.0);
        let mut known = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
        known.insert(place, Arc::new(edges));
        Self {
            _shape: shape.clone(),
            place,
        }
    }
}

impl Drop for Known {
    fn drop(&mut self) {
        let mut known = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
        known.remove(&self.place);
    }
}

/// What two chunks remember from step to step. Rapier drops it when one of
/// them has another shape.
#[derive(Clone)]
struct Memory {
    edges: [Arc<Edges>; 2],
    /// Which blocks each manifold is of, from the lowest up.
    names: Vec<u64>,
}

impl WorkspaceData for Memory {
    fn as_typed_workspace_data(&self) -> TypedWorkspaceData<'_> {
        TypedWorkspaceData::Custom
    }

    fn clone_dyn(&self) -> Box<dyn WorkspaceData> {
        Box::new(self.clone())
    }
}

/// Blocks in a row, with nothing between them to catch on, are one box. It
/// goes on for ever where a side is covered, here from -1 to [`EDGE`].
fn joined(at: IVec3, sides: u8) -> [IVec3; 2] {
    let covered =
        |bit: usize| IVec3::from_array([0, 1, 2].map(|i| i32::from(sides) >> (i * 2 + bit) & 1));
    let (up, down) = (covered(0), covered(1));
    [at * (1 - down) - down, at * (1 - up) + up * EDGE]
}

/// A number for that box, in 30 bits.
fn name([first, last]: [IVec3; 2]) -> u64 {
    let all = first.to_array().into_iter().chain(last.to_array());
    all.fold(0, |name, v| name << 5 | (v + 1) as u64)
}

/// The box itself, by its middle and half its size, cut off at `limits`.
fn cut(of: &Edges, [first, last]: [IVec3; 2], limits: [Vec3; 2]) -> (Vec3, Vec3) {
    let (mut from, mut to) = (first.as_vec3() * of.scale, (last + 1).as_vec3() * of.scale);
    let ends = first.cmplt(IVec3::ZERO);
    from = Vec3::select(ends, from.max(limits[0]), from);
    let ends = last.cmpge(IVec3::splat(EDGE));
    to = Vec3::select(ends, to.min(limits[1]), to);
    ((from + to) / 2.0, (to - from) / 2.0)
}

fn within(at: IVec3, [first, last]: [IVec3; 2]) -> bool {
    at.cmpge(first).all() && at.cmple(last).all()
}

fn touch(pose: &Pose, prediction: f32, memory: &mut Memory, manifolds: &mut Vec<Manifold>) {
    let mut old = std::mem::take(manifolds);
    let mut names = std::mem::take(&mut memory.names);
    if names.len() != old.len() {
        // Rapier threw them away.
        (names, old) = (Vec::new(), Vec::new());
    }
    let [one, two] = [&*memory.edges[0], &*memory.edges[1]];
    let back = pose.inverse();
    let turns = [back, *pose].map(|p| Mat3::from_quat(p.rotation).abs());
    // Each of them as the other one sees it.
    let ((middle1, half1), (middle2, half2)) = (one.around(), two.around());
    let seen1 = (back * middle1, turns[0] * half1 + prediction);
    let seen2 = (*pose * middle2, turns[1] * half2 + prediction);
    let (Some(area1), Some(area2)) = (one.cells(seen2.0, seen2.1), two.cells(seen1.0, seen1.1))
    else {
        return;
    };

    // Which blocks could touch, by the boxes that they are part of.
    let near = |list: &[IVec3], area| -> Vec<IVec3> {
        list.iter().copied().filter(|c| within(*c, area)).collect()
    };
    let (corners1, corners2) = (near(&one.corners, area1), near(&two.corners, area2));
    let edges2 = two.edges.iter().any(|c| within(*c, area2));
    let mut pairs: Vec<(u64, IVec3, IVec3)> = Vec::new();
    let mut pair = |at1: IVec3, sides1, at2: IVec3, sides2| {
        let name = name(joined(at1, sides1)) << 30 | name(joined(at2, sides2));
        pairs.push((name, at1, at2));
    };
    let reach1 = turns[0] * (one.scale / 2.0 + prediction);
    let reach2 = turns[1] * (two.scale / 2.0 + prediction);
    let mut from_first = |at1: IVec3, least: usize| {
        let Some([first, last]) = two.cells(back * one.middle(at1), reach1) else {
            return;
        };
        for at2 in cells_in(first, last) {
            let sides = two.sides(at2);
            if sides != NONE && open_axes(sides) >= least {
                pair(at1, one.sides(at1), at2, sides);
            }
        }
    };
    for at in &corners1 {
        from_first(*at, 1);
    }
    // An edge can't touch a flat side without one of its ends.
    if !corners2.is_empty() || edges2 {
        for at in one.edges.iter().filter(|c| within(**c, area1)) {
            from_first(*at, 2);
        }
    }
    for at2 in corners2 {
        let Some([first, last]) = one.cells(*pose * two.middle(at2), reach2) else {
            continue;
        };
        for at1 in cells_in(first, last) {
            let sides = one.sides(at1);
            // The others were found from the other side.
            if sides != NONE && open_axes(sides) == 1 {
                pair(at1, sides, at2, two.sides(at2));
            }
        }
    }
    pairs.sort_unstable_by_key(|(name, at1, at2)| (*name, at1.to_array(), at2.to_array()));

    // Boxes go on well past what could touch them.
    let margin = (one.scale + two.scale) * 5.0;
    let limits1 = [seen2.0 - seen2.1 - margin, seen2.0 + seen2.1 + margin];
    let limits2 = [seen1.0 - seen1.1 - margin, seen1.0 + seen1.1 + margin];
    let turn = Mat3::from_quat(pose.rotation);
    let mut before = 0;
    for pairs in pairs.chunk_by(|a, b| a.0 == b.0) {
        let (name, at1, at2) = pairs[0];
        while names.get(before).is_some_and(|n| *n < name) {
            before += 1;
        }
        let mut manifold = match names.get(before) {
            Some(n) if *n == name => old[before].take(),
            _ => {
                let [a, b] = [at1, at2].map(|c| super::grid::index(c) as u32);
                ContactManifold::with_data(a, b, ContactManifoldData::default())
            }
        };
        let (middle1, half1) = cut(one, joined(at1, one.sides(at1)), limits1);
        let (middle2, half2) = cut(two, joined(at2, two.sides(at2)), limits2);
        // Points are counted from the middles, and those move along with
        // where the boxes are cut off.
        let was = |pose: Option<&Pose>| pose.map_or(Vec3::ZERO, |p| p.translation);
        let aside1 = middle1 - was(manifold.subshape_pos1());
        let aside2 = middle2 - was(manifold.subshape_pos2());
        for point in &mut manifold.points {
            point.local_p1 -= aside1;
            point.local_p2 -= aside2;
        }
        manifold.set_subshape_pos1(Some(Pose::from_translation(middle1)));
        manifold.set_subshape_pos2(Some(Pose::from_translation(middle2)));
        let between = Pose::from_translation(-middle1) * *pose * Pose::from_translation(middle2);
        let _ = DefaultQueryDispatcher.contact_manifold_convex_convex(
            &between,
            &Cuboid::new(half1),
            &Cuboid::new(half2),
            None,
            None,
            prediction,
            &mut manifold,
        );
        // Only points on blocks that are there, not all along the boxes.
        let normal = manifold.local_n1;
        let deep = (one.scale / 2.0).dot(normal.abs())
            + (two.scale / 2.0).dot((turn.transpose() * normal).abs());
        let inside = turn.transpose() * normal;
        let count = manifold.points.len().max(1) as f32;
        let sum =
            |sum: [Vec3; 2], p: &TrackedContact<_>| [sum[0] + p.local_p1, sum[1] + p.local_p2];
        let [center1, center2] = manifold.points.iter().fold([Vec3::ZERO; 2], sum);
        let (center1, center2) = (center1 / count + middle1, center2 / count + middle2);
        manifold.points.retain(|point| {
            let (on1, on2) = (point.local_p1 + middle1, point.local_p2 + middle2);
            if one.is_hole(on1, center1, -normal) || two.is_hole(on2, center2, inside) {
                return false;
            }
            pairs.iter().any(|(_, at1, at2)| {
                let (block1, block2) = (one.middle(*at1), two.middle(*at2));
                // It may be shorter to go out the other way, where the box
                // goes on but the block doesn't.
                let apart = (*pose * block2 - block1).dot(normal);
                (point.dist >= 0.0 || -(apart + deep) < point.dist)
                    && (on1 - block1).abs().cmple(one.scale / 2.0 + SLACK).all()
                    && (on2 - block2).abs().cmple(two.scale / 2.0 + SLACK).all()
            })
        });
        if !manifold.points.is_empty() {
            manifolds.push(manifold);
            memory.names.push(name);
        }
    }
}

fn cells_in(first: IVec3, last: IVec3) -> impl Iterator<Item = IVec3> {
    (first.y..=last.y).flat_map(move |y| {
        (first.z..=last.z).flat_map(move |z| (first.x..=last.x).map(move |x| IVec3::new(x, y, z)))
    })
}

/// Parry's own, except for two chunks of blocks.
struct Dispatcher;

impl PersistentQueryDispatcher<ContactManifoldData, ContactData> for Dispatcher {
    fn contact_manifolds(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        prediction: f32,
        manifolds: &mut Vec<Manifold>,
        workspace: &mut Option<ContactManifoldsWorkspace>,
    ) -> Result<(), Unsupported> {
        // Parry keeps the way out for as long as nothing moves aside. Deep in
        // each other there may be a shorter one by now.
        for manifold in manifolds.iter_mut() {
            if manifold.points.iter().any(|point| point.dist < -DEEP) {
                manifold.mark_shapes_deformed();
            }
        }
        let own = workspace.as_ref().is_some_and(|w| w.0.is::<Memory>());
        if !own && g1.as_voxels().is_some() && g2.as_voxels().is_some() {
            let known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
            let edges = |shape| known.get(&place_of(shape)).cloned();
            if let (Some(first), Some(second)) = (edges(g1), edges(g2)) {
                manifolds.clear();
                *workspace = Some(ContactManifoldsWorkspace(Box::new(Memory {
                    edges: [first, second],
                    names: Vec::new(),
                })));
            }
        }
        if let Some(memory) = workspace.as_mut().and_then(|w| w.0.downcast_mut()) {
            touch(pos12, prediction, memory, manifolds);
            return Ok(());
        }
        DefaultQueryDispatcher.contact_manifolds(pos12, g1, g2, prediction, manifolds, workspace)
    }

    fn contact_manifold_convex_convex(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        normal_constraints1: Option<&dyn NormalConstraints>,
        normal_constraints2: Option<&dyn NormalConstraints>,
        prediction: f32,
        manifold: &mut Manifold,
    ) -> Result<(), Unsupported> {
        DefaultQueryDispatcher.contact_manifold_convex_convex(
            pos12,
            g1,
            g2,
            normal_constraints1,
            normal_constraints2,
            prediction,
            manifold,
        )
    }
}

impl QueryDispatcher for Dispatcher {
    fn intersection_test(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
    ) -> Result<ShapeIntersection, Unsupported> {
        DefaultQueryDispatcher.intersection_test(pos12, g1, g2)
    }

    fn distance(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
    ) -> Result<ShapeDistance, Unsupported> {
        DefaultQueryDispatcher.distance(pos12, g1, g2)
    }

    fn contact(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        prediction: f32,
    ) -> Result<Option<Contact>, Unsupported> {
        DefaultQueryDispatcher.contact(pos12, g1, g2, prediction)
    }

    fn closest_points(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        max_dist: f32,
    ) -> Result<ClosestPoints, Unsupported> {
        DefaultQueryDispatcher.closest_points(pos12, g1, g2, max_dist)
    }

    fn cast_shapes(
        &self,
        pos12: &Pose,
        local_vel12: Vec3,
        g1: &dyn Shape,
        g2: &dyn Shape,
        options: ShapeCastOptions,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        DefaultQueryDispatcher.cast_shapes(pos12, local_vel12, g1, g2, options)
    }

    fn cast_shapes_nonlinear(
        &self,
        motion1: &NonlinearRigidMotion,
        g1: &dyn Shape,
        motion2: &NonlinearRigidMotion,
        g2: &dyn Shape,
        start_time: f32,
        end_time: f32,
        stop_at_penetration: bool,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        DefaultQueryDispatcher.cast_shapes_nonlinear(
            motion1,
            g1,
            motion2,
            g2,
            start_time,
            end_time,
            stop_at_penetration,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_core::Rng;
    use quasar_math::Quat;
    use rapier3d::parry::shape::Voxels;

    /// A lump of blocks, for Parry and for this.
    fn lump(rng: &mut Rng, scale: Vec3) -> (SharedShape, Known) {
        let size = IVec3::from_array([(); 3].map(|()| rng.range_i32(1..EDGE + 1)));
        let holes = rng.range_i32(1..12);
        let mut full = [[[false; EDGE as usize]; EDGE as usize]; EDGE as usize];
        let mut blocks = Vec::new();
        for at in cells_in(IVec3::ZERO, size - 1) {
            if holes < 3 || rng.range_i32(0..holes) != 0 {
                full[at.x as usize][at.y as usize][at.z as usize] = true;
                blocks.push(at);
            }
        }
        if blocks.is_empty() {
            return lump(rng, scale);
        }
        let is_full = |at: IVec3| {
            let is_here = at.min_element() >= 0 && at.max_element() < EDGE;
            is_here && full[at.x as usize][at.y as usize][at.z as usize]
        };
        let sides = |at: IVec3| {
            let ways = [IVec3::X, IVec3::Y, IVec3::Z].into_iter();
            let ways = ways.flat_map(|way| [way, -way]).enumerate();
            ways.fold(0, |all, (i, way)| all | u8::from(is_full(at + way)) << i)
        };
        let edges = Edges::new(scale, blocks.iter().map(|at| (*at, sides(*at))));
        let shape = SharedShape::new(Voxels::new(scale, &blocks));
        let known = Known::new(&shape, edges);
        (shape, known)
    }

    #[test]
    fn blocks_touch_where_parry_says() {
        let mut rng = Rng::seed_from_u64(4);
        let (mut points, mut others) = (0, 0);
        for round in 0..600 {
            let mut number = |from: f32, to: f32| rng.range_f32(from..to);
            let scale = Vec3::splat(if round % 3 == 0 { 0.5 } else { 1.0 });
            let turn = match round % 4 {
                0 => Quat::IDENTITY,
                1 => Quat::from_rotation_y(number(-3.0, 3.0)),
                2 => Quat::from_rotation_x(number(-0.1, 0.1)),
                _ => Quat::from_scaled_axis(Vec3::from_array([(); 3].map(|()| number(-2.0, 2.0)))),
            };
            let at = Vec3::from_array([(); 3].map(|()| number(-14.0, 14.0)));
            let (one, _known1) = lump(&mut rng, scale);
            let (two, _known2) = lump(&mut rng, scale);
            let (mut own, mut own_memory) = (Vec::new(), None);
            let (mut other, mut other_memory) = (Vec::new(), None);
            // Moving on, so that what it remembers counts as well.
            for step in 0..3 {
                let pose = Pose::from_parts(at + Vec3::splat(step as f32 * 0.01), turn);
                Dispatcher
                    .contact_manifolds(&pose, &*one.0, &*two.0, 0.02, &mut own, &mut own_memory)
                    .unwrap();
                DefaultQueryDispatcher
                    .contact_manifolds(&pose, &*one.0, &*two.0, 0.02, &mut other, &mut other_memory)
                    .unwrap();
                let list = |all: &[Manifold]| {
                    let each = all.iter().flat_map(|m| {
                        let at = m.subshape_pos1().map_or(Vec3::ZERO, |p| p.translation);
                        m.points
                            .iter()
                            .map(move |p| (p.local_p1 + at, m.local_n1, p.dist))
                    });
                    // Parry also has some that are out of reach.
                    each.filter(|(.., dist)| *dist < 0.02).collect::<Vec<_>>()
                };
                let (own, other) = (list(&own), list(&other));
                points += own.len();
                for (these, those) in [(&own, &other), (&other, &own)] {
                    for (at, normal, dist) in these {
                        let is_same = those.iter().any(|(a, n, d)| {
                            a.distance(*at) < 2e-3
                                && n.distance(*normal) < 2e-3
                                && (d - dist).abs() < 2e-3
                        });
                        others += usize::from(!is_same);
                    }
                }
            }
        }
        // Where they are deep in each other there can be two ways out that are
        // almost as short.
        assert!(
            points > 4_000 && others * 15 < points,
            "{others} of {points}"
        );
    }
}
