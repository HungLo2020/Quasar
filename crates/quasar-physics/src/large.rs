// Exact movement on very large boxes, shared by `dim2` and `dim3` like
// `world.rs`.

use super::rapier;
use rapier::math::{Pose, Real, Vector};
use rapier::parry::query::{
    ClosestPoints, Contact, DefaultQueryDispatcher, NonlinearRigidMotion, QueryDispatcher,
    ShapeCastHit, ShapeCastOptions, ShapeDistance, ShapeIntersection, Unsupported,
};
use rapier::parry::shape::{Cuboid, Shape as AnyShape};

/// Answers like Rapier does, but looks only at the part of a large box that a
/// moving shape can reach. The numbers of a floor of a thousand units are too
/// rough to say where on it something lands, which then sinks in.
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
        let part = g1
            .as_cuboid()
            .and_then(|floor| Self::part(floor, pos12, way, g2, reach));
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
