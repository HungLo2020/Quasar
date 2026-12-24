//! Cameras that stay behind what moves.
use super::seats::put;
use super::{Physics, PhysicsSystems, global};
use quasar_components::physics::Body;
use quasar_components::vehicle::{ChaseCamera, Vehicle};
use quasar_components::{InLevel, Sitting, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, PostTick};

pub(super) fn add(app: &mut App) {
    app.add_systems(
        PostTick,
        chase.after(PhysicsSystems).before(propagate_transforms),
    );
    app.world_mut()
        .get_resource_or_init::<TypeRegistry>()
        .register_component::<ChaseCamera>()
        .with_default::<ChaseCamera>();
}

/// What a camera remembers from tick to tick.
#[derive(Component, Clone, Copy)]
struct Chasing {
    behind: Vec3,
    height: f32,
}

/// Moves the cameras after what they follow.
fn chase(world: &mut World) {
    let dt = world.resource::<Clock>().step_duration().as_secs_f32();
    let mut all = world.query::<(Entity, &ChaseCamera, Option<&Chasing>)>();
    let all: Vec<_> = all
        .iter(world)
        .map(|(e, c, n)| (e, *c, n.copied()))
        .collect();
    for (entity, camera, before) in all {
        let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
        let above: Vec<Entity> = std::iter::successors(above(&entity), above).collect();
        let moves =
            |e: &&Entity| world.get::<Vehicle>(**e).is_some() || world.get::<Body>(**e).is_some();
        let Some(target) = above.iter().find(moves).or(above.first()).copied() else {
            continue;
        };
        let (_, turn, at) = global(world, target).to_scale_rotation_translation();
        let back = turn * Vec3::Z;
        let back = Vec3::new(back.x, 0.0, back.z);
        // Standing on its nose it has no behind.
        let old = before.map(|b| b.behind);
        let back = match back.length() > 0.2 {
            true => back.normalize(),
            false => old.unwrap_or(Vec3::Z),
        };
        let part = quasar_math::damp_factor(camera.speed, dt);
        let behind = old.map_or(back, |old| {
            // Around, and not through.
            let off = old
                .x
                .mul_add(back.z, -(old.z * back.x))
                .atan2(old.dot(back));
            Quat::from_rotation_y(-off * part) * old
        });
        let height = before.map_or(at.y, |b| {
            let height = b.height + (at.y - b.height) * part.max(0.2);
            height.clamp(at.y - 3.0, at.y + 3.0)
        });
        let look = Vec3::new(at.x, height + camera.look_up, at.z);
        let eye = Vec3::new(at.x, height + camera.height, at.z) + behind * camera.distance;
        let way = eye - look;
        let far = way.length();
        let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
        let hit = world.resource::<Physics>().level(level).and_then(|p| {
            let own = |e: Entity| e != target && world.get::<Sitting>(e).is_none();
            p.cast_ray_where(look, way.normalize_or(Vec3::Y), far + 0.3, own)
        });
        let far = hit.map_or(far, |h| (h.distance - 0.3).clamp(0.2, far));
        let eye = look + way.normalize_or(Vec3::Y) * far;
        let flat = Vec3::new(way.x, 0.0, way.z).length();
        let turn =
            Quat::from_rotation_y(way.x.atan2(way.z)) * Quat::from_rotation_x(-way.y.atan2(flat));
        put(world, entity, eye, turn);
        world.entity_mut(entity).insert(Chasing { behind, height });
    }
}
