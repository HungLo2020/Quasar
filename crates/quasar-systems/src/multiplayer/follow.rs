//! The smooth movement of `quasar-replicate`, on entities.
use super::wire::{Moved, Place};
use super::{host::is_in_the_open, level_of};
use quasar_components::{Motion, Origins, Transform};
use quasar_ecs::prelude::*;
use quasar_math::DVec3;
use quasar_replicate::Correction;

/// The way of a copy (on every one that the host said something about).
#[derive(Component, Debug, Default)]
pub struct Following(pub quasar_replicate::Following);

/// Our own player, who doesn't wait for the host.
#[derive(Component, Debug, Default)]
pub struct Predicted(pub quasar_replicate::SmoothPrediction);

pub fn to_place(at: &Transform) -> Place {
    Place {
        translation: at.translation,
        rotation: at.rotation,
        scale: at.scale,
    }
}

pub fn from_place(at: &Place) -> Transform {
    Transform {
        translation: at.translation,
        rotation: at.rotation,
        scale: at.scale,
    }
}

/// Puts an entity at a place in its level, or relative to what it hangs on.
/// The rest is as in `turned`.
pub fn put(world: &mut World, entity: Entity, place: DVec3, turned: Transform) {
    let translation = match world.get_resource::<Origins>() {
        Some(origins) if is_in_the_open(world, entity) => {
            origins.to_local(level_of(world, entity), place)
        }
        _ => place.as_vec3(),
    };
    let to = Transform {
        translation,
        ..turned
    };
    if world.get::<Transform>(entity) != Some(&to) {
        world.entity_mut(entity).insert(to);
    }
}

/// Notes where our player got in `tick`.
pub fn note(world: &mut World, entity: Entity, tick: u32) {
    let Some(at) = world.get::<Transform>(entity).map(|t| t.translation) else {
        return;
    };
    let place = match world.get_resource::<Origins>() {
        Some(origins) if is_in_the_open(world, entity) => {
            origins.to_world(level_of(world, entity), at)
        }
        _ => at.as_dvec3(),
    };
    if let Some(mut own) = world.get_mut::<Predicted>(entity) {
        own.0.note(tick, place);
    }
}

/// The host has our player at `place`, after our input of the tick `used`.
pub fn correct(world: &mut World, entity: Entity, used: u32, place: DVec3, moved: &Moved) {
    let own = world.get_mut::<Predicted>(entity);
    match own.and_then(|mut own| own.0.correct(used, place, moved.jumps)) {
        Some(Correction::There) => {
            put(world, entity, place, from_place(&moved.at));
            jump(world, entity);
        }
        Some(Correction::By(step)) => {
            if let Some(mut at) = world.get_mut::<Transform>(entity) {
                at.translation += step.as_vec3();
            }
        }
        None => {}
    }
}

pub fn jump(world: &mut World, entity: Entity) {
    if let Some(mut motion) = world.get_mut::<Motion>(entity) {
        motion.jump();
    }
}
