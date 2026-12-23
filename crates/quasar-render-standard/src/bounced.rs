//! Light that bounces off the scene, where it has a `BouncedLight`.
use super::looks::LookFrame;
use super::{StandardFrame, lighting_of};
use quasar_components::{BouncedLight, LookQuality};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Affine3A, Vec3};
use quasar_render_3d::{
    BounceGrid, BounceMesh, BounceScene, BounceThing, BouncedLightBinding, BouncedLightRenderer,
    Lighting,
};
use quasar_render_graph::RenderSnapshot;
use std::sync::{Arc, OnceLock};
use vulkanic_gal::CommandBuffer;

/// Points around the camera, where the light has no area.
const AROUND: [u32; 3] = [24, 10, 24];
/// Most points along two sides together, and in all.
const FLAT: u32 = 512;
const ALL: u32 = 16 * 1024;
/// Shapes with more triangles are sorted beside the game.
const LARGE: usize = 20_000;

/// A shape for rays, that is there once it is sorted.
#[derive(Clone, Default)]
pub(super) struct Sorted(Arc<OnceLock<BounceMesh>>);

impl Sorted {
    pub fn new(corners: Vec<[f32; 3]>, indices: Vec<u32>) -> Self {
        let made = Self::default();
        let cell = made.0.clone();
        let large = indices.len() / 3 > LARGE;
        let sort = move || _ = cell.set(BounceMesh::new(&corners, &indices));
        if large {
            std::thread::spawn(sort);
        } else {
            sort();
        }
        made
    }

    pub fn get(&self) -> Option<&BounceMesh> {
        self.0.get()
    }
}

/// The `BouncedLight` of a scene that has one and shows it, and where it is.
pub(super) fn wanted<'a>(snapshot: &'a RenderSnapshot<'_>) -> Option<&'a (BouncedLight, Vec3)> {
    lighting_of(snapshot)?;
    let quality = snapshot.get::<LookFrame>().map(|f| f.quality);
    let shown = quality != Some(LookQuality::Low);
    let light = snapshot.get::<StandardFrame>()?.bounced.as_ref();
    light.filter(|(l, _)| shown && l.strength > 0.0)
}

/// Where the points of `light` are, which is at `place`, seen from `eye`.
fn grid(light: &BouncedLight, place: Vec3, eye: Vec3) -> BounceGrid {
    let sound = |v: f32, other: f32| if v.is_finite() && v > 0.0 { v } else { other };
    let mut spacing = sound(light.spacing, 2.0).max(0.05);
    let area = light.area.map(|a| sound(a, 0.0));
    if area == [0.0; 3] {
        return BounceGrid {
            middle: eye,
            spacing,
            dims: AROUND,
        };
    }
    loop {
        // They are on whole steps, and the light fades out half a step before
        // the last.
        let dims = area.map(|a| (a / spacing).ceil().min(1.0e4) as u32 + 3);
        let [x, y, z] = dims;
        if dims.iter().all(|d| *d <= 64) && x * y <= FLAT && x * y * z <= ALL {
            return BounceGrid {
                middle: place,
                spacing,
                dims,
            };
        }
        // Further apart, so that they fill it.
        spacing *= 1.1;
    }
}

#[derive(Default)]
pub(super) struct Bounced {
    renderer: Option<BouncedLightRenderer>,
}

impl Bounced {
    /// The light around the points in this frame, and the work that finds it.
    pub fn update(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        eye: Vec3,
        lighting: Lighting<'_>,
        around_changed: bool,
        things: impl FnOnce() -> Vec<BounceThing>,
    ) -> GraphicsResult<(Option<BouncedLightBinding>, Option<CommandBuffer>)> {
        let Some((light, place)) = wanted(snapshot) else {
            self.renderer = None;
            return Ok((None, None));
        };
        let grid = grid(light, *place, eye);
        // What is far away neither lights the points nor shades them.
        let size = Vec3::from_array(grid.dims.map(|d| d as f32)) * grid.spacing;
        let mut things = things();
        things.retain(|t| near(t, grid.middle, size * 1.5));
        let quality = snapshot.get::<LookFrame>().map(|f| f.quality);
        let scene = BounceScene {
            things: &things,
            lighting,
            around_changed,
            points: match quality.unwrap_or_default() {
                LookQuality::High => 1536,
                _ => 512,
            },
        };
        let renderer = match &mut self.renderer {
            Some(renderer) => renderer,
            None => self.renderer.insert(BouncedLightRenderer::new(gpu)?),
        };
        let work = renderer.update(gpu, &grid, &scene)?;
        Ok((renderer.binding(light.strength.min(1.0)), work))
    }

    /// Whether the light changes no more, as far as one can see.
    pub fn is_settled(&self) -> bool {
        !self.is_loading()
    }

    pub fn is_loading(&self) -> bool {
        self.renderer.as_ref().is_some_and(|r| !r.is_ready())
    }
}

/// Whether any of `thing` may be within `half` of `middle`.
fn near(thing: &BounceThing, middle: Vec3, half: Vec3) -> bool {
    let (min, max) = thing.mesh.bounds();
    let (min, max) = (Vec3::from(min), Vec3::from(max));
    let at = thing.place.transform_point3((min + max) * 0.5);
    let m = thing.place.matrix3;
    let own = (max - min) * 0.5;
    let reach = Vec3::from(m.x_axis.abs()) * own.x
        + Vec3::from(m.y_axis.abs()) * own.y
        + Vec3::from(m.z_axis.abs()) * own.z;
    ((at - middle).abs() - reach).cmple(half).all()
}

/// A matrix of a scene as a place.
pub(super) fn place(matrix: &[[f32; 4]; 4]) -> Affine3A {
    Affine3A::from_mat4(quasar_math::Mat4::from_cols_array_2d(matrix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_points_fill_the_area() {
        let at = Vec3::new(3.0, 0.0, 0.0);
        let light = |area, spacing| BouncedLight {
            area,
            spacing,
            ..Default::default()
        };
        let camera = grid(&light([0.0; 3], 2.0), at, Vec3::Y);
        assert_eq!((camera.middle, camera.dims), (Vec3::Y, AROUND));
        for (area, spacing) in [
            ([8.0, 3.0, 8.0], 1.0),
            ([400.0, 50.0, 400.0], 1.0),
            ([0.0, 3.0, 5000.0], 0.0),
            ([f32::NAN, 3.0, 1.0], f32::NAN),
        ] {
            let grid = grid(&light(area, spacing), at, Vec3::Y);
            assert_eq!(grid.middle, at);
            let [x, y, z] = grid.dims;
            assert!(x * y <= FLAT && x * y * z <= ALL && z <= 64, "{grid:?}");
            for (dim, area) in grid.dims.iter().zip(area) {
                let wide = (dim - 3) as f32 * grid.spacing;
                assert!(area.is_nan() || wide >= area, "{grid:?} in {area}");
            }
        }
    }

    #[test]
    fn only_what_is_near_counts() {
        let cube = quasar_render_3d::MeshData::cuboid([0.5; 3]);
        let thing = |x: f32, size: f32| BounceThing {
            mesh: BounceMesh::from_data(&cube),
            place: Affine3A::from_translation(Vec3::X * x)
                * Affine3A::from_scale(Vec3::splat(size)),
            color: [1.0; 3],
            glow: [0.0; 3],
            double_sided: false,
            shadows: true,
        };
        let half = Vec3::splat(10.0);
        assert!(near(&thing(10.4, 1.0), Vec3::ZERO, half));
        assert!(!near(&thing(10.6, 1.0), Vec3::ZERO, half));
        assert!(near(&thing(100.0, 190.0), Vec3::ZERO, half));
    }
}
