//! Fast grids of blocks, which would go through things between two steps.
//!
//! Rapier sweeps fast bodies of other shapes, but never moves voxels along
//! their way, and doesn't sweep two fast bodies against each other. This does
//! both after each step, along the way that things really went.
use super::touch::boxes_of;
use quasar_math::Vec3;
use rapier3d::dynamics::{RigidBody, RigidBodyHandle};
use rapier3d::geometry::{Collider, ColliderHandle, SharedShape};
use rapier3d::math::Pose;
use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::parry::query::details::NonlinearRigidMotion;
use rapier3d::parry::query::sweep_toi::{
    Sweep, SweepCompositeFastShape, SweepToiStatus, ToiProxy, sweep_time_of_impact,
    sweep_time_of_impact_composite,
};
use rapier3d::parry::query::{DefaultQueryDispatcher, QueryDispatcher};
use rapier3d::parry::shape::{Cuboid, Shape, TypedShape};
use rapier3d::pipeline::{
    ActiveHooks, EventHandler, PairFilterContext, PhysicsHooks, PhysicsWorld, QueryFilter,
};
use std::collections::HashMap;
use std::sync::Arc;

/// How close counts as touching, in units.
const SLOP: f32 = 0.005;
/// How deep two blocks have to get into each other before it matters, as a
/// part of how thick each of them is. What slides over a floor sinks into it
/// a little, and must not be caught by the next block of it.
const DEEP: f32 = 0.25;
/// How deep they are where they are stopped: enough to touch in the next step.
const TOUCHING: f32 = 0.02;
/// The most pieces that are looked at for one body in a step. Only something
/// stuck deep inside the ground has that many.
const MOST: u32 = 20_000;

/// Steps a Rapier world that you made yourself, like the worlds in
/// [`dim3`](crate::dim3) do: bodies made of a [`VoxelGrid`] with
/// [`enable_ccd`] go through nothing, however fast they are.
///
/// ```
/// use quasar_physics::rapier3d::prelude::*;
///
/// let mut world = PhysicsWorld::default();
/// quasar_physics::voxel3::step(&mut world, &(), &());
/// ```
///
/// [`VoxelGrid`]: super::VoxelGrid
/// [`enable_ccd`]: rapier3d::dynamics::RigidBody::enable_ccd
pub fn step(world: &mut PhysicsWorld, hooks: &dyn PhysicsHooks, events: &dyn EventHandler) {
    let before = before(world);
    world.step_with_events(hooks, events);
    if !before.is_empty() {
        after(world, before, hooks);
    }
}

fn moves(body: &RigidBody) -> bool {
    body.is_enabled() && !body.is_fixed() && !body.is_sleeping()
}

/// Whether it is a grid that may not go through anything.
fn is_fast_grid(world: &PhysicsWorld, body: &RigidBody) -> bool {
    let is_blocks = |c: &ColliderHandle| {
        let collider = world.colliders.get(*c);
        collider.is_some_and(|c| {
            matches!(
                c.shape().as_typed_shape(),
                TypedShape::Voxels(_) | TypedShape::Compound(_)
            )
        })
    };
    body.is_ccd_enabled() && body.is_dynamic() && body.colliders().iter().any(is_blocks)
}

/// Where everything is that moves, if some of it is a fast grid.
fn before(world: &PhysicsWorld) -> Vec<(RigidBodyHandle, Pose)> {
    let mut all = world.bodies.iter().filter(|(_, body)| moves(body));
    if world.integration_parameters.max_ccd_substeps == 0
        || !all.any(|(_, body)| is_fast_grid(world, body))
    {
        return Vec::new();
    }
    let all = world.bodies.iter().filter(|(_, body)| moves(body));
    all.map(|(handle, body)| (handle, *body.position()))
        .collect()
}

/// The way of a body in the last step.
struct Way {
    handle: RigidBodyHandle,
    sweep: Sweep,
    /// It stops there, from 0 to 1.
    until: f32,
    /// What is tied together by joints has the same.
    group: usize,
    /// The boxes that its colliders went through, and one around them all.
    colliders: Vec<(ColliderHandle, Aabb)>,
    around: Aabb,
}

impl Way {
    fn at(&self, time: f32) -> Pose {
        self.sweep.transform_at(time.min(self.until))
    }

    /// The most that any part of it moved.
    fn length(&self, world: &PhysicsWorld) -> f32 {
        let turned = self.sweep.q1.angle_between(self.sweep.q2);
        let mut far = 0.0f32;
        if turned > 0.0
            && let Some(body) = world.bodies.get(self.handle)
        {
            let own = body.colliders().iter();
            for collider in own.filter_map(|h| world.colliders.get(*h)) {
                let around = collider.compute_aabb().bounding_sphere();
                far = far.max(around.center.distance(self.sweep.c2) + around.radius);
            }
        }
        self.sweep.c1.distance(self.sweep.c2) + turned * far
    }
}

/// How thin the thinnest part of a collider is.
fn thickness(collider: &Collider) -> f32 {
    match collider.shape().as_typed_shape() {
        TypedShape::Voxels(voxels) => voxels.voxel_size().min_element(),
        // Half the size, for all it can be made of.
        TypedShape::Compound(all) => all.ccd_thickness() * 2.0,
        _ => f32::INFINITY,
    }
}

/// The box around everything that a shape goes through.
fn swept(shape: &dyn Shape, at: [Pose; 3]) -> Aabb {
    let [start, half, end] = at.map(|pose| shape.compute_aabb(&pose));
    start.merged(&half).merged(&end).loosened(SLOP)
}

fn after(world: &mut PhysicsWorld, before: Vec<(RigidBodyHandle, Pose)>, hooks: &dyn PhysicsHooks) {
    let mut fast = Vec::new();
    let mut ways: Vec<Way> = Vec::with_capacity(before.len());
    let ways_of = before.into_iter().filter_map(|(handle, start)| {
        let body = world.bodies.get(handle)?;
        let middle = body.mass_properties().local_mprops.local_com;
        Some((body, start, handle, middle))
    });
    for (body, start, handle, middle) in ways_of {
        let group = ways.len();
        let way = Way {
            handle,
            sweep: Sweep::from_poses(&start, body.position(), middle),
            until: 1.0,
            group,
            colliders: Vec::new(),
            around: Aabb::new_invalid(),
        };
        if is_fast_grid(world, body) {
            let length = way.length(world);
            let own = body.colliders().iter();
            let own = own.filter_map(|h| Some(thickness(world.colliders.get(*h)?)));
            // Slower ones still touch from the right side in the next step.
            if length > 0.01 && length > DEEP * own.fold(f32::INFINITY, f32::min) {
                fast.push(group);
            }
        }
        ways.push(way);
    }
    if fast.is_empty() {
        return;
    }
    let places: HashMap<RigidBodyHandle, usize> = ways
        .iter()
        .enumerate()
        .map(|(i, way)| (way.handle, i))
        .collect();
    for (_, joint) in world.impulse_joints.iter() {
        let ends = [joint.body1(), joint.body2()].map(|b| places.get(&b));
        let [Some(a), Some(b)] = ends else { continue };
        let is_dynamic = |i: usize| {
            world
                .bodies
                .get(ways[i].handle)
                .is_some_and(|b| b.is_dynamic())
        };
        let (from, to) = (ways[*a].group, ways[*b].group);
        if from != to && is_dynamic(*a) && is_dynamic(*b) {
            for way in ways.iter_mut().filter(|way| way.group == from) {
                way.group = to;
            }
        }
    }
    for way in &mut ways {
        let own = world
            .bodies
            .get(way.handle)
            .map_or(&[][..], |b| b.colliders());
        let at = [0.0, 0.5, 1.0].map(|time| way.at(time));
        for handle in own {
            let Some(collider) = world.colliders.get(*handle).filter(|c| is_solid(c)) else {
                continue;
            };
            let from = collider.position_wrt_parent().copied().unwrap_or_default();
            let around = swept(collider.shape(), at.map(|pose| pose * from));
            way.around.merge(&around);
            way.colliders.push((*handle, around));
        }
    }

    // What stops one thing can put it in the way of another.
    for round in 0..4 {
        let search = Search {
            world,
            hooks,
            ways: &ways,
            places: &places,
            fast: &fast,
            is_first: round == 0,
        };
        let stops: Vec<_> = fast.iter().filter_map(|i| search.first(*i)).collect();
        if stops.is_empty() {
            break;
        }
        for (time, groups) in stops {
            for way in ways
                .iter_mut()
                .filter(|way| groups.contains(&Some(way.group)))
            {
                way.until = way.until.min(time);
            }
        }
    }
    let mut has_stopped = false;
    for way in ways.iter().filter(|way| way.until < 1.0) {
        if let Some(body) = world.bodies.get_mut(way.handle).filter(|b| b.is_dynamic()) {
            // It keeps its speed, and the next step finds what it touches.
            body.set_position(way.at(1.0), false);
            has_stopped = true;
        }
    }
    if has_stopped {
        let bodies = &world.bodies;
        bodies.propagate_modified_body_positions_to_colliders(&mut world.colliders);
    }
}

fn is_solid(collider: &Collider) -> bool {
    let one_way = collider.active_hooks().contains(crate::dim3::ONE_WAY);
    collider.is_enabled() && !collider.is_sensor() && !one_way
}

struct Search<'a> {
    world: &'a PhysicsWorld,
    hooks: &'a dyn PhysicsHooks,
    ways: &'a [Way],
    places: &'a HashMap<RigidBodyHandle, usize>,
    fast: &'a [usize],
    /// Later only what goes on after something else stopped is new.
    is_first: bool,
}

/// A stretch of time in which two things each move evenly.
struct Stretch {
    from: f32,
    to: f32,
    /// Where each is at its start and at its end.
    own: [Pose; 2],
    other: [Pose; 2],
}

/// Something that could be in the way.
struct Target<'a> {
    collider: &'a Collider,
    boxes: Option<Arc<[Aabb]>>,
}

/// A box of a grid, by its middle and half its size.
#[derive(Clone, Copy)]
pub(super) struct Piece {
    middle: Vec3,
    pub half: Vec3,
    turn: Pose,
}

impl Piece {
    pub fn pose(&self) -> Pose {
        self.turn * Pose::from_translation(self.middle)
    }

    /// Two halves, unless it is as small as a block.
    fn split(self, block: f32) -> Option<[Self; 2]> {
        let axis = self.half.max_position();
        (self.half[axis] > block * 0.75).then(|| {
            let mut aside = Vec3::ZERO;
            aside[axis] = self.half[axis] / 2.0;
            let half = self.half - aside;
            [-1.0, 1.0].map(|side| Self {
                middle: self.middle + aside * side,
                half,
                ..self
            })
        })
    }
}

/// What happens to a piece in a stretch.
enum Hit {
    Missed,
    /// It is in the other one from the start.
    Inside,
    At(f32),
}

impl Search<'_> {
    /// When a fast grid first gets into something, and who stops then.
    fn first(&self, own: usize) -> Option<(f32, [Option<usize>; 2])> {
        let way = &self.ways[own];
        let mut best = (way.until, None);
        let mut found = false;
        let mut left = MOST;
        // What is near any of it.
        let mut near = Vec::new();
        for (i, other) in self.ways.iter().enumerate() {
            let is_new = match self.is_first {
                // The other one looks for it.
                true => i > own || self.fast.binary_search(&i).is_err(),
                false => other.until < way.until,
            };
            if is_new && other.group != way.group && other.around.intersects(&way.around) {
                let all = other.colliders.iter();
                let all = all.filter(|(_, a)| a.intersects(&way.around));
                near.extend(all.map(|(handle, around)| (*handle, *around, Some(i))));
            }
        }
        if self.is_first {
            let still = self.world.broad_phase.as_query_pipeline(
                self.world.narrow_phase.query_dispatcher(),
                &self.world.bodies,
                &self.world.colliders,
                QueryFilter::default().exclude_sensors(),
            );
            for (handle, other) in still.intersect_aabb_conservative(way.around) {
                let moves = other.parent().is_some_and(|b| self.places.contains_key(&b));
                if !moves && is_solid(other) {
                    near.push((handle, other.compute_aabb().loosened(SLOP), None));
                }
            }
        }
        if near.is_empty() {
            return None;
        }
        for (handle, around) in &way.colliders {
            let Some(collider) = self.world.colliders.get(*handle) else {
                continue;
            };
            let targets = near.iter().filter(|(_, a, _)| a.intersects(around));
            let targets = targets.map(|(other, _, i)| (*other, *i));
            let targets: Vec<_> = targets.filter(|(t, _)| self.meet(*handle, *t)).collect();
            if targets.is_empty() {
                continue;
            }
            let pieces = pieces_of(collider);
            for (target, other) in targets {
                let Some(target) = self.world.colliders.get(target) else {
                    continue;
                };
                let time = self.reach(way, collider, &pieces, target, other, best.0, &mut left);
                if let Some(time) = time {
                    best = (time, other.map(|i| self.ways[i].group));
                    found = true;
                }
            }
        }
        found.then_some((best.0, [Some(way.group), best.1]))
    }

    /// Whether two colliders bump into each other at all.
    fn meet(&self, one: ColliderHandle, two: ColliderHandle) -> bool {
        let all = &self.world.colliders;
        let (Some(a), Some(b)) = (all.get(one), all.get(two)) else {
            return false;
        };
        let hooks =
            (a.active_hooks() | b.active_hooks()).contains(ActiveHooks::FILTER_CONTACT_PAIRS);
        a.collision_groups().test(b.collision_groups())
            && a.solver_groups().test(b.solver_groups())
            && (!hooks || {
                let pair = PairFilterContext {
                    bodies: &self.world.bodies,
                    colliders: all,
                    collider1: one,
                    collider2: two,
                    rigid_body1: a.parent(),
                    rigid_body2: b.parent(),
                };
                self.hooks.filter_contact_pair(&pair).is_some()
            })
    }

    /// When some pieces of a collider first get into another one, if that is
    /// before `limit`.
    #[allow(clippy::too_many_arguments)]
    fn reach(
        &self,
        way: &Way,
        collider: &Collider,
        pieces: &[Piece],
        target: &Collider,
        other: Option<usize>,
        limit: f32,
        left: &mut u32,
    ) -> Option<f32> {
        let from = collider.position_wrt_parent().copied().unwrap_or_default();
        let other = other.map(|i| &self.ways[i]);
        let place = |time: f32| match other {
            Some(other) => {
                other.at(time) * target.position_wrt_parent().copied().unwrap_or_default()
            }
            None => *target.position(),
        };
        let to = Target {
            collider: target,
            boxes: boxes_of(target.shape()),
        };
        let block = thickness(collider);
        // One of the two may have stopped before.
        let turn = other.map_or(1.0, |o| o.until.min(way.until)).min(limit);
        let mut best = None;
        for (start, end) in [(0.0, turn), (turn, limit)] {
            if end <= start || best.is_some() || start == 0.0 && !self.is_first {
                continue;
            }
            let stretch = Stretch {
                from: start,
                to: end,
                own: [start, end].map(|time| way.at(time) * from),
                other: [start, end].map(place),
            };
            let middle = from.inverse() * way.sweep.local_center;
            let mut limit = 1.0;
            let mut list = pieces.to_vec();
            while let Some(piece) = list.pop() {
                if *left == 0 {
                    break;
                }
                let (time, inside) = stretch.cast(&piece, middle, &to, limit, left);
                if let Some(time) = time {
                    limit = time;
                    best = Some(stretch.from + (stretch.to - stretch.from) * time);
                }
                if inside {
                    // The rest of it can still get into something.
                    list.extend(piece.split(block).into_iter().flatten());
                }
            }
        }
        best
    }
}

/// The box around a collider, without the room that Parry leaves around
/// voxels.
pub fn bounds(collider: &Collider) -> Aabb {
    let turned = |piece: Piece| {
        let pose = *collider.position() * piece.pose();
        Cuboid::new(piece.half).compute_aabb(&pose)
    };
    let all = pieces_of(collider).into_iter().map(turned);
    let all = all.reduce(|a, b| a.merged(&b));
    all.unwrap_or_else(|| collider.compute_aabb())
}

/// The boxes that a collider is made of.
pub(super) fn pieces_of(collider: &Collider) -> Vec<Piece> {
    let piece = |turn: Pose, around: &Aabb| Piece {
        middle: around.center(),
        half: around.half_extents(),
        turn,
    };
    if let Some(boxes) = boxes_of(collider.shape()) {
        return boxes.iter().map(|b| piece(Pose::IDENTITY, b)).collect();
    }
    let part = |(pose, shape): &(Pose, SharedShape)| piece(*pose, &shape.compute_local_aabb());
    match collider.shape().as_typed_shape() {
        TypedShape::Compound(all) => all.shapes().iter().map(part).collect(),
        // Voxels that aren't of a grid.
        TypedShape::Voxels(_) => Vec::new(),
        _ => vec![piece(
            Pose::IDENTITY,
            &collider.shape().compute_local_aabb(),
        )],
    }
}

/// How far into something its surface counts from.
fn margin(half: Vec3, part: f32) -> f32 {
    let thin = half.min_element() * 2.0;
    (thin * part + SLOP).min(thin * 0.45)
}

fn corners(half: Vec3) -> ToiProxy<'static> {
    let sides = std::array::from_fn(|i| {
        let side = |axis: usize| if i >> axis & 1 == 1 { 1.0 } else { -1.0 };
        half * Vec3::new(side(0), side(1), side(2))
    });
    ToiProxy::from_array::<8>(sides, 0.0)
}

impl Stretch {
    /// When a piece gets into something, and whether it is in it already.
    fn cast(
        &self,
        piece: &Piece,
        middle: Vec3,
        to: &Target,
        limit: f32,
        left: &mut u32,
    ) -> (Option<f32>, bool) {
        let own = self.own.map(|pose| pose * piece.pose());
        let center = piece.pose().inverse() * middle;
        let sweep = Sweep::from_poses(&own[0], &own[1], center);
        // Where it goes, as the other one sees it.
        let other = Sweep::from_poses(&self.other[0], &self.other[1], Vec3::ZERO);
        let seen = [0.0, 0.5, 1.0].map(|t| other.transform_at(t).inverse() * sweep.transform_at(t));
        let around = swept(&Cuboid::new(piece.half), seen);
        let (mut best, mut inside) = (None, false);
        let mut limit = limit;
        let mut check = |pose: Pose, half: Option<Vec3>, shape: &dyn Shape| {
            *left = left.saturating_sub(1);
            let there = self.other.map(|p| p * pose);
            let time = |part: f32, limit: f32| {
                let own = piece.half - margin(piece.half, part);
                let smaller = half.map(|half| Cuboid::new(half - margin(half, part)));
                let shape = smaller.as_ref().map_or(shape, |s| s as &dyn Shape);
                meeting(own, &sweep, shape, there, limit)
            };
            match time(DEEP, limit) {
                Hit::At(late) => {
                    let early = match time(TOUCHING, late) {
                        Hit::At(early) => early,
                        _ => late,
                    };
                    limit = early;
                    best = Some(early);
                }
                Hit::Inside => inside = true,
                Hit::Missed => {}
            }
        };
        if let Some(boxes) = &to.boxes {
            for one in boxes.iter().filter(|one| one.intersects(&around)) {
                let half = one.half_extents();
                check(
                    Pose::from_translation(one.center()),
                    Some(half),
                    &Cuboid::new(half),
                );
            }
        } else if let TypedShape::Compound(all) = to.collider.shape().as_typed_shape() {
            for (pose, shape) in all.shapes() {
                if shape.compute_aabb(pose).intersects(&around) {
                    check(*pose, shape.as_cuboid().map(|c| c.half_extents), &**shape);
                }
            }
        } else {
            let shape = to.collider.shape();
            check(
                Pose::IDENTITY,
                shape.as_cuboid().map(|c| c.half_extents),
                shape,
            );
        }
        (best, inside)
    }
}

/// When a moving box gets to a shape that goes from one place to another, as
/// a part of that time.
fn meeting(half: Vec3, sweep: &Sweep, shape: &dyn Shape, there: [Pose; 2], limit: f32) -> Hit {
    let own = corners(half);
    let found = |status, time: f32| match status {
        SweepToiStatus::Separated => Hit::Missed,
        _ if time <= 0.0 => Hit::Inside,
        _ => Hit::At(time),
    };
    if let Some(proxy) = ToiProxy::from_shape(shape) {
        let other = Sweep::from_poses(&there[0], &there[1], Vec3::ZERO);
        let out = sweep_time_of_impact(&proxy, &other, &own, sweep, limit, SLOP);
        return found(out.status, out.fraction);
    }
    // The others are asked as if they stood still.
    let seen = Sweep::from_poses(
        &(there[0].inverse() * sweep.transform_at(0.0)),
        &(there[1].inverse() * sweep.transform_at(1.0)),
        sweep.local_center,
    );
    let one_sided = matches!(shape.as_typed_shape(), TypedShape::HeightField(_));
    let fast = SweepCompositeFastShape {
        proxy: &own,
        sweep: &seen,
        local_centroid: Vec3::ZERO,
        min_extent: half.min_element(),
    };
    if let Some(out) =
        sweep_time_of_impact_composite(shape, &Pose::IDENTITY, fast, one_sided, false, limit, SLOP)
    {
        return found(out.status, out.fraction);
    }
    // Cylinders, cones and planes.
    let motion = NonlinearRigidMotion::new(
        seen.transform_at(0.0),
        seen.local_center,
        seen.c2 - seen.c1,
        (seen.q2 * seen.q1.inverse()).to_scaled_axis(),
    );
    let still = NonlinearRigidMotion::constant_position(Pose::IDENTITY);
    let own = Cuboid::new(half);
    let hit = DefaultQueryDispatcher
        .cast_shapes_nonlinear(&motion, &own, &still, shape, 0.0, limit, false);
    match hit {
        Ok(Some(hit)) => found(SweepToiStatus::Hit, hit.time_of_impact),
        _ => Hit::Missed,
    }
}
