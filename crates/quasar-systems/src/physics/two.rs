//! The simulation in 2D: X and Y, turning around Z.
use quasar_physics::dim2::{
    JointDrive, JointMotor, ONE_WAY, PhysicsWorld, Pose, WalkLiquid, WalkState, Walker,
    move_bodies, rest_again, set_motor,
};
use quasar_physics::rapier2d as rapier;
use rapier::math::{AngVector, Rotation, Vector};

use super::no_blocks::{Blocks, Blocks as Lands, Mover, Style, Vehicles};

const DIM: usize = 2;

fn style(_: InteractionGroups, _: &Collider) -> Style {
    Style
}

fn vector(v: Vec3) -> Vector {
    v.truncate()
}

fn vec3(v: Vector) -> Vec3 {
    v.extend(0.0)
}

/// Degrees to radians.
fn turning(degrees: Vec3) -> AngVector {
    degrees.z.to_radians()
}

/// Radians to degrees.
fn turning_degrees(radians: AngVector) -> Vec3 {
    Vec3::new(0.0, 0.0, radians.to_degrees())
}

fn torque(v: Vec3) -> AngVector {
    v.z
}

fn pose(place: Place) -> Pose {
    Pose::from_parts(vector(place.at), rotation(place.turn))
}

/// The place of `pose`; `z` is kept from where it was.
fn place(pose: &Pose, z: f32) -> Place {
    Place {
        at: pose.translation.extend(z),
        turn: Quat::from_rotation_z(pose.rotation.angle()),
    }
}

fn locked(body: &Body) -> LockedAxes {
    let mut axes = LockedAxes::empty();
    axes.set(LockedAxes::TRANSLATION_LOCKED_X, body.lock_move[0]);
    axes.set(LockedAxes::TRANSLATION_LOCKED_Y, body.lock_move[1]);
    axes.set(LockedAxes::ROTATION_LOCKED_Z, body.lock_turn[2]);
    axes
}

/// A frame whose X points along `axis`.
fn along(axis: [f32; 3]) -> Rotation {
    Rotation::new(axis[1].atan2(axis[0]))
}

const BALL: JointAxesMask = JointAxesMask::LOCKED_REVOLUTE_AXES;

/// Sets how far a ball joint swings, in degrees. Nothing twists in 2D.
fn limit_ball(joint: &mut GenericJoint, swing: Option<f32>, _twist: Option<f32>) {
    joint.limit_axes.remove(JointAxesMask::ANG_X);
    if let Some(swing) = swing {
        let most = swing.max(0.0).to_radians();
        joint.set_limits(JointAxis::AngX, [-most, most]);
    }
}

fn rotation(turn: Quat) -> Rotation {
    let right = turn * Vec3::X;
    Rotation::new(right.y.atan2(right.x))
}

fn cuboid(size: Vec3) -> SharedShape {
    SharedShape::cuboid(size.x / 2.0, size.y / 2.0)
}

fn cylinder(radius: f32, height: f32) -> SharedShape {
    SharedShape::cuboid(radius, height / 2.0)
}

/// The outline of a model seen from the front.
fn model(hull: &Hull, scale: Vec3, _exact: bool) -> Result<SharedShape, String> {
    let points: Vec<Vector> = hull
        .points
        .iter()
        .map(|p| vector(Vec3::from_array(*p) * scale))
        .collect();
    SharedShape::convex_hull(&points).ok_or_else(|| "the model has no area".into())
}

/// A tile of a map: Y goes down there and up here.
#[cfg(feature = "tilemap")]
fn tile(x: i32, y: i32) -> rapier::parry::math::IVector {
    rapier::parry::math::IVector::new(x, -1 - y)
}

include!("simulation.rs");
