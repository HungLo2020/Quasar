//! Cameras that keep up with what moves.
use super::{Physics, PhysicsSystems, global};
use quasar_components::physics::{Body, Character};
use quasar_components::vehicle::{ChaseCamera, Sitting, Vehicle};
use quasar_components::{InLevel, Transform, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Quat, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, PostTick};

pub(super) fn add(app: &mut App) {
    app.add_systems(
        PostTick,
        chase.after(PhysicsSystems).before(propagate_transforms),
    );
    let mut types = app.world_mut().get_resource_or_init::<TypeRegistry>();
    types
        .register_component::<ChaseCamera>()
        .with_default::<ChaseCamera>();
}

/// Puts an entity somewhere in the world, whatever its parent is.
pub(super) fn put(world: &mut World, entity: Entity, at: Vec3, turn: Quat) {
    let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
    let base = parent.map_or(Affine3A::IDENTITY, |p| global(world, p));
    let (_, above, _) = base.to_scale_rotation_translation();
    let (at, turn) = (
        base.inverse().transform_point3(at),
        (above.inverse() * turn).normalize(),
    );
    if at.is_finite()
        && turn.is_finite()
        && let Some(mut t) = world.get_mut::<Transform>(entity)
    {
        let (translation, rotation) = (at, turn);
        t.set_if_neq(Transform {
            translation,
            rotation,
            ..*t
        });
    }
}

/// What a camera remembers from tick to tick.
#[derive(Component, Clone, Copy)]
struct Chasing {
    behind: Vec3,
    height: f32,
}

/// Moves the cameras after what they follow.
pub(super) fn chase(world: &mut World) {
    let dt = world.resource::<Clock>().step_duration().as_secs_f32();
    let mut all = world.query::<(Entity, &ChaseCamera, Option<&Chasing>)>();
    let all: Vec<_> = all
        .iter(world)
        .map(|(e, c, n)| (e, *c, n.copied()))
        .collect();
    for (entity, camera, before) in all {
        let up = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
        let above: Vec<Entity> = std::iter::successors(up(&entity), up).collect();
        let moves = |e: &&Entity| {
            let e = world.entity(**e);
            e.contains::<Vehicle>() || e.contains::<Body>() || e.contains::<Character>()
        };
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
        let (way, turn) = camera.view(behind);
        let far = way.length();
        let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
        // What it follows, and what that sits on, are not in the way.
        let mut mount = vec![target];
        if let Some(Sitting(seat)) = world.get::<Sitting>(target) {
            let carrier = std::iter::successors(Some(*seat), up).find(|e| moves(&e));
            mount.extend([Some(*seat), carrier].into_iter().flatten());
        }
        let hit = world.resource::<Physics>().level(level).and_then(|p| {
            let own = |e: Entity| {
                let mut chain = std::iter::successors(Some(e), up);
                world.get::<Sitting>(e).is_none() && !chain.any(|e| mount.contains(&e))
            };
            p.cast_ray_where(look, way.normalize_or(Vec3::Y), far + 0.3, own)
        });
        let far = hit.map_or(far, |h| (h.distance - 0.3).clamp(0.2, far));
        let eye = look + way.normalize_or(Vec3::Y) * far;
        put(world, entity, eye, turn);
        world.entity_mut(entity).insert(Chasing { behind, height });
    }
}
