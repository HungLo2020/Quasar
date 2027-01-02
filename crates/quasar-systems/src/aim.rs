//! Things that turn to look at something: [`AimPlugin`] turns every
//! [`AimMount`] with an [`AimAt`]. The physics and the standard renderer add
//! it.
pub use quasar_components::{AimAt, AimBarrel, AimMount, AimTarget, Aimed};

use crate::global;
use quasar_components::{InLevel, Motion, Transform, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3, lead};
use quasar_runtime::{App, Clock, Plugin, PostTick};

/// Turns [`AimMount`]s after every tick.
pub struct AimPlugin;

/// The systems that turn mounts, in `PostTick` after physics.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AimSystems;

impl Plugin for AimPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostTick,
            aim.in_set(AimSystems).before(propagate_transforms),
        );
        #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
        app.configure_sets(PostTick, AimSystems.after(crate::physics::PhysicsSystems));
    }
}

/// Where the target was from the mount in the last tick, for its speed. As
/// both are seen from each other, moving the origin of the world changes
/// nothing.
#[derive(Component, Clone, Copy)]
struct Seen {
    target: AimTarget,
    at: Vec3,
    velocity: Vec3,
    jumps: u8,
}

fn aim(world: &mut World) {
    let mut all = world.query::<(Entity, &AimAt, &AimMount)>();
    let all: Vec<_> = all.iter(world).map(|(e, at, m)| (e, *at, *m)).collect();
    // Those whose `AimAt` was removed.
    let mut idle = world.query_filtered::<(Entity, &mut Aimed), Without<AimAt>>();
    for (_, mut aimed) in idle.iter_mut(world) {
        aimed.set_if_neq(Aimed::default());
    }
    if all.is_empty() {
        return;
    }
    let seconds = world.resource::<Clock>().step_duration().as_secs_f32();
    let mut barrels = Vec::new();
    for (entity, at, mut mount) in all {
        let before = mount;
        barrels.clear();
        find_barrels(world, entity, &mut barrels);
        let base = world.get::<ChildOf>(entity).map_or(Quat::IDENTITY, |up| {
            global(world, up.parent()).to_scale_rotation_translation().1
        });
        let eye = global(world, *barrels.first().unwrap_or(&entity)).translation;
        let way = match at.target {
            AimTarget::Direction(way) => Some(way),
            AimTarget::Point(point) => Some(point - Vec3::from(eye)),
            AimTarget::Entity(target) => {
                let level = |e| world.get::<InLevel>(e).copied().unwrap_or_default();
                let there = world.get::<Transform>(target).is_some();
                (there && level(target) == level(entity))
                    .then(|| (global(world, target).translation - eye).into())
            }
        };
        let mut aimed = Aimed::default();
        if let Some(mut way) = way {
            let mut can_hit = true;
            if let Some(shot) = at.shot
                && !matches!(at.target, AimTarget::Direction(_))
            {
                let velocity = velocity(world, entity, at.target, seconds);
                let found = lead(way, velocity, &shot);
                can_hit = found.is_some();
                if let Some(found) = found {
                    way = found.direction;
                    aimed.time = Some(found.time);
                }
            }
            let aim = mount.step(base, way, seconds);
            aimed.on_target = can_hit && aim.on_target;
            aimed.reachable = can_hit && aim.reachable;
            let (left, up) = (
                Quat::from_rotation_y(aim.yaw),
                Quat::from_rotation_x(aim.pitch),
            );
            let own = if barrels.is_empty() { left * up } else { left };
            turn(world, entity, own);
            for &barrel in &barrels {
                turn(world, barrel, up);
            }
        }
        let mut entity = world.entity_mut(entity);
        if mount != before {
            entity.insert(mount);
        }
        if let Some(mut old) = entity.get_mut::<Aimed>() {
            old.set_if_neq(aimed);
        }
    }
}

fn turn(world: &mut World, entity: Entity, rotation: Quat) {
    if let Some(mut t) = world.get_mut::<Transform>(entity) {
        t.set_if_neq(Transform { rotation, ..*t });
    }
}

/// The barrels below a mount, but not those of a mount on it.
fn find_barrels(world: &World, above: Entity, found: &mut Vec<Entity>) {
    for child in world.get::<Children>(above).into_iter().flatten() {
        if world.get::<AimMount>(*child).is_some() {
            continue;
        }
        if world.get::<AimBarrel>(*child).is_some() {
            found.push(*child);
        } else {
            find_barrels(world, *child, found);
        }
    }
}

/// How fast the target moves as seen from the mount, by where both were a
/// tick ago.
fn velocity(world: &mut World, mount: Entity, target: AimTarget, seconds: f32) -> Vec3 {
    let other = match target {
        AimTarget::Entity(e) => Some(e),
        _ => None,
    };
    let place = |e| Vec3::from(global(world, e).translation);
    let to = match target {
        AimTarget::Point(point) => point,
        _ => other.map_or(Vec3::ZERO, place),
    };
    let at = to - place(mount);
    // What is above them may jump as well, and takes them along.
    let jumps = [Some(mount), other]
        .into_iter()
        .flatten()
        .flat_map(|e| {
            std::iter::successors(Some(e), |e| world.get::<ChildOf>(*e).map(ChildOf::parent))
        })
        .filter_map(|e| world.get::<Motion>(e))
        .fold(0, |sum: u8, motion| sum.wrapping_add(motion.jumps()));
    let before = world
        .get::<Seen>(mount)
        .filter(|s| match (s.target, target) {
            // A point that moves is still the same target.
            (AimTarget::Point(_), AimTarget::Point(_)) => true,
            (before, now) => before == now,
        });
    let velocity = match before {
        Some(s) if s.jumps == jumps => (at - s.at) / seconds,
        Some(s) => s.velocity,
        None => Vec3::ZERO,
    };
    world.entity_mut(mount).insert(Seen {
        target,
        at,
        velocity,
        jumps,
    });
    velocity
}
