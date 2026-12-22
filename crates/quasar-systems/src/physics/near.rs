//! What ground is made for near the things that move, in 3D.
use quasar_ecs::prelude::*;
use quasar_physics::rapier3d::dynamics::CoefficientCombineRule;
use quasar_physics::rapier3d::geometry::{
    ActiveCollisionTypes, ColliderBuilder, InteractionGroups, SharedShape,
};

/// Something that moves near the ground.
pub(super) type Mover = quasar_physics::dim3::Mover<Entity>;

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
