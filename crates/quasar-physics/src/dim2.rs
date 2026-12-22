//! Two-dimensional collision and rigid-body integration backed by `rapier2d`.
//!
//! Advanced Rapier APIs remain available through [`Deref`] on the wrappers,
//! through `PhysicsWorld::raw`/`PhysicsWorld::raw_mut` and through the
//! re-exported [`crate::rapier2d`] crate.
//!
//! ```
//! use quasar_physics::dim2::CollisionWorld;
//! use quasar_physics::rapier2d::prelude::*;
//!
//! let mut world = CollisionWorld::new();
//! world.add_collider(ColliderBuilder::cuboid(10.0, 0.5));
//! world.update();
//! assert!(world.raycast([0.0, 5.0], [0.0, -1.0], 20.0, true).is_some());
//! ```

use rapier2d as rapier;
use rapier2d::math::Vector;

/// Number of dimensions of this module's worlds.
const DIM: usize = 2;

/// Configuration alias for two dimensions.
pub type WorldConfig2 = WorldConfig<2>;
/// Two-dimensional step configuration.
pub type StepConfig2 = StepConfig;

fn vector(value: [f32; DIM]) -> Vector {
    Vector::new(value[0], value[1])
}

fn array(value: Vector) -> [f32; DIM] {
    [value.x, value.y]
}

include!("world.rs");

/// In 2D nothing turns around the way up.
#[cfg(feature = "dynamics")]
fn turned(_: rapier::math::Rotation, _: Vector) -> f32 {
    0.0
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
