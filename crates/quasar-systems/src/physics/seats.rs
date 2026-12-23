//! Who sits on a [`Seat`], and cameras that stay behind what moves.
use super::{Gone, Physics, PhysicsSystems, global};
use quasar_components::physics::{Body, Collider, ColliderShape};
use quasar_components::vehicle::{ChaseCamera, Seat, Sitting, Vehicle, Wheel};
use quasar_components::{InLevel, Transform, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Quat, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, PostTick};

pub(super) fn add(app: &mut App) {
    app.add_systems(
        PostTick,
        (carry, chase)
            .chain()
            .after(PhysicsSystems)
            .before(propagate_transforms),
    );
    let world = app.world_mut();
    world
        .get_resource_or_init::<TypeRegistry>()
        .register_component::<Vehicle>()
        .with_default::<Vehicle>()
        .register_component::<Wheel>()
        .with_default::<Wheel>()
        .register_component::<Seat>()
        .with_default::<Seat>()
        .register_component::<ChaseCamera>()
        .with_default::<ChaseCamera>();
    world.add_observer(|t: On<Add<Sitting>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
    world.add_observer(
        |t: On<Remove<Sitting>>, mut gone: ResMut<Gone>, mut commands: Commands| {
            gone.0.push(t.entity);
            let entity = t.entity;
            commands.queue(move |world: &mut World| get_out(world, entity));
        },
    );
}

/// Where someone sat last, to get out from there.
#[derive(Component, Clone, Copy)]
struct Sat(Entity);

/// Puts an entity somewhere in the world, whatever its parent is.
fn put(world: &mut World, entity: Entity, at: Vec3, turn: Quat) {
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

/// Moves everyone along with their seat.
fn carry(world: &mut World) {
    let mut all = world.query::<(Entity, &Sitting)>();
    let all: Vec<_> = all.iter(world).map(|(e, s)| (e, s.0)).collect();
    for (entity, seat) in all {
        if world.get::<Seat>(seat).is_none() {
            world.entity_mut(entity).remove::<Sitting>();
            continue;
        }
        let (_, turn, at) = global(world, seat).to_scale_rotation_translation();
        put(world, entity, at, turn);
        if world.get::<Sat>(entity).is_none_or(|s| s.0 != seat) {
            world.entity_mut(entity).insert(Sat(seat));
        }
    }
}

/// How wide someone is, and how high they are above their feet.
fn size(collider: Option<&Collider>) -> (f32, f32) {
    match collider.map(|c| &c.shape) {
        Some(ColliderShape::Capsule { radius, height }) => (*radius, height / 2.0),
        Some(ColliderShape::Cylinder { radius, height }) => (*radius, height / 2.0),
        Some(ColliderShape::Sphere { radius }) => (*radius, *radius),
        Some(ColliderShape::Box { size }) => (size[0].max(size[2]) / 2.0, size[1] / 2.0),
        _ => (0.4, 0.9),
    }
}

/// Puts someone who sat beside the seat, upright, where there is room.
fn get_out(world: &mut World, entity: Entity) {
    let Ok(mut it) = world.get_entity_mut(entity) else {
        return;
    };
    // They may have changed seats, or never sat down.
    if it.contains::<Sitting>() {
        return;
    }
    let Some(seat) = it.take::<Sat>().map(|s| s.0) else {
        return;
    };
    let Some(exit) = world.get::<Seat>(seat).map(|s| Vec3::from_array(s.exit)) else {
        return;
    };
    let from = global(world, seat);
    let (_, turn, at) = from.to_scale_rotation_translation();
    let ahead = turn * Vec3::NEG_Z;
    let upright = Quat::from_rotation_y((-ahead.x).atan2(-ahead.z));
    let (wide, high) = size(world.get::<Collider>(entity));
    let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
    let mut to = at + Vec3::Y * (high * 2.0 + 1.0);
    if let Some(physics) = world.resource::<Physics>().level(level) {
        let others = |e: Entity| e != entity;
        let mirrored = Vec3::new(-exit.x, exit.y, exit.z);
        let behind = Vec3::new(0.0, exit.y, exit.x.abs().max(exit.z.abs()) * 1.5);
        let place = [exit, mirrored, behind].into_iter().find_map(|exit| {
            let exit = at + upright * exit;
            // Down onto the ground there, from as high as the seat.
            let hit =
                physics.cast_ray_where(exit + Vec3::Y * high, Vec3::NEG_Y, high * 8.0, others);
            let ground = hit.map_or(exit.y - high, |h| h.point.y);
            let place = Vec3::new(exit.x, ground + high + 0.05, exit.z);
            let half = Vec3::new(wide, (high - 0.1).max(0.05), wide);
            let free = physics
                .within_box(place + Vec3::Y * 0.1, half, upright)
                .into_iter()
                .all(|e| e == entity || world.get::<Collider>(e).is_some_and(|c| c.trigger));
            free.then_some(place)
        });
        if let Some(place) = place {
            to = place;
        }
    }
    put(world, entity, to, upright);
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
