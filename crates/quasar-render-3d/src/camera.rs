//! Cameras, and the way between their pixels and the world.
use super::*;
use quasar_math::Mat4;

/// `None` when singular or not finite.
pub(crate) fn inverse(matrix: Mat4) -> Option<Mat4> {
    matrix.try_inverse().filter(Mat4::is_finite)
}

#[derive(Clone, Copy, Debug)]
pub struct Camera3D {
    pub view_projection: Mat4,
    pub light_direction: [f32; 3],
}
impl Camera3D {
    /// World point to screen pixels (`x`, `y`, origin top-left) and `[0,1]`
    /// depth; `None` behind the camera. Use it for off-screen markers and
    /// world-anchored HUD labels.
    pub fn project(&self, world: [f32; 3], viewport: quasar_math::Viewport) -> Option<[f32; 3]> {
        quasar_math::project(self.view_projection, world.into(), viewport).map(Into::into)
    }
    /// Screen pixels plus `[0,1]` depth back to world space.
    pub fn unproject(&self, screen: [f32; 3], viewport: quasar_math::Viewport) -> Option<[f32; 3]> {
        quasar_math::unproject(self.view_projection, screen.into(), viewport).map(Into::into)
    }
    /// Picking ray `(origin, unit direction)` through a cursor position.
    pub fn pick_ray(
        &self,
        screen: [f32; 2],
        viewport: quasar_math::Viewport,
    ) -> Option<([f32; 3], [f32; 3])> {
        quasar_math::screen_ray(self.view_projection, screen.into(), viewport)
            .map(|(from, to)| (from.into(), to.into()))
    }
    /// Picking ray as a [`quasar_spatial::Ray3`] for spatial-index and voxel
    /// queries.
    #[cfg(feature = "visibility")]
    pub fn screen_ray(
        &self,
        screen: [f32; 2],
        viewport: quasar_math::Viewport,
    ) -> Option<quasar_spatial::Ray3> {
        screen_ray_spatial(self.view_projection, screen, viewport)
    }
}

#[cfg(feature = "visibility")]
pub(crate) fn screen_ray_spatial(
    view_projection: Mat4,
    screen: [f32; 2],
    viewport: quasar_math::Viewport,
) -> Option<quasar_spatial::Ray3> {
    let (origin, direction) = quasar_math::screen_ray(view_projection, screen.into(), viewport)?;
    quasar_spatial::Ray3::new(origin.as_dvec3().into(), direction.as_dvec3().into()).ok()
}

#[derive(Clone, Copy, Debug)]
pub struct LitCamera3D {
    pub view_projection: Mat4,
    pub position: [f32; 3],
}
impl LitCamera3D {
    /// See [`crate::Camera3D::project`].
    pub fn project(&self, world: [f32; 3], viewport: quasar_math::Viewport) -> Option<[f32; 3]> {
        quasar_math::project(self.view_projection, world.into(), viewport).map(Into::into)
    }
    /// See [`crate::Camera3D::unproject`].
    pub fn unproject(&self, screen: [f32; 3], viewport: quasar_math::Viewport) -> Option<[f32; 3]> {
        quasar_math::unproject(self.view_projection, screen.into(), viewport).map(Into::into)
    }
    /// See [`crate::Camera3D::pick_ray`].
    pub fn pick_ray(
        &self,
        screen: [f32; 2],
        viewport: quasar_math::Viewport,
    ) -> Option<([f32; 3], [f32; 3])> {
        quasar_math::screen_ray(self.view_projection, screen.into(), viewport)
            .map(|(from, to)| (from.into(), to.into()))
    }
    /// See [`crate::Camera3D::screen_ray`].
    #[cfg(feature = "visibility")]
    pub fn screen_ray(
        &self,
        screen: [f32; 2],
        viewport: quasar_math::Viewport,
    ) -> Option<quasar_spatial::Ray3> {
        screen_ray_spatial(self.view_projection, screen, viewport)
    }
}
