//! Squares that face the camera, for particles, rain and snow.
use quasar_math::{Mat4, Vec3, Vec4};

/// Which way is right and up on the screen, in the world.
pub(super) struct Facing {
    pub right: Vec3,
    pub up: Vec3,
}

impl Facing {
    pub fn new(view_projection: Mat4) -> Self {
        let back = view_projection.inverse();
        let at = |x: f32, y: f32| {
            let p = back * Vec4::new(x, y, 0.5, 1.0);
            p.truncate() / p.w
        };
        let middle = at(0.0, 0.0);
        Self {
            right: (at(1.0, 0.0) - middle).normalize_or(Vec3::X),
            up: (at(0.0, 1.0) - middle).normalize_or(Vec3::Y),
        }
    }
}
