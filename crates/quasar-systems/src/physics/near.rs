//! What ground is made for near the things that move, in 3D.
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_physics::rapier3d::dynamics::CoefficientCombineRule;
use quasar_physics::rapier3d::geometry::{
    ActiveCollisionTypes, ColliderBuilder, InteractionGroups, SharedShape,
};

/// Something that moves, as large as everything it may reach in this tick.
#[allow(dead_code)] // Without voxel worlds and landscapes nothing asks.
pub(super) struct Mover {
    pub entity: Entity,
    pub center: Vec3,
    pub min: Vec3,
    pub max: Vec3,
    /// It rests. Its size may be missing then, where it is known already.
    pub asleep: bool,
}

/// How all ground feels.
pub(super) struct Style {
    pub friction: f32,
    pub friction_rule: CoefficientCombineRule,
    pub bounce: f32,
    pub bounce_rule: CoefficientCombineRule,
    pub groups: InteractionGroups,
    pub types: ActiveCollisionTypes,
}

impl Style {
    /// A collider of `entity` that feels like this.
    #[cfg_attr(not(any(feature = "voxel", feature = "terrain")), allow(dead_code))]
    pub fn collider(&self, shape: SharedShape, entity: Entity) -> ColliderBuilder {
        ColliderBuilder::new(shape)
            .friction(self.friction)
            .friction_combine_rule(self.friction_rule)
            .restitution(self.bounce)
            .restitution_combine_rule(self.bounce_rule)
            .collision_groups(self.groups)
            .active_collision_types(self.types)
            .user_data(u128::from(entity.to_bits()))
    }
}
