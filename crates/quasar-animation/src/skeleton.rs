use crate::error::finite;
use crate::{AnimationError, AnimationResult, Pose, Value};
use std::collections::BTreeSet;

pub const BONE_TRANSLATION_SUFFIX: &str = "translation";
pub const BONE_ROTATION_SUFFIX: &str = "rotation";
pub const BONE_SCALE_SUFFIX: &str = "scale";

/// The property that moves the bone `name`, such as `bone.arm.rotation`.
pub(crate) fn bone_property(name: &str, suffix: &str) -> String {
    format!("bone.{name}.{suffix}")
}

/// Local bone transform. Rotation is `[x, y, z, w]`; scale defaults to one.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Transform {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }
}

impl Transform {
    pub fn new(
        translation: [f32; 3],
        rotation: [f32; 4],
        scale: [f32; 3],
    ) -> AnimationResult<Self> {
        if !translation
            .iter()
            .chain(&rotation)
            .chain(&scale)
            .all(|value| value.is_finite())
        {
            return Err(AnimationError::NonFinite);
        }
        let norm = rotation
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            .sqrt();
        if !norm.is_finite() || norm <= f32::EPSILON {
            return Err(AnimationError::NonFinite);
        }
        Ok(Self {
            translation,
            rotation: [
                rotation[0] / norm,
                rotation[1] / norm,
                rotation[2] / norm,
                rotation[3] / norm,
            ],
            scale,
        })
    }

    pub fn blended(self, other: Self, weight: f32) -> Self {
        let weight = weight.clamp(0.0, 1.0);
        let rotation = Value::Quat(self.rotation)
            .lerp(Value::Quat(other.rotation), weight)
            .and_then(Value::as_quat)
            .unwrap_or(self.rotation);
        Self {
            translation: lerp3(self.translation, other.translation, weight),
            rotation,
            scale: lerp3(self.scale, other.scale, weight),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    pub name: String,
    /// Parent index must refer to an earlier bone.
    pub parent: Option<usize>,
    pub rest: Transform,
}

impl Bone {
    pub fn new(
        name: impl Into<String>,
        parent: Option<usize>,
        rest: Transform,
    ) -> AnimationResult<Self> {
        let name = name.into();
        finite(rest.translation[0])?;
        let rotation_norm = rest
            .rotation
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            .sqrt();
        if name.is_empty()
            || !rest
                .translation
                .iter()
                .chain(&rest.rotation)
                .chain(&rest.scale)
                .all(|value| value.is_finite())
            || !rotation_norm.is_finite()
            || rotation_norm <= f32::EPSILON
        {
            return Err(AnimationError::InvalidSkeleton);
        }
        Ok(Self { name, parent, rest })
    }
}

/// Renderer-independent skeleton definition. GPU buffers remain
/// renderer-owned; the optional `model` feature builds skeletons and joint
/// palettes from glTF skins for `quasar-render-3d`'s `SkinningPass`.
#[derive(Clone, Debug, PartialEq)]
pub struct Skeleton {
    bones: Vec<Bone>,
    /// The properties that move each bone: translation, rotation and scale.
    properties: Vec<[String; 3]>,
}

impl Skeleton {
    pub fn new(bones: Vec<Bone>) -> AnimationResult<Self> {
        if bones.is_empty() {
            return Err(AnimationError::InvalidSkeleton);
        }
        let mut names = BTreeSet::new();
        for (index, bone) in bones.iter().enumerate() {
            if !names.insert(bone.name.clone()) || bone.parent.is_some_and(|parent| parent >= index)
            {
                return Err(AnimationError::InvalidSkeleton);
            }
        }
        let suffixes = [
            BONE_TRANSLATION_SUFFIX,
            BONE_ROTATION_SUFFIX,
            BONE_SCALE_SUFFIX,
        ];
        let properties = bones
            .iter()
            .map(|bone| suffixes.map(|suffix| bone_property(&bone.name, suffix)))
            .collect();
        Ok(Self { bones, properties })
    }

    pub fn bones(&self) -> &[Bone] {
        &self.bones
    }

    pub fn len(&self) -> usize {
        self.bones.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    /// Samples `bone.<name>.translation|rotation|scale` properties. Missing
    /// properties fall back to the rest pose.
    pub fn sample(&self, pose: &Pose) -> SkeletonPose {
        let bones = self
            .bones
            .iter()
            .zip(&self.properties)
            .map(|(bone, [translation, rotation, scale])| Transform {
                translation: pose.vec3(translation).unwrap_or(bone.rest.translation),
                rotation: pose.quat(rotation).unwrap_or(bone.rest.rotation),
                scale: pose.vec3(scale).unwrap_or(bone.rest.scale),
            })
            .collect();
        SkeletonPose { bones }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonPose {
    bones: Vec<Transform>,
}

impl SkeletonPose {
    pub fn bones(&self) -> &[Transform] {
        &self.bones
    }

    pub fn blend(&self, other: &Self, weight: f32) -> Self {
        let bones = self
            .bones
            .iter()
            .zip(&other.bones)
            .map(|(left, right)| left.blended(*right, weight))
            .collect();
        Self { bones }
    }
}

fn lerp3(left: [f32; 3], right: [f32; 3], weight: f32) -> [f32; 3] {
    [
        left[0] + (right[0] - left[0]) * weight,
        left[1] + (right[1] - left[1]) * weight,
        left[2] + (right[2] - left[2]) * weight,
    ]
}

#[cfg(feature = "math")]
mod math {
    use super::Transform;
    use quasar_math::{Mat4, Quat, Vec3};

    impl Transform {
        /// Translation, rotation and scale as glam values.
        pub fn to_glam(&self) -> (Vec3, Quat, Vec3) {
            (
                Vec3::from_array(self.translation),
                Quat::from_array(self.rotation),
                Vec3::from_array(self.scale),
            )
        }

        /// A bone transform from glam values (rotation as given, not
        /// renormalised).
        pub fn from_glam(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
            Self {
                translation: translation.to_array(),
                rotation: rotation.to_array(),
                scale: scale.to_array(),
            }
        }
    }

    impl From<Transform> for Mat4 {
        fn from(transform: Transform) -> Self {
            let (translation, rotation, scale) = transform.to_glam();
            Mat4::from_scale_rotation_translation(scale, rotation, translation)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn glam_round_trip() {
            let rotation = Quat::from_rotation_y(0.5);
            let transform =
                Transform::from_glam(Vec3::new(1.0, 2.0, 3.0), rotation, Vec3::splat(2.0));
            let (t, r, s) = transform.to_glam();
            assert_eq!(t, Vec3::new(1.0, 2.0, 3.0));
            assert_eq!(r, rotation);
            assert_eq!(s, Vec3::splat(2.0));
            let matrix: Mat4 = transform.into();
            assert!(matrix.transform_point3(Vec3::ZERO).abs_diff_eq(t, 1e-6));
        }
    }
}
