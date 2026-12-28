use crate::error::finite;
#[cfg(feature = "math")]
use crate::pack::PackedKeys;
use crate::{AnimationError, AnimationResult, Clip, Pose, Track, Value};
use std::collections::BTreeSet;
use std::sync::Arc;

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
    /// How each bone is turned in the rest pose, in the skeleton's space, and
    /// which way it is long, in its own.
    #[cfg(feature = "math")]
    pub(crate) rest: Vec<(quasar_math::Quat, quasar_math::Vec3)>,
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
        Ok(Self {
            #[cfg(feature = "math")]
            rest: crate::posing::rest(&bones),
            bones,
            properties,
        })
    }

    /// The bone called `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|bone| bone.name == name)
    }

    /// The pose without any animation.
    pub fn rest_pose(&self) -> SkeletonPose {
        SkeletonPose {
            bones: self.bones.iter().map(|bone| bone.rest).collect(),
        }
    }

    /// Whether `bone` is `other`, or hangs on it.
    pub fn is_on(&self, bone: usize, other: usize) -> bool {
        std::iter::successors(Some(bone), |b| self.bones[*b].parent).any(|b| b == other)
    }

    /// Looks up which bones `clip` moves, to pose them without searching for
    /// names each time.
    ///
    /// ```
    /// use quasar_animation::{Bone, Clip, Interpolation, Keyframe, Skeleton, Track, Transform, Value};
    ///
    /// let skeleton = Skeleton::new(vec![Bone::new("lid", None, Transform::default())?])?;
    /// let keys = vec![
    ///     Keyframe::new(0.0, Value::Vec3([0.0; 3])),
    ///     Keyframe::new(1.0, Value::Vec3([0.0, 2.0, 0.0])),
    /// ];
    /// let track = Track::new("bone.lid.translation", Interpolation::Linear, keys)?;
    /// let clip = skeleton.bind(&Clip::new("open", 1.0, vec![track], vec![])?);
    /// let mut pose = skeleton.rest_pose();
    /// clip.apply(0.5, &mut pose);
    /// assert_eq!(pose.bones()[0].translation, [0.0, 1.0, 0.0]);
    /// # Ok::<(), quasar_animation::AnimationError>(())
    /// ```
    pub fn bind(&self, clip: &Clip) -> SkeletonClip {
        let moved = clip.tracks().iter().filter_map(|t| self.moved_by(t));
        let mut tracks: Vec<_> = moved.collect();
        tracks.sort_by_key(|t| t.bone);
        SkeletonClip {
            name: clip.name().to_owned(),
            duration: clip.duration(),
            times: [].into(),
            tracks,
        }
    }

    fn moved_by(&self, track: &Track) -> Option<BoneTrack> {
        let (name, part) = track.property().strip_prefix("bone.")?.rsplit_once('.')?;
        let part = match (part, track.keyframes()[0].value) {
            (BONE_TRANSLATION_SUFFIX, Value::Vec3(_)) => Part::Translation,
            (BONE_ROTATION_SUFFIX, Value::Quat(_)) => Part::Rotation,
            (BONE_SCALE_SUFFIX, Value::Vec3(_)) => Part::Scale,
            _ => return None,
        };
        Some(BoneTrack {
            bone: self.find(name)?,
            part,
            keys: Keys::Exact(track.clone()),
        })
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

/// A time in a clip, looked up once for all of its tracks.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "math"), expect(dead_code))]
pub(crate) struct Moment<'a> {
    pub time: f32,
    /// All times that packed tracks have keys at.
    pub times: &'a [f32],
    /// The last of them that isn't later.
    pub index: usize,
}

impl<'a> Moment<'a> {
    pub(crate) fn new(times: &'a [f32], time: f32) -> Self {
        let after = times.partition_point(|t| *t <= time);
        Self {
            time,
            times,
            index: after.saturating_sub(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Translation,
    Rotation,
    Scale,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BoneTrack {
    pub(crate) bone: usize,
    pub(crate) part: Part,
    keys: Keys,
}

#[derive(Clone, Debug, PartialEq)]
enum Keys {
    Exact(Track),
    #[cfg(feature = "math")]
    Packed(PackedKeys),
}

impl BoneTrack {
    pub(crate) fn apply(&self, moment: Moment<'_>, bone: &mut Transform) {
        let value = match &self.keys {
            Keys::Exact(track) => track.sample(moment.time),
            #[cfg(feature = "math")]
            Keys::Packed(keys) => keys.sample(moment),
        };
        match (self.part, value) {
            (Part::Translation, Value::Vec3(v)) => bone.translation = v,
            (Part::Rotation, Value::Quat(v)) => bone.rotation = v,
            (Part::Scale, Value::Vec3(v)) => bone.scale = v,
            _ => {}
        }
    }
}

#[cfg(feature = "math")]
impl BoneTrack {
    pub(crate) fn exact(&self) -> Option<&Track> {
        match &self.keys {
            Keys::Exact(track) => Some(track),
            Keys::Packed(_) => None,
        }
    }

    pub(crate) fn packed(&self) -> Option<&PackedKeys> {
        match &self.keys {
            Keys::Exact(_) => None,
            Keys::Packed(keys) => Some(keys),
        }
    }

    pub(crate) fn packed_mut(&mut self) -> Option<&mut PackedKeys> {
        match &mut self.keys {
            Keys::Exact(_) => None,
            Keys::Packed(keys) => Some(keys),
        }
    }

    /// Takes what `thin` makes of a track that isn't packed.
    pub(crate) fn thin(&mut self, thin: impl FnOnce(&Track) -> Option<Track>) {
        if let Some(thinned) = self.exact().and_then(thin) {
            self.keys = Keys::Exact(thinned);
        }
    }

    /// Takes what `pack` makes of the track, if that is something.
    pub(crate) fn pack(&mut self, pack: impl FnOnce(&Track) -> Option<PackedKeys>) {
        if let Some(packed) = self.exact().and_then(pack) {
            self.keys = Keys::Packed(packed);
        }
    }
}

/// A [`Clip`] for one [`Skeleton`], from [`Skeleton::bind`] or, smaller, from
/// [`Skeleton::pack`].
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonClip {
    name: String,
    duration: f32,
    /// Those that its packed tracks have keys at.
    pub(crate) times: Arc<[f32]>,
    /// By bone.
    pub(crate) tracks: Vec<BoneTrack>,
}

impl SkeletonClip {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// The bones it moves, in order and each once.
    pub fn bones(&self) -> impl Iterator<Item = usize> {
        let parts = self.tracks.chunk_by(|a, b| a.bone == b.bone);
        parts.map(|tracks| tracks[0].bone)
    }

    /// Puts the bones it moves where they are at `time`, and leaves the
    /// others. `pose` belongs to the same skeleton.
    pub fn apply(&self, time: f32, pose: &mut SkeletonPose) {
        let moment = Moment::new(&self.times, time);
        for track in &self.tracks {
            track.apply(moment, &mut pose.bones[track.bone]);
        }
    }
}

/// Where each bone of a [`Skeleton`] is, from its parent.
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonPose {
    pub(crate) bones: Vec<Transform>,
}

impl SkeletonPose {
    pub fn bones(&self) -> &[Transform] {
        &self.bones
    }

    /// To move single bones. To say where one goes in the skeleton's space,
    /// use `Skeleton::change` (feature `math`).
    pub fn bones_mut(&mut self) -> &mut [Transform] {
        &mut self.bones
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
