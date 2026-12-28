//! Which shadow maps a frame needs: cascades that follow the camera for
//! directional lights, one map for a spot light, six for a point light.
use super::{LightItem, SceneView, ShadowMap};
use quasar_components::ShadowQuality;
use quasar_components::render::LightKind;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::glam::camera::rh::proj::directx::{orthographic, perspective};
use quasar_math::glam::camera::rh::view::look_to_mat4 as look_to;
use quasar_math::{Frustum, Mat4, Vec3, Vec4};
use quasar_render_3d::{
    AtlasConfig, AtlasMap, AtlasRequest, MAX_INSTANCES, SMALLEST_MAP, ShadowAtlas, ShadowBinding,
    ShadowCaster, ShadowConfig, ShadowFilter, ShadowRenderState3D, ShadowSettings, ShadowStats,
    ShadowTarget, ShadowView, SubmissionConfig,
};
use std::collections::HashMap;
use vulkanic_gal::{
    CommandBuffer, LoadOp, Operations, RenderPassDepthStencilAttachment, RenderPassDescriptor,
    StoreOp,
};

/// Maps a directional light uses, near to far.
const CASCADES: usize = 3;
/// How far behind the camera's view something can still cast a shadow
/// into it, in world units.
const REACH: f32 = 500.0;
/// The part of a cascade's radius that its map moves by at once. It is as much
/// larger, and stays as it is while the camera moves less.
const STEP: f32 = 0.125;

fn maps_of(light: &LightItem) -> usize {
    match light.light.kind {
        LightKind::Directional => CASCADES,
        LightKind::Spot => 1,
        LightKind::Point => 6,
    }
}

/// How large the maps for all lights can get.
fn config(quality: ShadowQuality) -> AtlasConfig {
    let page = quality.size.clamp(512, 4096);
    // Down to a power of two.
    let page = 1 << page.ilog2();
    let layer = u64::from(page) * u64::from(page) * 4;
    let pages = u64::from(quality.memory) * 1024 * 1024 / layer;
    AtlasConfig {
        page,
        pages: pages.clamp(1, 64) as u32,
        raster_bias: ShadowConfig::default().raster_bias,
    }
}

/// How much of the height of the picture a lamp lights, times what it asks
/// for. Above 1 it is more than all of it.
fn share(light: &LightItem, view: &SceneView) -> f32 {
    let m = view.steady;
    let across = Vec3::new(m.x_axis.y, m.y_axis.y, m.z_axis.y).length();
    let away = view.distance(light.position.into()).max(1e-3);
    let share = across * light.light.range / away * light.light.shadow_detail;
    if share.is_finite() { share } else { 0.0 }
}

/// Which widths the maps of lamps had, by where they are. Without it, a lamp
/// at the limit between two would change with every step.
type Sizes = HashMap<[u32; 3], u32>;

/// The width that a lamp with this `share` asks for.
fn wanted(share: f32, page: u32, last: Option<&u32>) -> u32 {
    let pixels = (page as f32 * share.min(1.0)).max(1.0);
    if let Some(last) = last
        && (*last as f32 * 0.4..=*last as f32 * 1.15).contains(&pixels)
    {
        return *last;
    }
    (pixels as u32)
        .next_power_of_two()
        .clamp(SMALLEST_MAP, page)
}

/// The maps for `lights` seen through `view`. `last` are the sizes of the last
/// frame, and those of this one afterwards.
fn plan(
    lights: &[LightItem],
    view: &SceneView,
    config: &AtlasConfig,
    last: &mut Sizes,
) -> Vec<AtlasMap> {
    let frustum = Frustum::new(view.steady);
    // What a light reaches has to be in the picture.
    let shows = |l: &LightItem| match l.light.kind {
        LightKind::Directional => true,
        _ => frustum.sees_sphere(l.position.into(), l.light.range),
    };
    let mut order: Vec<(usize, f32)> = (lights.iter().enumerate())
        .filter(|(_, l)| l.light.shadows && l.light.intensity > 0.0 && shows(l))
        .map(|(i, l)| match l.light.kind {
            LightKind::Directional => (i, f32::INFINITY),
            _ => (i, share(l, view)),
        })
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let key = |l: &LightItem| l.position.map(f32::to_bits);
    let mut sizes = Sizes::new();
    let requests: Vec<AtlasRequest> = (order.iter())
        .map(|(i, share)| {
            let l = &lights[*i];
            let maps = maps_of(l);
            if l.light.kind == LightKind::Directional {
                return AtlasRequest {
                    maps,
                    size: config.page,
                    least: config.page / 4,
                };
            }
            let size = wanted(*share, config.page, last.get(&key(l)));
            sizes.insert(key(l), size);
            AtlasRequest {
                maps,
                size,
                least: SMALLEST_MAP,
            }
        })
        .collect();
    *last = sizes;
    let mut out = Vec::new();
    for ((i, _), size) in order.iter().zip(config.fit(&requests)) {
        if size == 0 {
            continue;
        }
        let l = &lights[*i];
        match l.light.kind {
            LightKind::Directional => cascades(*i, l, view, size, &mut out),
            LightKind::Spot => {
                let angle = l.light.angle.clamp(1.0, 160.0).to_radians();
                out.push(local(*i, l, Vec3::from(l.direction), angle * 1.05, size));
            }
            LightKind::Point => {
                // A little over 90 degrees, so the filter of one face never
                // reaches past its edge.
                let angle = 2.0 * (1.0 + 8.0 / size as f32).atan();
                for direction in [
                    Vec3::X,
                    Vec3::NEG_X,
                    Vec3::Y,
                    Vec3::NEG_Y,
                    Vec3::Z,
                    Vec3::NEG_Z,
                ] {
                    let reach = l.light.range * (angle / 2.0).tan();
                    let at = Vec3::from(l.position);
                    let end = at + direction * l.light.range;
                    let side = (Vec3::ONE - direction.abs()) * reach;
                    if frustum.sees_box(at.min(end - side), at.max(end + side)) {
                        out.push(local(*i, l, direction, angle, size));
                    }
                }
            }
        }
    }
    out.retain(|m| m.view_projection.is_finite() && m.settings.normal_bias.is_finite());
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
fn local(light: usize, l: &LightItem, direction: Vec3, angle: f32, size: u32) -> AtlasMap {
    let range = l.light.range.max(0.01);
    let near = (range * 0.01).max(0.005);
    let view = look_to(Vec3::from(l.position), direction, up(direction));
    let texel = 2.0 * (angle / 2.0).tan() * range * 0.5 / size as f32;
    AtlasMap {
        light_index: light,
        view_projection: perspective(angle, 1.0, near, range) * view,
        settings: ShadowSettings {
            bias: 0.00008,
            normal_bias: texel * 2.0,
            strength: 1.0,
            filter: ShadowFilter::Smooth,
        },
        size,
        reach: Some((l.position.into(), range)),
        others: None,
    }
}

/// Slices the camera's view by distance and fits a square map around each
/// slice. The squares keep their size and move in whole texels, so shadow
/// edges stay still while the camera moves, and many texels at once, so that
/// the maps can be kept for a while.
fn cascades(light: usize, l: &LightItem, view: &SceneView, size: u32, out: &mut Vec<AtlasMap>) {
    let eye = view.eye;
    let inverse = view.steady.inverse();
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
        let radius = (radius * 16.0).ceil() / 16.0 * (1.0 + STEP / 2.0);
        let texel = 2.0 * radius / size as f32;
        let c = rotation.transform_point3(centre);
        let step = (STEP * size as f32 / 2.0 / (1.0 + STEP / 2.0)).floor() * texel;
        let c = (c / step).round() * step;
        let range = 2.0 * radius + REACH;
        // Light space looks along -Z: start `REACH` before the slice.
        let shift = Mat4::from_translation(Vec3::new(-c.x, -c.y, -(c.z + radius + REACH)));
        let projection = orthographic(-radius, radius, -radius, radius, 0.0, range);
        out.push(AtlasMap {
            light_index: light,
            view_projection: projection * shift * rotation,
            settings: ShadowSettings {
                bias: (texel / range).min(0.1),
                normal_bias: texel * 1.5,
                strength: 1.0,
                filter: ShadowFilter::Smooth,
            },
            size,
            reach: None,
            others: None,
        });
    }
}

/// What [`Shadows::prepare`] did.
pub(super) struct Prepared {
    pub commands: CommandBuffer,
    pub stats: ShadowStats,
    pub binding: ShadowBinding,
    /// The maps that are drawn again, for others to draw into as well.
    pub maps: Vec<ShadowMap>,
}

/// The shadow maps, made when a light first needs them.
#[derive(Default)]
pub(super) struct Shadows {
    atlas: Option<ShadowAtlas>,
    sizes: Sizes,
    /// For casters with a shader.
    pub time: f32,
}

impl Shadows {
    /// Draws `casters` into the maps for `lights` that changed. `others`
    /// stands for all else in a map ([`AtlasMap::others`]). `None` if no light
    /// needs a map.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        lights: &[LightItem],
        view: &SceneView,
        quality: ShadowQuality,
        casters: &[ShadowCaster<'_>],
        others: impl Fn(Mat4) -> Option<u64>,
    ) -> GraphicsResult<Option<Prepared>> {
        let config = config(quality);
        if self.atlas.as_ref().is_some_and(|a| a.config() != config) {
            self.release();
        }
        let mut maps = plan(lights, view, &config, &mut self.sizes);
        if maps.is_empty() {
            return Ok(None);
        }
        for map in &mut maps {
            map.others = others(map.view_projection);
        }
        let atlas = match &mut self.atlas {
            Some(atlas) => atlas,
            none => none.insert(ShadowAtlas::new(gpu, config)?),
        };
        atlas.set_time(self.time);
        let prepared = atlas.prepare(gpu, &maps, casters)?;
        let binding = prepared.binding().clone();
        let drawn = prepared.drawn.into_iter().map(|d| ShadowMap {
            light: maps[d.index].light_index,
            view_projection: maps[d.index].view_projection,
            depth: d.depth,
            front: false,
        });
        Ok(Some(Prepared {
            commands: prepared.commands,
            stats: prepared.stats,
            binding,
            maps: drawn.collect(),
        }))
    }

    /// Draws every map again in the next frame.
    pub fn forget(&mut self) {
        if let Some(atlas) = &mut self.atlas {
            atlas.clear();
        }
    }

    pub fn release(&mut self) {
        *self = Self::default();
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
        time: f32,
    ) -> GraphicsResult<(Vec<CommandBuffer>, u64)> {
        if casters.is_empty() {
            let mut encoder = gpu.encoder("clear shadow map");
            encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("clear shadow map"),
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &map.depth.view,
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
        let resolution = map.depth.view.texture().width();
        let fits = |s: &(ShadowRenderState3D, _)| s.0.config().resolution == resolution;
        if !self.state.as_ref().is_some_and(fits) {
            self.release(gpu)?;
            self.state = Some(new_state(gpu, resolution)?);
        }
        let (state, target) = self.state.as_mut().expect("just made");
        let view = ShadowView {
            light_index: map.light,
            view_projection: map.view_projection,
            settings: ShadowSettings::default(),
            casters,
        };
        state.set_time(time);
        let target = target.clone().with_layer(0, map.depth.view.clone());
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

fn new_state(gpu: &Gpu, resolution: u32) -> GraphicsResult<(ShadowRenderState3D, ShadowTarget)> {
    let config = ShadowConfig {
        resolution,
        max_maps: 1,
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
        let view_projection = perspective(1.0, 1.5, 0.1, 500.0) * look_to(eye, forward, Vec3::Y);
        SceneView {
            view_projection,
            steady: view_projection,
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

    fn planned(lights: &[LightItem], view: &SceneView) -> Vec<AtlasMap> {
        plan(lights, view, &AtlasConfig::default(), &mut Sizes::new())
    }

    fn inside(m: &AtlasMap, p: Vec3) -> bool {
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
        let maps = planned(&[sun], &v);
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
        let again = planned(&[sun], &moved);
        for (a, b) in maps.iter().zip(&again) {
            let at = |m: &AtlasMap| m.view_projection.transform_point3(Vec3::ZERO) * 1024.0;
            let d = at(a) - at(b);
            assert!((d.x - d.x.round()).abs() < 0.05, "{d:?}");
            assert!((d.y - d.y.round()).abs() < 0.05, "{d:?}");
        }
    }

    #[test]
    fn a_suns_maps_stay_while_the_camera_walks_a_little() {
        let sun = light(LightKind::Directional, [0.0; 3]);
        let mut changes = [0; CASCADES];
        let mut last = planned(&[sun], &view(Vec3::ZERO, Vec3::NEG_Z));
        for i in 1..=100 {
            let eye = Vec3::X * (i as f32 * 0.05);
            let now = planned(&[sun], &view(eye, Vec3::NEG_Z));
            for (i, (a, b)) in last.iter().zip(&now).enumerate() {
                changes[i] += usize::from(a.view_projection != b.view_projection);
            }
            last = now;
        }
        assert!(changes[0] < 30 && changes[2] <= 3, "{changes:?}");
    }

    #[test]
    fn point_lights_see_all_around() {
        // The light is behind the camera, so the picture shows part of what it
        // lights on every side.
        let v = view(Vec3::ZERO, Vec3::NEG_Z);
        let maps = planned(&[light(LightKind::Point, [0.1, 0.2, -3.0])], &v);
        assert_eq!(maps.len(), 6);
        for d in [Vec3::X, Vec3::NEG_Y, Vec3::ONE, Vec3::new(-1.0, 0.99, 0.2)] {
            let p = Vec3::new(0.1, 0.2, -3.0) + d.normalize() * 4.0;
            assert!(maps.iter().any(|m| inside(m, p)), "{d}");
        }
        // Of one far to the side, only what reaches into the picture counts.
        let maps = planned(&[light(LightKind::Point, [0.0, 0.0, 6.0])], &v);
        assert!(maps.len() < 6, "{}", maps.len());
        let maps = planned(&[light(LightKind::Point, [0.0, 0.0, 60.0])], &v);
        assert!(maps.is_empty());
    }

    #[test]
    fn lamps_that_matter_more_have_sharper_shadows() {
        let v = view(Vec3::ZERO, Vec3::NEG_Z);
        let mut lights: Vec<_> = (0..60)
            .map(|i| light(LightKind::Point, [0.0, 0.0, -8.0 * (60 - i) as f32]))
            .collect();
        lights.push(light(LightKind::Directional, [0.0; 3]));
        let sizes = |lights: &[LightItem]| {
            let mut sizes = vec![0; lights.len()];
            for m in planned(lights, &v) {
                sizes[m.light_index] = m.size;
            }
            sizes
        };
        let now = sizes(&lights);
        // All have some, the nearest the most.
        assert!(now.iter().all(|s| *s > 0), "{now:?}");
        assert!(now.is_sorted(), "{now:?}");
        assert!(now[59] >= 512 && now[60] >= 1024, "{now:?}");
        lights[59].light.shadow_detail = 0.1;
        assert!(sizes(&lights)[59] < now[59]);
        lights[60].light.shadows = false;
        assert_eq!(sizes(&lights)[60], 0);
    }

    #[test]
    fn a_lamp_keeps_its_size_for_small_steps() {
        let mut last = None;
        let mut changes = 0;
        for i in 0..200 {
            // Back and forth around the limit between two.
            let share = 0.25 + (i as f32).sin() * 0.03;
            let now = wanted(share, 2048, last.as_ref());
            changes += i32::from(last.is_some_and(|l| l != now));
            last = Some(now);
        }
        assert!(changes <= 1, "{changes}");
        assert_eq!(wanted(0.05, 2048, Some(&512)), 128);
        assert_eq!(wanted(9.0, 2048, Some(&512)), 2048);
        assert_eq!(wanted(0.0, 2048, None), SMALLEST_MAP);
    }
}
