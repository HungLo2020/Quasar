//! What [`super::blocks`] is where there are no block worlds: in 2D, and
//! without the `voxel` feature.
use super::RayHit;
use quasar_components::InLevel;
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use std::collections::BTreeSet;

#[allow(dead_code)]
pub(super) struct Mover {
    pub entity: Entity,
    pub center: Vec3,
    pub min: Vec3,
    pub max: Vec3,
}

pub(super) struct Style;

#[derive(Default)]
pub(super) struct Blocks;

impl Blocks {
    pub fn is_needed(&self, _: &mut World) -> bool {
        false
    }

    pub fn follow<S>(
        &mut self,
        _: &mut World,
        _: InLevel,
        _: &mut S,
        _: &Style,
        _: &[Mover],
    ) -> BTreeSet<Entity> {
        BTreeSet::new()
    }

    pub fn shift(&mut self, _: Vec3) {}

    pub fn contains(&self, _: Entity) -> bool {
        false
    }

    pub fn cast_ray(&self, _: Vec3, _: Vec3, _: f32, _: &dyn Fn(Entity) -> bool) -> Option<RayHit> {
        None
    }

    pub fn within(&self, _: Vec3, _: f32) -> impl Iterator<Item = Entity> + '_ {
        std::iter::empty()
    }

    pub fn within_box(&self, _: Vec3, _: Vec3, _: Quat) -> impl Iterator<Item = Entity> + '_ {
        std::iter::empty()
    }
}
