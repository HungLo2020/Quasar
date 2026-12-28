// Exact movement on boxes, shared by `dim2` and `dim3` like
// `world.rs`.

use super::rapier;
use rapier::math::{DIM, Pose, Real, Vector};
use rapier::parry::query::{
    ClosestPoints, Contact, DefaultQueryDispatcher, NonlinearRigidMotion, QueryDispatcher,
    ShapeCastHit, ShapeCastOptions, ShapeCastStatus, ShapeDistance, ShapeIntersection, Unsupported,
};
use rapier::parry::shape::{Cuboid, Shape as AnyShape};

/// Answers like Rapier does, but looks only at the part of a large box that a
/// moving shape can reach. The numbers of a floor of a thousand units are too
/// rough to say where on it something lands, which then sinks in.
///
/// What lands on the side of a box, and not on an edge, is worked out from the
/// plane of that side. The search that Parry does instead misses the box now
/// and then, finds it too far down, or stumbles over a floor it goes along.
pub(super) struct Nearby;

impl Nearby {
    /// The part of `floor` that matters, and where its middle is.
    fn part(
        floor: &Cuboid,
        pos12: &Pose,
        way: Vector,
        other: &dyn AnyShape,
        distance: Real,
    ) -> Option<(Cuboid, Vector)> {
        let around = other.compute_aabb(pos12);
        let size = around.half_extents().length().max(1e-3);
        let half = floor.half_extents;
        if half.max_element() < size * 50.0 {
            return None;
        }
        let end = (way * distance.min(1e6)).clamp(half * -2.0, half * 2.0);
        let room = Vector::splat(size * 8.0);
        let low = around.mins.min(around.mins + end) - room;
        let high = around.maxs.max(around.maxs + end) + room;
        // Something of it is left, however far away the other one is.
        let low = low.clamp(-half, half - room.min(half));
        let high = high.clamp(-half + room.min(half), half);
        let (middle, half) = ((low + high) * 0.5, (high - low) * 0.5);
        (half.is_finite() && half.min_element() > 0.0).then(|| (Cuboid::new(half), middle))
    }

    /// Where `other` lands on one side of `floor`, or `Some(None)` if it goes
    /// along one or away from it. None if it can reach an edge or is inside.
    fn on_side(
        floor: &Cuboid,
        pos12: &Pose,
        way: Vector,
        other: &dyn AnyShape,
        options: &ShapeCastOptions,
    ) -> Option<Option<ShapeCastHit>> {
        let other = other.as_support_map()?;
        let gap = options.target_distance;
        let sides = (0..DIM).flat_map(|axis| [(axis, 1.0), (axis, -1.0)]);
        sides.into_iter().find_map(|(axis, sign)| {
            let half = floor.half_extents;
            let mut normal = Vector::ZERO;
            normal[axis] = sign;
            let normal2 = pos12.rotation.inverse() * -normal;
            let point = other.local_support_point(normal2);
            let from = *pos12 * point;
            let above = from.dot(normal) - half[axis];
            let speed = -way.dot(normal);
            if speed <= 0.0 {
                // What rests there is a hair closer than the gap at times.
                let near = if options.stop_at_penetration { 1.0 } else { 0.9 };
                return (above > 0.0 && above >= gap * near).then_some(None);
            }
            let time = (above - gap).max(0.0) / speed;
            let mut to = from + way * time;
            let over = (0..DIM).all(|i| i == axis || to[i].abs() <= half[i]);
            if above < 0.0 || time > options.max_time_of_impact || !over {
                return None;
            }
            to[axis] = sign * half[axis];
            Some(Some(ShapeCastHit {
                time_of_impact: time,
                witness1: to,
                witness2: point,
                normal1: normal,
                normal2,
                status: match above < gap {
                    true => ShapeCastStatus::PenetratingOrWithinTargetDist,
                    false => ShapeCastStatus::Converged,
                },
                subshape1: 0,
                subshape2: 0,
            }))
        })
    }
}

impl QueryDispatcher for Nearby {
    fn intersection_test(
        &self,
        pos12: &Pose,
        g1: &dyn AnyShape,
        g2: &dyn AnyShape,
    ) -> Result<ShapeIntersection, Unsupported> {
        DefaultQueryDispatcher.intersection_test(pos12, g1, g2)
    }

    fn distance(
        &self,
        pos12: &Pose,
        g1: &dyn AnyShape,
        g2: &dyn AnyShape,
    ) -> Result<ShapeDistance, Unsupported> {
        DefaultQueryDispatcher.distance(pos12, g1, g2)
    }

    fn contact(
        &self,
        pos12: &Pose,
        g1: &dyn AnyShape,
        g2: &dyn AnyShape,
        prediction: Real,
    ) -> Result<Option<Contact>, Unsupported> {
        // Rapier asks this about a character and a floor, in this order.
        let from2 = pos12.inverse();
        let part = g2
            .as_cuboid()
            .and_then(|floor| Self::part(floor, &from2, Vector::ZERO, g1, 0.0));
        let Some((part, middle)) = part else {
            return DefaultQueryDispatcher.contact(pos12, g1, g2, prediction);
        };
        let near = *pos12 * Pose::from_translation(middle);
        let contact = DefaultQueryDispatcher.contact(&near, g1, &part, prediction)?;
        Ok(contact.map(|mut contact| {
            contact.point2 += middle;
            contact
        }))
    }

    fn closest_points(
        &self,
        pos12: &Pose,
        g1: &dyn AnyShape,
        g2: &dyn AnyShape,
        max_dist: Real,
    ) -> Result<ClosestPoints, Unsupported> {
        DefaultQueryDispatcher.closest_points(pos12, g1, g2, max_dist)
    }

    fn cast_shapes(
        &self,
        pos12: &Pose,
        way: Vector,
        g1: &dyn AnyShape,
        g2: &dyn AnyShape,
        options: ShapeCastOptions,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        let reach = options.max_time_of_impact;
        let floor = g1.as_cuboid();
        if let Some(hit) = floor.and_then(|f| Self::on_side(f, pos12, way, g2, &options)) {
            return Ok(hit);
        }
        let part = floor.and_then(|floor| Self::part(floor, pos12, way, g2, reach));
        let Some((part, middle)) = part else {
            return DefaultQueryDispatcher.cast_shapes(pos12, way, g1, g2, options);
        };
        let mut near = *pos12;
        near.translation -= middle;
        let hit = DefaultQueryDispatcher.cast_shapes(&near, way, &part, g2, options)?;
        Ok(hit.map(|mut hit| {
            hit.witness1 += middle;
            hit
        }))
    }

    fn cast_shapes_nonlinear(
        &self,
        motion1: &NonlinearRigidMotion,
        g1: &dyn AnyShape,
        motion2: &NonlinearRigidMotion,
        g2: &dyn AnyShape,
        start_time: Real,
        end_time: Real,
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
