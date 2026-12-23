//! Which shadow maps a frame needs: cascades that follow the camera for
//! directional lights, one map for a spot light, six for a point light.
use super::{LightItem, SceneView, ShadowMap};
use quasar_components::render::LightKind;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::glam::camera::rh::proj::directx::{orthographic, perspective};
use quasar_math::glam::camera::rh::view::look_to_mat4 as look_to;
use quasar_math::{Mat4 as GMat4, Vec3, Vec4};
use quasar_render_3d::{
    MAX_INSTANCES, Mat4, PreparedShadows, ShadowCaster, ShadowConfig, ShadowFilter,
    ShadowRenderState3D, ShadowSettings, ShadowTarget, ShadowView, SubmissionConfig,
};
use vulkanic_gal::{
    CommandBuffer, LoadOp, Operations, RenderPassDepthStencilAttachment, RenderPassDescriptor,
    StoreOp,
};

/// Maps a directional light uses, near to far.
const CASCADES: usize = 3;
/// Most maps in a frame.
const MAX_MAPS: usize = 16;
/// Up to this many maps are drawn at full resolution.
const SHARP_MAPS: usize = 6;
/// How far behind the camera's view something can still cast a shadow
/// into it, in world units.
const REACH: f32 = 500.0;

/// One map to draw: the light (an index into the frame's lights), its view
/// and how to sample it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Map {
    pub light: usize,
    pub view_projection: GMat4,
    pub settings: ShadowSettings,
}

fn maps_of(light: &LightItem) -> usize {
    match light.light.kind {
        LightKind::Directional => CASCADES,
        LightKind::Spot => 1,
        LightKind::Point => 6,
    }
}

/// The map size used for `maps` maps.
fn resolution(maps: usize) -> u32 {
    if maps <= SHARP_MAPS { 2048 } else { 1024 }
}

/// The maps for `lights` seen through `view`: sunlight first, then the
/// lights nearest to the camera, as many as fit.
pub(super) fn plan(lights: &[LightItem], view: &SceneView) -> Vec<Map> {
    let eye = view.eye;
    let mut order: Vec<(usize, f32)> = lights
        .iter()
        .enumerate()
        .filter(|(_, l)| l.light.shadows && l.light.intensity > 0.0)
        .map(|(i, l)| {
            let near = match l.light.kind {
                LightKind::Directional => -1.0,
                _ => (Vec3::from(l.position) - eye).length() - l.light.range,
            };
            (i, near)
        })
        .collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut total = 0;
    order.retain(|(i, _)| {
        let n = maps_of(&lights[*i]);
        let fits = total + n <= MAX_MAPS;
        total += if fits { n } else { 0 };
        fits
    });
    let size = resolution(total) as f32;
    let mut out = Vec::with_capacity(total);
    for (i, _) in order {
        let l = &lights[i];
        match l.light.kind {
            LightKind::Directional => cascades(i, l, view, size, &mut out),
            LightKind::Spot => {
                let angle = l.light.angle.clamp(1.0, 160.0).to_radians();
                out.push(local(i, l, Vec3::from(l.direction), angle * 1.05, size));
            }
            LightKind::Point => {
                // A little over 90 degrees, so the filter of one face never
                // reaches past its edge.
                let angle = 2.0 * (1.0 + 8.0 / size).atan();
                for direction in [
                    Vec3::X,
                    Vec3::NEG_X,
                    Vec3::Y,
                    Vec3::NEG_Y,
                    Vec3::Z,
                    Vec3::NEG_Z,
                ] {
                    out.push(local(i, l, direction, angle, size));
                }
            }
        }
    }
    out.retain(|m| m.view_projection.is_finite());
    out
}

/// Any direction to call up when looking along `direction`.
fn up(direction: Vec3) -> Vec3 {
    if direction.y.abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    }
}

/// The view of a spot light, or of one face around a point light.
fn local(light: usize, l: &LightItem, direction: Vec3, angle: f32, size: f32) -> Map {
    let range = l.light.range.max(0.01);
    let near = (range * 0.01).max(0.005);
    let view = look_to(Vec3::from(l.position), direction, up(direction));
    let texel = 2.0 * (angle / 2.0).tan() * range * 0.5 / size;
    Map {
        light,
        view_projection: perspective(angle, 1.0, near, range) * view,
        settings: ShadowSettings {
            bias: 0.00008,
            normal_bias: texel * 2.0,
            strength: 1.0,
            filter: ShadowFilter::Smooth,
        },
    }
}

/// Slices the camera's view by distance and fits a square map around each
/// slice. The squares keep their size and move in whole texels, so shadow
/// edges stay still while the camera moves.
fn cascades(light: usize, l: &LightItem, view: &SceneView, size: f32, out: &mut Vec<Map>) {
    let eye = view.eye;
    let inverse = view.view_projection.inverse();
    let corner = |x: f32, y: f32, z: f32| {
        let p = inverse * Vec4::new(x, y, z, 1.0);
        p.truncate() / p.w
    };
    let edges = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| (corner(x, y, 0.0), corner(x, y, 1.0)));
    if edges.iter().any(|(a, b)| !a.is_finite() || !b.is_finite()) {
        return;
    }
    let depth = |p: Vec3| (p - eye).dot(view.forward);
    let (near, far) = (depth(edges[0].0), depth(edges[0].1));
    if far <= near {
        return;
    }
    let end = far.min(near + l.light.shadow_distance.max(1.0));
    let direction = Vec3::from(l.direction);
    let rotation = look_to(Vec3::ZERO, direction, up(direction));
    let mut start = near;
    for cascade in 1..=CASCADES {
        let part = cascade as f32 / CASCADES as f32;
        // Between even and logarithmic: detail near the camera.
        let first = near.max(0.5);
        let even = near + (end - near) * part;
        let log = first * (end.max(first) / first).powf(part);
        let stop = if cascade == CASCADES {
            end
        } else {
            (even * 0.35 + log * 0.65).max(start + 1e-3)
        };
        let mut points = [Vec3::ZERO; 8];
        for (i, (a, b)) in edges.iter().enumerate() {
            points[i] = a.lerp(*b, (start - near) / (far - near));
            points[i + 4] = a.lerp(*b, (stop - near) / (far - near));
        }
        start = stop;
        let centre = points.iter().sum::<Vec3>() / 8.0;
        let radius = points
            .iter()
            .map(|p| p.distance(centre))
            .fold(0.01f32, f32::max);
        // The same size every frame, whatever rounding does to the corners.
        let radius = (radius * 16.0).ceil() / 16.0;
        let texel = 2.0 * radius / size;
        let c = rotation.transform_point3(centre);
        let snap = |v: f32| (v / texel).floor() * texel;
        let (x, y) = (snap(c.x), snap(c.y));
        let range = 2.0 * radius + REACH;
        // Light space looks along -Z: start `REACH` before the slice.
        let shift = GMat4::from_translation(Vec3::new(-x, -y, -(c.z + radius + REACH)));
        let projection = orthographic(-radius, radius, -radius, radius, 0.0, range);
        out.push(Map {
            light,
            view_projection: projection * shift * rotation,
            settings: ShadowSettings {
                bias: (texel / range).min(0.1),
                normal_bias: texel * 1.5,
                strength: 1.0,
                filter: ShadowFilter::Smooth,
            },
        });
    }
}

/// The shadow maps, made when a light first needs them.
#[derive(Default)]
pub(super) struct Shadows {
    state: Option<(ShadowRenderState3D, ShadowTarget)>,
}

impl Shadows {
    /// Draws `maps` of `casters`.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        maps: &[Map],
        casters: &[ShadowCaster<'_>],
    ) -> GraphicsResult<PreparedShadows> {
        let resolution = resolution(maps.len());
        // Sizes in steps, so lights coming and going rarely make new maps.
        let max_maps = [CASCADES, SHARP_MAPS, MAX_MAPS]
            .into_iter()
            .find(|n| *n >= maps.len())
            .unwrap_or(MAX_MAPS);
        let fits = self.state.as_ref().is_some_and(|(s, _)| {
            s.config().resolution == resolution && s.config().max_maps == max_maps
        });
        if !fits {
            self.release(gpu)?;
            self.state = Some(new_state(gpu, resolution, max_maps)?);
        }
        let (state, target) = self.state.as_mut().expect("just made");
        let views: Vec<ShadowView<'_>> = maps
            .iter()
            .map(|m| ShadowView {
                light_index: m.light,
                view_projection: Mat4::from_glam(m.view_projection),
                settings: m.settings,
                casters,
            })
            .collect();
        state.prepare_into(gpu, &views, target)
    }

    /// The maps the last [`Self::prepare`] drew for `maps`, for others to
    /// draw into as well.
    pub fn maps(&self, maps: &[Map]) -> Vec<ShadowMap> {
        let Some((_, target)) = &self.state else {
            return Vec::new();
        };
        let map = |(i, m): (usize, &Map)| {
            Some(ShadowMap {
                front: false,
                light: m.light,
                view_projection: m.view_projection,
                depth: target.layer_view(i)?.clone(),
            })
        };
        maps.iter().enumerate().filter_map(map).collect()
    }

    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        if let Some((mut state, _)) = self.state.take() {
            state.release(gpu)?;
        }
        Ok(())
    }
}

/// Draws meshes into a map that a part brought.
#[derive(Default)]
pub(super) struct OwnMap {
    state: Option<(ShadowRenderState3D, ShadowTarget)>,
}

impl OwnMap {
    /// Clears `map` and draws `casters` into it. Returns the work and the
    /// number of draws.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        map: &ShadowMap,
        casters: &[ShadowCaster<'_>],
    ) -> GraphicsResult<(Vec<CommandBuffer>, u64)> {
        if casters.is_empty() {
            let mut encoder = gpu.encoder("clear shadow map");
            encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("clear shadow map"),
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &map.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            return Ok((vec![encoder.finish()], 0));
        }
        let resolution = map.depth.texture().width();
        let fits = |s: &(ShadowRenderState3D, _)| s.0.config().resolution == resolution;
        if !self.state.as_ref().is_some_and(fits) {
            self.release(gpu)?;
            self.state = Some(new_state(gpu, resolution, 1)?);
        }
        let (state, target) = self.state.as_mut().expect("just made");
        let view = ShadowView {
            light_index: map.light,
            view_projection: Mat4::from_glam(map.view_projection),
            settings: ShadowSettings::default(),
            casters,
        };
        let target = target.clone().with_layer(0, map.depth.clone());
        let prepared = state.prepare_into(gpu, &[view], &target)?;
        Ok((vec![prepared.commands], prepared.stats.draws as u64))
    }

    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        if let Some((mut state, _)) = self.state.take() {
            state.release(gpu)?;
        }
        Ok(())
    }
}

fn new_state(
    gpu: &Gpu,
    resolution: u32,
    max_maps: usize,
) -> GraphicsResult<(ShadowRenderState3D, ShadowTarget)> {
    let config = ShadowConfig {
        resolution,
        max_maps,
        max_casters: MAX_INSTANCES,
        max_depth_bytes: 128 * 1024 * 1024,
        ..ShadowConfig::default()
    };
    let submission = SubmissionConfig {
        instancing: true,
        frustum_culling: true,
        max_instances: MAX_INSTANCES,
    };
    let state = ShadowRenderState3D::with_submission(gpu, config, submission)?;
    let target = state.create_target(gpu)?;
    Ok((state, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_components::render::Light;

    fn view(eye: Vec3, forward: Vec3) -> SceneView {
        SceneView {
            view_projection: perspective(1.0, 1.5, 0.1, 500.0) * look_to(eye, forward, Vec3::Y),
            eye,
            clear: [0.0; 4],
            ambient: [0.3; 3],
            forward,
        }
    }

    fn light(kind: LightKind, position: [f32; 3]) -> LightItem {
        LightItem {
            light: Light {
                kind,
                ..Light::default()
            },
            position,
            direction: Vec3::new(-0.3, -1.0, -0.4).normalize().to_array(),
        }
    }

    fn inside(m: &Map, p: Vec3) -> bool {
        let c = m.view_projection * p.extend(1.0);
        let n = c.truncate() / c.w;
        c.w > 0.0 && n.x.abs() < 1.0 && n.y.abs() < 1.0 && (0.0..=1.0).contains(&n.z)
    }

    #[test]
    fn cascades_cover_the_view_up_to_the_shadow_distance() {
        let v = view(
            Vec3::new(3.0, 2.0, 9.0),
            Vec3::new(0.2, -0.1, -1.0).normalize(),
        );
        let sun = light(LightKind::Directional, [0.0; 3]);
        let maps = plan(&[sun], &v);
        assert_eq!(maps.len(), CASCADES);
        for d in [0.2, 1.0, 5.0, 20.0, 40.0, 59.0] {
            let p = v.eye + v.forward * d;
            assert!(maps.iter().any(|m| inside(m, p)), "{d} units away");
        }
        // Something high above the view still casts into it.
        let p = v.eye + v.forward * 5.0 - Vec3::from(sun.direction) * 300.0;
        assert!(inside(&maps[1], p));
        // The camera moves; a map moves by whole texels, so a world point
        // stays at the same place within its texel.
        let moved = SceneView {
            eye: v.eye + Vec3::new(0.013, 0.0, 0.021),
            ..view(v.eye + Vec3::new(0.013, 0.0, 0.021), v.forward)
        };
        let again = plan(&[sun], &moved);
        for (a, b) in maps.iter().zip(&again) {
            let at = |m: &Map| m.view_projection.transform_point3(Vec3::ZERO) * 1024.0;
            let d = at(a) - at(b);
            assert!((d.x - d.x.round()).abs() < 0.05, "{d:?}");
            assert!((d.y - d.y.round()).abs() < 0.05, "{d:?}");
        }
    }

    #[test]
    fn point_lights_see_all_around_and_the_nearest_lights_win() {
        let v = view(Vec3::ZERO, Vec3::NEG_Z);
        let maps = plan(&[light(LightKind::Point, [1.0, 2.0, 3.0])], &v);
        assert_eq!(maps.len(), 6);
        for d in [Vec3::X, Vec3::NEG_Y, Vec3::ONE, Vec3::new(-1.0, 0.99, 0.2)] {
            let p = Vec3::new(1.0, 2.0, 3.0) + d.normalize() * 4.0;
            assert!(maps.iter().any(|m| inside(m, p)), "{d}");
        }
        let mut lights: Vec<_> = (0..4)
            .map(|i| light(LightKind::Point, [0.0, 0.0, -20.0 * (4 - i) as f32]))
            .collect();
        lights.push(light(LightKind::Directional, [0.0; 3]));
        let used: std::collections::BTreeSet<_> =
            plan(&lights, &v).iter().map(|m| m.light).collect();
        assert_eq!(used, [2, 3, 4].into());
        lights[4].light.shadows = false;
        assert!(plan(&lights, &v).iter().all(|m| m.light != 4));
    }
}
