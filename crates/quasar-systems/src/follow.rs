//! 2D cameras that keep up with what they are in: [`FollowCameraPlugin`]
//! moves every [`FollowCamera`]. The standard renderer adds it.
pub use quasar_components::FollowCamera;

use crate::global;
use quasar_components::{
    Camera, CameraPicture, InLevel, Motion, Projection, Transform, propagate_transforms,
};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_runtime::{App, Clock, Plugin, PostTick, WindowSize};

#[cfg(feature = "tilemap")]
mod maps;

/// Moves [`FollowCamera`]s after every tick.
pub struct FollowCameraPlugin;

/// Where the camera is, and how often what it follows had jumped.
#[derive(Component, Clone, Copy)]
struct Following {
    at: [f32; 2],
    jumps: u8,
}

/// The systems that move cameras, in `PostTick` after physics.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FollowSystems;

impl Plugin for FollowCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostTick,
            follow.in_set(FollowSystems).before(propagate_transforms),
        );
        #[cfg(feature = "tilemap")]
        app.init_resource::<maps::Extents>();
        #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
        app.configure_sets(
            PostTick,
            FollowSystems.after(crate::physics::PhysicsSystems),
        );
    }
}

#[cfg_attr(not(feature = "tilemap"), allow(unused_variables))]
fn follow(world: &mut World) {
    let mut all = world.query::<(
        Entity,
        &FollowCamera,
        Option<(&Camera, Option<&CameraPicture>)>,
        &ChildOf,
        Option<&InLevel>,
        Option<&Following>,
    )>();
    let all: Vec<_> = all
        .iter(world)
        .map(|(e, f, c, above, level, before)| {
            let level = level.copied().unwrap_or_default();
            let lens = c.map(|(c, p)| (c.projection, p.map(CameraPicture::pixels)));
            (e, *f, lens, above.parent(), level, before.copied())
        })
        .collect();
    if all.is_empty() {
        return;
    }
    let seconds = world.resource::<Clock>().step_duration().as_secs_f32();
    let window = world.get_resource::<WindowSize>().copied();
    let shape = match window {
        Some(w) if w.width > 0 && w.height > 0 => w.width as f32 / w.height as f32,
        _ => 16.0 / 9.0,
    };
    for (entity, camera, lens, target, level, before) in all {
        let view = match lens {
            Some((Projection::Orthographic { height, .. }, picture)) => {
                let shape = match picture {
                    Some([w, h]) => w.max(1) as f32 / h.max(1) as f32,
                    None => shape,
                };
                [height * shape, height]
            }
            _ => [0.0; 2],
        };
        let [left, bottom, width, height] = camera.area;
        let own = width > 0.0 && height > 0.0;
        let area = match (own, camera.inside_maps) {
            (true, _) => Some([left, bottom, left + width, bottom + height]),
            #[cfg(feature = "tilemap")]
            (false, true) => maps::around(world, level).map(|[l, b, r, t]| {
                let top = if camera.open_sky { f32::MAX } else { t };
                [l, b, r, top]
            }),
            _ => None,
        };
        let above = global(world, target);
        let at = above.translation;
        let jumps = world.get::<Motion>(target).map_or(0, Motion::jumps);
        let now = before.filter(|b| b.jumps == jumps).map(|b| b.at);
        let at = camera.step(now, [at.x, at.y], view, area, seconds);
        world.entity_mut(entity).insert(Following { at, jumps });
        let old = global(world, entity).translation;
        let new = above
            .inverse()
            .transform_point3(Vec3::new(at[0], at[1], old.z));
        if new.is_finite()
            && let Some(mut t) = world.get_mut::<Transform>(entity)
        {
            t.set_if_neq(Transform {
                translation: new,
                ..*t
            });
            if now.is_none()
                && let Some(mut motion) = world.get_mut::<Motion>(entity)
            {
                motion.jump();
            }
        }
    }
}
