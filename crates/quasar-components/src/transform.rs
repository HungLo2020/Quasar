//! Transforms and hierarchy propagation.

use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, DMat3, DVec3, Quat, Vec3};
use quasar_runtime::determinism::StableHash;
use quasar_sim::StateHasher;
use serde::{Deserialize, Serialize};

/// Local translation, rotation and scale relative to the parent (or the
/// world for roots). Adding it adds a [`GlobalTransform`]
/// a [`Motion`](crate::Motion) and an [`InLevel`](crate::InLevel).
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(GlobalTransform, crate::motion::Motion, crate::level::InLevel)]
#[serde(default)]
pub struct Transform {
    /// Position.
    pub translation: Vec3,
    /// Orientation.
    pub rotation: Quat,
    /// Scale per axis.
    pub scale: Vec3,
}

impl StableHash for Transform {
    fn stable_hash(&self, h: &mut StateHasher) {
        self.translation.to_array().stable_hash(h);
        self.rotation.to_array().stable_hash(h);
        self.scale.to_array().stable_hash(h);
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// No translation, rotation or scale.
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// A translation.
    pub fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Self {
            translation: Vec3::new(x, y, z),
            ..Self::IDENTITY
        }
    }

    /// A translation.
    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    /// Sets the rotation.
    pub fn with_rotation(mut self, rotation: Quat) -> Self {
        self.rotation = rotation;
        self
    }

    /// Turns it to look at a point: a camera's picture and a sun's light go
    /// there. Straight up or down it takes any direction for up.
    ///
    /// ```
    /// use quasar_components::Transform;
    /// use quasar_math::Vec3;
    /// let camera = Transform::from_xyz(0.0, 5.0, 10.0).looking_at(Vec3::ZERO);
    /// let ahead = camera.rotation * Vec3::NEG_Z;
    /// assert!(ahead.abs_diff_eq(Vec3::new(0.0, -5.0, -10.0).normalize(), 1e-6));
    /// ```
    pub fn looking_at(mut self, point: Vec3) -> Self {
        if let Some(back) = (self.translation - point).try_normalize() {
            let up = if back.y.abs() > 0.9999 {
                Vec3::Z
            } else {
                Vec3::Y
            };
            let right = up.cross(back).normalize();
            let axes = quasar_math::Mat3::from_cols(right, back.cross(right), back);
            self.rotation = Quat::from_mat3(&axes);
        }
        self
    }

    /// Sets the scale.
    pub fn with_scale(mut self, scale: Vec3) -> Self {
        self.scale = scale;
        self
    }

    /// The local matrix.
    pub fn affine(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// The world-space matrix, written by [`propagate_transforms`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Default)]
pub struct GlobalTransform(pub Affine3A);

impl GlobalTransform {
    /// World-space position.
    pub fn translation(&self) -> Vec3 {
        self.0.translation.into()
    }

    /// Where a point in world space is in local space, exactly also when
    /// this is very far from the point.
    pub fn to_local(&self, point: Vec3) -> DVec3 {
        let turn = DMat3::from_cols(
            self.0.matrix3.x_axis.as_dvec3(),
            self.0.matrix3.y_axis.as_dvec3(),
            self.0.matrix3.z_axis.as_dvec3(),
        );
        turn.inverse() * (point.as_dvec3() - self.translation().as_dvec3())
    }

    /// Which way it looks: where a camera's picture is, along -Z.
    pub fn forward(&self) -> Vec3 {
        self.0
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or(Vec3::NEG_Z)
    }

    /// Transforms a point from local to world space.
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.0.transform_point3(point)
    }
}

/// Recomputes every [`GlobalTransform`] from the roots down, children in
/// their `Children` order, so results never depend on archetype layout.
/// Entities whose parent has no transform are treated as roots.
/// First, every [`WorldPosition`](crate::WorldPosition) and its `Transform`
/// catch up with each other.
pub fn propagate_transforms(world: &mut World) {
    crate::position::sync(world);
    propagate(world);
}

pub(crate) fn propagate(world: &mut World) {
    let mut roots = world.query_filtered::<(Entity, &Transform), Without<ChildOf>>();
    let mut orphans = world.query::<(Entity, &Transform, &ChildOf)>();
    let mut stack: Vec<(Entity, Affine3A)> = roots
        .iter(world)
        .map(|(e, t)| (e, t.affine()))
        .chain(
            orphans
                .iter(world)
                .filter(|(_, _, p)| world.get::<Transform>(p.parent()).is_none())
                .map(|(e, t, _)| (e, t.affine())),
        )
        .collect();
    // Roots in entity order for a reproducible traversal.
    stack.sort_by_key(|(e, _)| std::cmp::Reverse(e.to_bits()));
    while let Some((entity, global)) = stack.pop() {
        if let Some(mut g) = world.get_mut::<GlobalTransform>(entity)
            && g.0 != global
        {
            g.0 = global;
        }
        let Some(children) = world.get::<Children>(entity) else {
            continue;
        };
        let children: Vec<Entity> = children.iter().collect();
        for child in children.into_iter().rev() {
            if let Some(t) = world.get::<Transform>(child) {
                stack.push((child, global * t.affine()));
            }
        }
    }
}
