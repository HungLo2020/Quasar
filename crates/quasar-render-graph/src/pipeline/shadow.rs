//! The sun shadow map: its matrix, its texture and how passes read it.
use super::{DataPipeline, ShadowDesc};
use quasar_frame::{Gpu, GraphicsResult, texture_2d};
use quasar_math::{DMat4, DVec3};
use vulkanic_gal::*;

/// Declared after the bindings of passes that read `shadow`.
pub(super) const SHADOW_HELPER: &str = r#"
// Light reaching a camera-relative position (1 = lit, 0 = shadowed), 3x3
// PCF; `bias` is in shadow depth units. Outside the map counts as lit.
fn quasar_shadow(position: vec3<f32>, bias: f32) -> f32 {
    let clip = quasar.shadow_view_projection * vec4<f32>(position, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0 || ndc.z > 1.0) {
        return 1.0;
    }
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let offset = vec2<f32>(f32(x), f32(y)) * quasar.shadow.y;
            lit += textureSampleCompareLevel(shadow, quasar_shadow_sampler, uv + offset, ndc.z - bias);
        }
    }
    return lit / 9.0;
}
"#;

/// The sun shadow map of a pipeline with a `shadow` section.
#[derive(Clone, Debug)]
pub struct ShadowMap {
    /// `Depth32Float`, `size`² texels: draw casters into it, cleared to 1.
    pub view: TextureView,
    pub size: u32,
    /// World space to shadow clip space (depth 0..1).
    pub view_projection: DMat4,
}

/// The sun's world view-projection for `shadow` around `camera`, with its
/// centre snapped to whole texels so the map does not shimmer as the camera
/// moves. `sun` points toward the sun.
pub fn shadow_view_projection(shadow: &ShadowDesc, camera: DVec3, sun: DVec3) -> DMat4 {
    let sun = if sun.length_squared() > 0.0 {
        sun.normalize()
    } else {
        DVec3::Y
    };
    let up = if sun.y.abs() > 0.99 {
        DVec3::Z
    } else {
        DVec3::Y
    };
    // Rotation only, so snapping happens on a grid fixed in the world.
    let view = quasar_math::glam::dcamera::rh::view::look_at_mat4(DVec3::ZERO, -sun, up);
    let p = view.transform_point3(camera);
    let extent = f64::from(shadow.extent);
    let texel = 2.0 * extent / f64::from(shadow.size);
    let (x, y) = ((p.x / texel).floor() * texel, (p.y / texel).floor() * texel);
    let half = f64::from(shadow.depth) / 2.0;
    let projection = quasar_math::glam::dcamera::rh::proj::directx::orthographic(
        x - extent,
        x + extent,
        y - extent,
        y + extent,
        -p.z - half,
        -p.z + half,
    );
    projection * view
}

impl DataPipeline {
    /// The sun shadow map for this frame, if the pipeline has one: set
    /// [`post_inputs`](Self::post_inputs) (camera position and sun
    /// direction) first, draw shadow casters into `view` with
    /// `view_projection`, and submit that before [`run`](Self::run).
    pub fn shadow_map(&mut self, gpu: &Gpu) -> GraphicsResult<Option<ShadowMap>> {
        let Some(desc) = self.desc.shadow.clone() else {
            return Ok(None);
        };
        let view = self.shadow_view(gpu, desc.size)?;
        Ok(Some(ShadowMap {
            view,
            size: desc.size,
            view_projection: self.world_shadow_view_projection(&desc),
        }))
    }

    pub(super) fn world_shadow_view_projection(&self, desc: &ShadowDesc) -> DMat4 {
        let i = &self.post_inputs;
        shadow_view_projection(
            desc,
            DVec3::from(i.camera_position.map(f64::from)),
            DVec3::from(i.sun_direction.map(f64::from)),
        )
    }

    pub(super) fn shadow_view(&mut self, gpu: &Gpu, size: u32) -> GraphicsResult<TextureView> {
        if let Some(view) = &self.shadow {
            return Ok(view.clone());
        }
        let view = texture_2d(
            &gpu.device,
            "pipeline shadow",
            size,
            size,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?
        .create_view(&Default::default());
        self.shadow = Some(view.clone());
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_map_covers_the_camera_and_snaps_to_texels() {
        let shadow = ShadowDesc {
            size: 256,
            extent: 32.0,
            depth: 100.0,
        };
        let sun = DVec3::new(0.35, 0.85, 0.4);
        let camera = DVec3::new(1000.3, 64.0, -77.9);
        let m = shadow_view_projection(&shadow, camera, sun);
        let c = m.project_point3(camera);
        let texel = 2.0 / 256.0;
        assert!(c.x.abs() <= texel && c.y.abs() <= texel, "{c}");
        assert!((c.z - 0.5).abs() < 1e-9, "{c}");
        // Points toward the sun are nearer the light.
        let up = m.project_point3(camera + sun.normalize() * 10.0);
        assert!(up.z < c.z);
        // A world point keeps its texel while the camera moves within one.
        let p = camera + DVec3::new(5.0, 0.0, 5.0);
        let a = m.project_point3(p);
        let b = shadow_view_projection(&shadow, camera + DVec3::new(0.01, 0.0, 0.0), sun)
            .project_point3(p);
        let moved = (a - b).truncate() / texel;
        assert!(moved.length() < 1.5, "shadow texels jump by {moved}");
        assert!((moved - moved.round()).length() < 1e-6, "{moved}");
        // A straight-down sun does not degenerate.
        assert!(shadow_view_projection(&shadow, camera, DVec3::Y).is_finite());
    }
}
