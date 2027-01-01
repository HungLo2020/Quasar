//! What [`super::blocks`], [`super::lands`] and vehicles are where there are none: in 2D,
//! and without the features `voxel`, `terrain` and `vehicles`.
use super::{BodyOf, RayHit};
use quasar_components::InLevel;
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use std::collections::BTreeSet;

#[cfg(feature = "physics-2d")]
#[allow(dead_code)]
pub(super) struct Mover {
    pub id: Entity,
    pub body: Option<quasar_physics::rapier2d::dynamics::RigidBodyHandle>,
    pub is_box: bool,
    pub way: Vec3,
    pub center: Vec3,
    pub min: Vec3,
    pub max: Vec3,
    pub reach: Vec3,
    pub asleep: bool,
}

#[cfg(feature = "physics-2d")]
pub(super) struct Style;

/// What [`Blocks::update`] asks for.
#[derive(Default)]
#[allow(dead_code)]
pub(super) struct Followed {
    pub held: BTreeSet<Entity>,
    pub wake: BTreeSet<Entity>,
    pub weigh: BTreeSet<Entity>,
}

#[derive(Default)]
pub(super) struct Blocks;

#[allow(dead_code)]
impl Blocks {
    pub fn bounds<C, B>(_: &C) -> Option<B> {
        None
    }

    pub fn is_needed(&self, _: &mut World) -> bool {
        false
    }

    pub fn follow<S, T, M>(
        &mut self,
        _: &mut World,
        _: InLevel,
        _: &mut S,
        _: &T,
        _: &[M],
    ) -> BTreeSet<Entity> {
        BTreeSet::new()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update<S, T, M, H>(
        &mut self,
        _: &mut World,
        _: InLevel,
        _: &mut S,
        _: &T,
        _: &[M],
        _: BodyOf<H>,
    ) -> Followed {
        Followed::default()
    }

    pub fn hand_over<M>(&mut self, _: &mut Self, _: Entity, _: &M) {}

    pub fn knows(&self, _: Entity) -> bool {
        true
    }

    pub fn mass(&self, _: Entity) -> f32 {
        0.0
    }

    pub fn weigh<W, B, C>(&self, _: Entity, _: f32, _: f32, _: W, _: &mut B, _: &C) -> bool {
        false
    }

    pub fn settle<B>(&mut self, _: &B) {}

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

/// There are no wheels in 2D.
#[cfg(any(feature = "physics-2d", not(feature = "vehicles")))]
#[derive(Default)]
pub(super) struct Vehicles;

#[cfg(any(feature = "physics-2d", not(feature = "vehicles")))]
impl Vehicles {
    pub fn follow<H>(
        &mut self,
        _: &mut World,
        _: InLevel,
        _: impl Fn(Entity) -> Option<H>,
    ) -> Vec<Entity> {
        Vec::new()
    }

    pub fn weight<M>(&self, _: Entity) -> Option<M> {
        None
    }

    pub fn hand_over<M>(&mut self, _: &mut Self, _: Entity, _: &M) {}

    pub fn reach(&self, _: Entity) -> f32 {
        0.0
    }

    pub fn step<R>(&mut self, _: R, _: f32) {}

    pub fn write(&mut self, _: &mut World) {}
}
