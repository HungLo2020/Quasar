//! The simulation in 3D.
use quasar_physics::dim3::{
    JointDrive, JointMotor, ONE_WAY, PhysicsWorld, Pose, WalkLiquid, WalkState, Walker,
    move_bodies, rest_again, set_motor,
};
use quasar_physics::rapier3d as rapier;
use rapier::math::{AngVector, Rotation, Vector};

#[cfg(feature = "voxel")]
use super::blocks::Blocks;
#[cfg(feature = "terrain")]
use super::lands::Lands;
use super::near::{Mover, Style};
#[cfg(not(feature = "voxel"))]
use super::no_blocks::Blocks;
#[cfg(not(feature = "terrain"))]
use super::no_blocks::Blocks as Lands;
#[cfg(not(feature = "vehicles"))]
use super::no_blocks::Vehicles;
#[cfg(feature = "vehicles")]
use super::vehicles::Vehicles;

const DIM: usize = 3;

/// How ground feels: like a collider with nothing set.
fn style(groups: InteractionGroups, like: &Collider) -> Style {
    Style {
        friction: like.friction,
        friction_rule: CoefficientCombineRule::Min,
        bounce: like.bounce,
        bounce_rule: CoefficientCombineRule::Max,
        groups,
        types: ActiveCollisionTypes::all() - ActiveCollisionTypes::FIXED_FIXED,
    }
}

fn vector(v: Vec3) -> Vector {
    v
}

fn vec3(v: Vector) -> Vec3 {
    v
}

/// Degrees to radians.
fn turning(degrees: Vec3) -> AngVector {
    degrees * (std::f32::consts::PI / 180.0)
}

/// Radians to degrees.
fn turning_degrees(radians: AngVector) -> Vec3 {
    radians * (180.0 / std::f32::consts::PI)
}

fn torque(v: Vec3) -> AngVector {
    v
}

fn pose(place: Place) -> Pose {
    Pose::from_parts(place.at, rotation(place.turn))
}

fn place(pose: &Pose, _z: f32) -> Place {
    Place {
        at: pose.translation,
        turn: pose.rotation,
    }
}

fn locked(body: &Body) -> LockedAxes {
    let mut axes = LockedAxes::empty();
    axes.set(LockedAxes::TRANSLATION_LOCKED_X, body.lock_move[0]);
    axes.set(LockedAxes::TRANSLATION_LOCKED_Y, body.lock_move[1]);
    axes.set(LockedAxes::TRANSLATION_LOCKED_Z, body.lock_move[2]);
    axes.set(LockedAxes::ROTATION_LOCKED_X, body.lock_turn[0]);
    axes.set(LockedAxes::ROTATION_LOCKED_Y, body.lock_turn[1]);
    axes.set(LockedAxes::ROTATION_LOCKED_Z, body.lock_turn[2]);
    axes
}

/// A frame whose X points along `axis`.
fn along(axis: [f32; 3]) -> Rotation {
    let axis = Vec3::from_array(axis).try_normalize().unwrap_or(Vec3::Y);
    Quat::from_rotation_arc(Vec3::X, axis)
}

const BALL: JointAxesMask = JointAxesMask::LOCKED_SPHERICAL_AXES;

/// Sets how far a ball joint goes, in degrees: a cone, and around itself.
fn limit_ball(joint: &mut GenericJoint, swing: Option<f32>, twist: Option<f32>) {
    let around = JointAxesMask::ANG_Y | JointAxesMask::ANG_Z;
    joint.limit_axes.remove(around | JointAxesMask::ANG_X);
    joint.coupled_axes = JointAxesMask::empty();
    if let Some(swing) = swing {
        joint.coupled_axes = around;
        // The angle is never below 0, so only the second limit counts.
        let limits = [-1.0, swing.max(0.0).to_radians()];
        joint.set_limits(JointAxis::AngY, limits);
        joint.set_limits(JointAxis::AngZ, limits);
    }
    if let Some(twist) = twist {
        let most = twist.max(0.0).to_radians();
        joint.set_limits(JointAxis::AngX, [-most, most]);
    }
}

fn rotation(turn: Quat) -> Rotation {
    turn
}

fn cuboid(size: Vec3) -> SharedShape {
    SharedShape::cuboid(size.x / 2.0, size.y / 2.0, size.z / 2.0)
}

fn cylinder(radius: f32, height: f32) -> SharedShape {
    SharedShape::cylinder(height / 2.0, radius)
}

/// A model: every triangle, or what fits tightly around it.
fn model(hull: &Hull, scale: Vec3, exact: bool) -> Result<SharedShape, String> {
    let points = hull
        .points
        .iter()
        .map(|p| Vec3::from_array(*p) * scale)
        .collect::<Vec<_>>();
    if exact {
        SharedShape::trimesh_with_flags(
            points,
            hull.triangles.clone(),
            rapier::geometry::TriMeshFlags::FIX_INTERNAL_EDGES,
        )
        .map_err(|e| e.to_string())
    } else {
        SharedShape::convex_hull(&points).ok_or_else(|| "the model is flat".into())
    }
}

/// A tile of a map: Y goes down there and up here.
#[cfg(feature = "tilemap")]
fn tile(x: i32, y: i32) -> rapier::parry::math::IVector {
    rapier::parry::math::IVector::new(x, -1 - y, 0)
}

include!("simulation.rs");
