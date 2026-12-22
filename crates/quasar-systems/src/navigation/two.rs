//! What stands in the way in 2D, seen from above.
use quasar_physics::dim2::{PhysicsWorld, Pose};
use quasar_physics::rapier2d as rapier;
use rapier::math::Vector;
use rapier::parry::bounding_volume::Aabb;
use rapier::parry::query::intersection_test;
use rapier::parry::shape::Ball;

#[cfg(feature = "tilemap")]
const FLAT: bool = true;

include!("ground.rs");

fn area(aabb: &Aabb) -> [[f32; 2]; 2] {
    [aabb.mins.to_array(), aabb.maxs.to_array()]
}

fn still(a: &Pose, b: &Pose) -> bool {
    let room = 1e-3 * a.translation.abs().max_element().max(1.0);
    a.translation.abs_diff_eq(b.translation, room)
        && (a.rotation.angle() - b.rotation.angle()).abs() < 1e-3
}

impl Ground for Parts {
    fn tile(&self, fit: &Fit, cell: f32, at: (i32, i32)) -> Tile {
        let (least, most) = super::map::bounds(at, cell, fit.radius);
        let near: Vec<&Part> = self.in_area(fit, least, most).collect();
        let ball = Ball::new(fit.radius * super::map::SLACK);
        Tile::new(at, cell, |at, floors| {
            let pose = Pose::from_translation(Vector::from_array(at));
            let least = at.map(|v| v - fit.radius);
            let most = at.map(|v| v + fit.radius);
            let blocked = near.iter().any(|p| {
                p.touches(least, most)
                    && intersection_test(&p.pose, &*p.shape, &pose, &ball)
                        .is_ok_and(|i| i.intersecting)
            });
            if !blocked {
                floors.push(0.0);
            }
        })
    }
}
