//! Who sits on a [`Seat`].
use super::{Gone, Physics, PhysicsSystems, global, gravity_of};
use quasar_components::level::move_to_level;
use quasar_components::physics::{Body, BodyKind, CharacterState, Collider, ColliderShape};
use quasar_components::physics::{Character, Velocity};
use quasar_components::{InLevel, Seat, Sitting, Transform, VoxelWorld, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Quat, Vec3};
use quasar_physics::seat::{Leaving, Left, Surroundings};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, PostTick};

pub(super) fn add(app: &mut App) {
    app.add_systems(
        PostTick,
        carry.after(PhysicsSystems).before(propagate_transforms),
    );
    let world = app.world_mut();
    world
        .get_resource_or_init::<TypeRegistry>()
        .register_component::<Seat>()
        .with_default::<Seat>();
    world.add_observer(|t: On<Add<Sitting>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
    world.add_observer(
        |t: On<Remove<Sitting>>, mut gone: ResMut<Gone>, mut commands: Commands| {
            gone.0.push(t.entity);
            let entity = t.entity;
            commands.queue(move |world: &mut World| get_out(world, entity));
        },
    );
}

/// Where someone sat last, to get out from there, also when it is gone.
#[derive(Component, Clone, Copy, PartialEq)]
struct Sat {
    on: Entity,
    seat: Seat,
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

/// Moves everyone along with their seat.
pub(super) fn carry(world: &mut World, all: &mut QueryState<(Entity, &Sitting)>) {
    let all: Vec<_> = all.iter(world).map(|(e, s)| (e, s.0)).collect();
    for (entity, on) in all {
        let Some(seat) = world.get::<Seat>(on).copied() else {
            world.entity_mut(entity).remove::<Sitting>();
            continue;
        };
        let (_, turn, mut at) = global(world, on).to_scale_rotation_translation();
        if world.resource::<Physics>().is_flat() {
            // Z is only the drawing order.
            at.z = global(world, entity).translation.z;
        }
        let level = world.get::<InLevel>(on).copied().unwrap_or_default();
        if world.get::<InLevel>(entity).is_some_and(|l| *l != level) {
            let scale = world
                .get::<Transform>(entity)
                .map_or(Vec3::ONE, |t| t.scale);
            let there = Transform {
                translation: at,
                rotation: turn,
                scale,
            };
            move_to_level(world, entity, level, there);
        }
        put(world, entity, at, turn);
        let sat = Sat { on, seat };
        if world.get::<Sat>(entity) != Some(&sat) {
            world.entity_mut(entity).insert(sat);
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

/// What is around who gets out.
struct Around<'a> {
    world: &'a World,
    physics: &'a Physics,
    who: Entity,
    /// The bodies the seat is on that they can get out through.
    doors: Vec<Entity>,
}

impl Surroundings for Around<'_> {
    fn clear(&self, from: Vec3, way: Vec3, far: f32) -> f32 {
        let others = |e| e != self.who && !self.doors.contains(&e);
        let hit = self.physics.cast_ray_where(from, way, far, others);
        hit.map_or(far, |h| h.distance)
    }

    fn ground(&self, from: Vec3, far: f32) -> Option<f32> {
        let others = |e| e != self.who;
        let hit = self.physics.cast_ray_where(from, Vec3::NEG_Y, far, others);
        hit.map(|h| h.distance)
    }

    fn fits(&self, center: Vec3, half: Vec3, turn: Quat) -> bool {
        let trigger = |e| self.world.get::<Collider>(e).is_some_and(|c| c.trigger);
        let found = self.physics.within_box(center, half, turn);
        found.into_iter().all(|e| e == self.who || trigger(e))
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
    let Some(Sat { on, seat }) = it.take::<Sat>() else {
        return;
    };
    // Where they are is where the seat was.
    let from = world.get_entity(on).map_or(entity, |_| on);
    let (_, turn, at) = global(world, from).to_scale_rotation_translation();
    let (radius, half_height) = size(world.get::<Collider>(entity));
    let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
    let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
    let bodies: Vec<Entity> = std::iter::successors(Some(from), above)
        .filter(|e| *e != entity && world.get::<Body>(*e).is_some())
        .collect();
    // A car has doors. The walls of a house or of a ship made of blocks are
    // walls.
    let has_doors = |e: &Entity| {
        let moves = |b: &Body| b.kind != BodyKind::Static;
        // The blocks may be a node below the body.
        let below = world.get::<Children>(*e).into_iter().flatten().copied();
        let mut own = std::iter::once(*e).chain(below);
        world.get::<Body>(*e).is_some_and(moves)
            && own.all(|e| world.get::<VoxelWorld>(e).is_none())
    };
    let doors = bodies.iter().copied().filter(has_doors).collect();
    let all = world.resource::<Physics>();
    let leaving = Leaving {
        seat: at,
        turn,
        exit: Vec3::from_array(seat.exit),
        radius,
        half_height,
        falls: gravity_of(world, level) != Vec3::ZERO
            && world
                .get::<Character>(entity)
                .is_none_or(|c| c.gravity != 0.0),
    };
    let Some(physics) = all.level(level) else {
        return;
    };
    let mut left: Left = leaving.find(&Around {
        world,
        physics,
        who: entity,
        doors,
    });
    if physics.is_flat() {
        left.at.z = global(world, entity).translation.z;
    }
    // They are as fast as what they sat on, or it would leave them behind.
    let speed = bodies.first().and_then(|e| {
        let velocity = world.get::<Velocity>(*e)?;
        let arm = left.at - physics.center_of_mass(*e)?;
        let spin = velocity.angular * (std::f32::consts::PI / 180.0);
        Some(velocity.linear + spin.cross(arm))
    });
    put(world, entity, left.at, left.turn);
    if let Some(mut state) = world.get_mut::<CharacterState>(entity) {
        *state = CharacterState {
            on_ground: left.on_ground,
            carried: speed.unwrap_or_default(),
            on: bodies.first().copied(),
            ..CharacterState::default()
        };
    }
}
