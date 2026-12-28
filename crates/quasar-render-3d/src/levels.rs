//! Which of a mesh's simpler versions looks the same from where the camera is.
use crate::Mesh;
use quasar_math::{Mat4, Vec3, Vec4};

/// How large things are in a picture.
#[derive(Clone, Copy, Debug)]
pub struct PictureScale {
    pub(crate) eye: Vec3,
    /// Pixels of a unit, one unit away if things get smaller with distance.
    pub(crate) pixels: f32,
    height: f32,
    pub(crate) is_perspective: bool,
}

impl PictureScale {
    /// For a picture `height` pixels high.
    pub fn new(view_projection: Mat4, eye: Vec3, height: u32) -> Self {
        let up = view_projection.row(1).truncate().length();
        Self {
            eye,
            pixels: up * height as f32 / 2.0,
            height: height as f32,
            is_perspective: view_projection.row(3).truncate().length() > 1e-6,
        }
    }

    /// For a picture without a camera of its own, such as a shadow map.
    pub fn of_map(view_projection: Mat4, height: u32) -> Self {
        // What every line of sight goes through is nowhere in the picture.
        let eye = view_projection.inverse() * Vec4::Z;
        let eye = if eye.w.abs() > 1e-9 {
            eye.truncate() / eye.w
        } else {
            Vec3::ZERO
        };
        Self::new(view_projection, eye, height)
    }

    /// How many pixels a unit is long at the nearest point of a sphere, also
    /// if that is beside or behind the camera. Infinite inside of it.
    pub fn pixels(&self, center: Vec3, radius: f32) -> f32 {
        if !self.is_perspective {
            return self.pixels;
        }
        self.pixels / (center.distance(self.eye) - radius).max(0.0)
    }

    /// How much of the picture's height a sphere fills, 1 for all of it.
    pub fn share(&self, center: Vec3, radius: f32) -> f32 {
        self.pixels(center, 0.0) * radius * 2.0 / self.height
    }

    /// [`pixels`](Self::pixels) for a mesh, in the mesh's own units.
    pub fn pixels_of(&self, mesh: &Mesh, model: &Mat4) -> f32 {
        let (min, max) = mesh.local_bounds();
        let (min, max) = (Vec3::from(min), Vec3::from(max));
        let axes = [model.x_axis, model.y_axis, model.z_axis];
        let scale = axes
            .map(|a| a.truncate().length())
            .into_iter()
            .fold(0.0, f32::max);
        let center = model.transform_point3((min + max) / 2.0);
        self.pixels(center, (max - min).length() / 2.0 * scale) * scale
    }
}

/// The coarsest level that is off by at most `most` pixels: 0 for the whole
/// mesh, 1 for the first of `errors`, which grow. `pixels` is how long a unit of the
/// errors is ([`PictureScale::pixels_of`]). `last` is the level of the last
/// frame, which is kept while it is only a little off, so that a small step
/// back and forth changes nothing.
pub fn pick_level(errors: &[f32], pixels: f32, most: f32, last: usize) -> usize {
    /// How much more than `most` a level may be off if it is there already.
    const SLACK: f32 = 1.25;
    if most <= 0.0 {
        return 0;
    }
    let fits = |most: f32| errors.iter().take_while(|e| *e * pixels <= most).count();
    fits(most).max(last.min(fits(most * SLACK)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_things_are_smaller_and_large_ones_need_more() {
        let eye = Vec3::new(1.0, 2.0, 3.0);
        let view = quasar_math::look_at(eye, eye + Vec3::X, Vec3::Y).unwrap();
        let camera = quasar_math::perspective(1.0, 1.5, 0.1, 500.0).unwrap() * view;
        let picture = PictureScale::new(camera, eye, 1000);
        // A pole of one unit, ten units away.
        let far = eye + Vec3::X * 10.0;
        let ends = [far, far + Vec3::Y].map(|p| camera.project_point3(p).y * 500.0);
        let pixels = picture.pixels(far, 0.0);
        assert!(
            (ends[1] - ends[0] - pixels).abs() < 0.1,
            "{ends:?} {pixels}"
        );
        assert_eq!(picture.pixels(eye - Vec3::X * 10.0, 0.0), pixels);
        assert!((picture.pixels(far, 5.0) - pixels * 2.0).abs() < 0.1);
        assert_eq!(picture.pixels(far, 11.0), f32::INFINITY);
        assert!((picture.share(far, 0.5) - pixels / 1000.0).abs() < 1e-3);

        let flat = quasar_math::orthographic(-15.0, 15.0, -10.0, 10.0, 0.0, 100.0).unwrap();
        let picture = PictureScale::new(flat * view, eye, 1000);
        assert!((picture.pixels(far * 3.0, 2.0) - 50.0).abs() < 1e-3);
    }

    #[test]
    fn a_level_is_kept_while_it_is_a_little_off() {
        let errors = [0.01, 0.02, 0.04];
        let pick = |pixels, last| pick_level(&errors, pixels, 1.0, last);
        assert_eq!(
            [200.0, 100.0, 50.0, 25.0, 1.0].map(|p| pick(p, 0)),
            [0, 1, 2, 3, 3]
        );
        assert_eq!([pick(55.0, 2), pick(65.0, 2), pick(55.0, 0)], [2, 1, 1]);
        // Coming closer fast.
        assert_eq!(pick(1000.0, 3), 0);
        assert_eq!(pick(f32::INFINITY, 3), 0);
        assert_eq!(pick_level(&errors, 1.0, 0.0, 3), 0);
        assert_eq!(pick_level(&[], 1.0, 1.0, 3), 0);
    }
}
