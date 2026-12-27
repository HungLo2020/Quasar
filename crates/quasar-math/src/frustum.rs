use crate::{Mat4, Vec3, Vec4};

/// What a camera or a shadow light can see: six planes around it.
///
/// The tests never miss something that can be seen, but let some things pass
/// that are just outside a corner.
///
/// ```
/// use quasar_math::{Frustum, Vec3, look_at, perspective};
///
/// let view = look_at(Vec3::new(0.0, 2.0, 5.0), Vec3::ZERO, Vec3::Y).unwrap();
/// let seen = Frustum::new(perspective(1.0, 1.5, 0.1, 100.0).unwrap() * view);
/// assert!(seen.sees_box(Vec3::splat(-1.0), Vec3::splat(1.0)));
/// assert!(!seen.sees_sphere(Vec3::new(0.0, 2.0, 9.0), 1.0));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    /// The planes of a matrix to clip space with `[0, 1]` depth.
    pub fn new(to_clip: Mat4) -> Self {
        let [x, y, z, w] = std::array::from_fn(|i| to_clip.row(i));
        let planes = [w + x, w - x, w + y, w - y, z, w - z];
        // An infinite far plane has no direction: it lets everything pass.
        let unit = |p: Vec4| p / p.truncate().length().max(1e-12);
        Self {
            planes: planes.map(unit),
        }
    }

    /// The planes, facing in: `normal.dot(point) + w >= 0` is inside, with a
    /// `normal` of length 1 in `xyz`. In order: left, right, bottom, top, near,
    /// far.
    pub fn planes(&self) -> &[Vec4; 6] {
        &self.planes
    }

    #[inline]
    pub fn sees_box(&self, min: Vec3, max: Vec3) -> bool {
        self.planes.iter().all(|plane| {
            let normal = plane.truncate();
            // The corner that is furthest inside.
            let corner = Vec3::select(normal.cmpge(Vec3::ZERO), max, min);
            normal.dot(corner) + plane.w >= 0.0
        })
    }

    /// Whether a box of something that `model` places can be seen.
    #[inline]
    pub fn sees_box_in(&self, model: &Mat4, min: Vec3, max: Vec3) -> bool {
        self.within(model).sees_box(min, max)
    }

    /// The same planes in the numbers of something that `model` places, to test
    /// many boxes of it. Their normals then have the length of its scale.
    #[inline]
    pub fn within(&self, model: &Mat4) -> Self {
        let into = model.transpose();
        Self {
            planes: self.planes.map(|plane| into * plane),
        }
    }

    #[inline]
    pub fn sees_sphere(&self, center: Vec3, radius: f32) -> bool {
        let inside = |plane: &Vec4| plane.truncate().dot(center) + plane.w >= -radius;
        self.planes.iter().all(inside)
    }
}
