//! Three-dimensional collision and rigid-body integration backed by `rapier3d`.
//!
//! Advanced Rapier APIs remain available through [`Deref`] on the wrappers,
//! through `PhysicsWorld::raw`/`PhysicsWorld::raw_mut` and through the
//! re-exported [`crate::rapier3d`] crate.
//!
//! ```
//! use quasar_physics::dim3::CollisionWorld;
//! use quasar_physics::rapier3d::prelude::*;
//!
//! let mut world = CollisionWorld::new();
//! world.add_collider(ColliderBuilder::cuboid(10.0, 0.5, 10.0));
//! world.update();
//! assert!(world.raycast([0.0, 5.0, 0.0], [0.0, -1.0, 0.0], 20.0, true).is_some());
//! ```

use rapier3d as rapier;
use rapier3d::math::Vector;

/// Number of dimensions of this module's worlds.
const DIM: usize = 3;

/// Configuration alias for three dimensions.
pub type WorldConfig3 = WorldConfig<3>;

fn vector(value: [f32; DIM]) -> Vector {
    Vector::new(value[0], value[1], value[2])
}

fn array(value: Vector) -> [f32; DIM] {
    [value.x, value.y, value.z]
}

fn narrow_phase() -> rapier::geometry::NarrowPhase {
    #[cfg(feature = "voxel")]
    return crate::voxel3::narrow_phase();
    #[cfg(not(feature = "voxel"))]
    rapier::geometry::NarrowPhase::new()
}

#[cfg(feature = "dynamics")]
fn run(
    world: &mut RapierWorld,
    hooks: &dyn PhysicsHooks,
    events: &dyn rapier::pipeline::EventHandler,
) {
    #[cfg(feature = "voxel")]
    crate::voxel3::step(world, hooks, events);
    #[cfg(not(feature = "voxel"))]
    world.step_with_events(hooks, events);
}

include!("world.rs");

/// Something that moves over ground whose colliders are only made near it.
#[derive(Clone, Copy, Debug)]
pub struct Mover<K> {
    pub id: K,
    /// The body itself, if the blocks it is made of should be looked at where
    /// the box around it isn't exact enough.
    pub body: Option<rapier::dynamics::RigidBodyHandle>,
    /// The box around it counts as well, because not all of it is colliders,
    /// such as wheels.
    pub is_box: bool,
    /// Where it travels in the next step. If that leads into ground that isn't
    /// loaded, it waits and keeps its speed. With zero it bumps into the edge
    /// of that ground.
    pub way: Vector,
    pub center: Vector,
    /// The box around it, where it is now.
    pub min: Vector,
    pub max: Vector,
    /// How far it may get on each axis before the ground is asked again.
    pub reach: Vector,
    /// It rests. Its size may be missing then, where it is known already.
    pub asleep: bool,
}

/// How far a rotation turns around `up`, in radians.
#[cfg(feature = "dynamics")]
fn turned(by: rapier::math::Rotation, up: Vector) -> f32 {
    let half = Vector::new(by.x, by.y, by.z).dot(up).atan2(by.w);
    // The short way round.
    quasar_math::wrap_angle(half * 2.0)
}

/// How far a rotation turns around an axis of a joint, in radians.
#[cfg(feature = "dynamics")]
fn angle(by: rapier::math::Rotation, axis: rapier::dynamics::JointAxis) -> f32 {
    use rapier::dynamics::JointAxis;
    let axis = match axis {
        JointAxis::AngY => Vector::Y,
        JointAxis::AngZ => Vector::Z,
        _ => Vector::X,
    };
    turned(by, axis)
}

#[cfg(feature = "dynamics")]
mod large {
    include!("large.rs");
}
#[cfg(feature = "dynamics")]
mod walk {
    include!("walk.rs");
}
#[cfg(feature = "dynamics")]
pub use walk::{WalkLiquid, WalkState, Walked, Walker};
#[cfg(feature = "dynamics")]
mod motor {
    include!("motor.rs");
}
#[cfg(feature = "dynamics")]
pub use motor::{JointDrive, JointMotor, set_motor};

pub use crate::shapes3::{Bounds3, PlacedShape3, PrimitiveFit3, RigidPose3, Shape3, ShapeError3};
#[cfg(feature = "model-assets")]
pub use crate::shapes3::{model_bounds, model_bounds_selected, model_cylinder_y};

pub use crate::character3::{CapsuleController3, CharacterMove3};
