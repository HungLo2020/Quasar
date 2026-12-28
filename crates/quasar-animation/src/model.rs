//! Optional adapters from `quasar-assets` glTF data to clips and skeletons.
//!
//! Enabled by the `model` feature. Conversion stays renderer-neutral:
//!
//! * [`clip_from_model`] turns a [`ModelAnimation`] into a [`Clip`] whose
//!   tracks are `bone.<node>.translation|rotation|scale`, the property names
//!   [`Skeleton::sample`] reads. Any node can be animated, so the same clip
//!   drives skinned joints and rigid-part rigs alike.
//! * [`skeleton_from_model`] builds a [`Skeleton`] for one skin plus a
//!   [`SkinBinding`] that turns a sampled [`SkeletonPose`] into the joint
//!   palette (`world(joint) * inverse_bind`) a renderer uploads.
//! * [`ModelRig`] is a [`Skeleton`] of all nodes of a model at once, for
//!   models with several skins, or parts without one.
//! * [`ModelFile`] is a file that gives a model the clips of others.
//! * [`node_local_matrices`] evaluates a [`Pose`] for every node, for
//!   [`Model3D::world_transforms`] on rigid rigs.
//!
//! Markers (footsteps, attack frames) are not part of glTF; pass them to
//! [`clip_from_model_with_markers`] and route the resulting playback events
//! to audio or gameplay in game code.
use crate::skeleton::bone_property;
use crate::{
    AnimationError, AnimationResult, BONE_ROTATION_SUFFIX, BONE_SCALE_SUFFIX,
    BONE_TRANSLATION_SUFFIX, Bone, Clip, Interpolation, Keyframe, Marker, Pose, Skeleton,
    SkeletonPose, Track, Transform, Value,
};
use quasar_assets::model::{
    Model3D, ModelAnimation, ModelChannel, ModelChannelTarget, ModelInterpolation,
    multiply_matrices, trs_matrix,
};
use std::collections::HashMap;

/// Cubic-spline channels are resampled at this rate (plus every authored
/// key) into linear tracks.
pub const CUBIC_RESAMPLE_HZ: f32 = 60.0;

/// Bone/property name for a node: its glTF name, or `name#index` when the
/// name is shared with another node.
pub fn node_bone_name(model: &Model3D, node: usize) -> String {
    let name = &model.nodes[node].name;
    let shared = model
        .nodes
        .iter()
        .enumerate()
        .any(|(index, other)| index != node && &other.name == name);
    bone_name(name, node, shared)
}

fn bone_name(name: &str, node: usize, shared: bool) -> String {
    if shared {
        format!("{name}#{node}")
    } else {
        name.to_owned()
    }
}

fn property(model: &Model3D, node: usize, target: ModelChannelTarget) -> String {
    let suffix = match target {
        ModelChannelTarget::Translation => BONE_TRANSLATION_SUFFIX,
        ModelChannelTarget::Rotation => BONE_ROTATION_SUFFIX,
        ModelChannelTarget::Scale => BONE_SCALE_SUFFIX,
    };
    bone_property(&node_bone_name(model, node), suffix)
}

fn value(target: ModelChannelTarget, v: [f32; 4]) -> Value {
    match target {
        ModelChannelTarget::Rotation => {
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > f32::EPSILON {
                Value::Quat(v.map(|x| x / norm))
            } else {
                Value::Quat([0., 0., 0., 1.])
            }
        }
        _ => Value::Vec3([v[0], v[1], v[2]]),
    }
}

fn hermite(p0: [f32; 4], m0: [f32; 4], p1: [f32; 4], m1: [f32; 4], dt: f32, s: f32) -> [f32; 4] {
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2. * s3 - 3. * s2 + 1.;
    let h10 = s3 - 2. * s2 + s;
    let h01 = -2. * s3 + 3. * s2;
    let h11 = s3 - s2;
    std::array::from_fn(|i| h00 * p0[i] + h10 * dt * m0[i] + h01 * p1[i] + h11 * dt * m1[i])
}

fn keyframes(channel: &ModelChannel) -> Vec<(f32, [f32; 4])> {
    let mut keys = match channel.interpolation {
        ModelInterpolation::Step | ModelInterpolation::Linear => channel
            .times
            .iter()
            .copied()
            .zip(channel.values.iter().copied())
            .collect::<Vec<_>>(),
        ModelInterpolation::CubicSpline => {
            let point = |k: usize| channel.values[k * 3 + 1];
            let in_tangent = |k: usize| channel.values[k * 3];
            let out_tangent = |k: usize| channel.values[k * 3 + 2];
            let mut out = Vec::new();
            for k in 0..channel.times.len() {
                out.push((channel.times[k], point(k)));
                if k + 1 == channel.times.len() {
                    break;
                }
                let (t0, t1) = (channel.times[k], channel.times[k + 1]);
                let dt = t1 - t0;
                let steps = ((dt * CUBIC_RESAMPLE_HZ).ceil() as usize).clamp(1, 4096);
                for step in 1..steps {
                    let s = step as f32 / steps as f32;
                    out.push((
                        t0 + dt * s,
                        hermite(
                            point(k),
                            out_tangent(k),
                            point(k + 1),
                            in_tangent(k + 1),
                            dt,
                            s,
                        ),
                    ));
                }
            }
            out
        }
    };
    // glTF allows repeated times (instant changes); clips need strictly
    // increasing keys, so the later value wins.
    let mut deduped: Vec<(f32, [f32; 4])> = Vec::with_capacity(keys.len());
    for key in keys.drain(..) {
        match deduped.last_mut() {
            Some(last) if key.0 <= last.0 => last.1 = key.1,
            _ => deduped.push(key),
        }
    }
    deduped
}

/// Converts animation `index` of `model` into a [`Clip`].
pub fn clip_from_model(model: &Model3D, index: usize) -> AnimationResult<Clip> {
    clip_from_model_with_markers(model, index, Vec::new())
}

/// [`clip_from_model`] with game-defined markers (for example footstep
/// frames) attached to the clip.
pub fn clip_from_model_with_markers(
    model: &Model3D,
    index: usize,
    markers: Vec<Marker>,
) -> AnimationResult<Clip> {
    let animation: &ModelAnimation = model
        .animations
        .get(index)
        .ok_or(AnimationError::EmptyClip)?;
    let mut tracks = Vec::with_capacity(animation.channels.len());
    for channel in &animation.channels {
        if channel.node >= model.nodes.len() {
            return Err(AnimationError::InvalidSkeleton);
        }
        let interpolation = match channel.interpolation {
            ModelInterpolation::Step => Interpolation::Step,
            ModelInterpolation::Linear | ModelInterpolation::CubicSpline => Interpolation::Linear,
        };
        let keys = keyframes(channel)
            .into_iter()
            .map(|(time, v)| Keyframe::new(time, value(channel.target, v)))
            .collect();
        tracks.push(Track::new(
            property(model, channel.node, channel.target),
            interpolation,
            keys,
        )?);
    }
    // Single-key clips still need a positive duration.
    let duration = animation.duration.max(1.0 / CUBIC_RESAMPLE_HZ);
    Clip::new(animation.name.clone(), duration, tracks, markers)
}

/// Converts every animation in the model, in file order.
pub fn clips_from_model(model: &Model3D) -> AnimationResult<Vec<Clip>> {
    (0..model.animations.len())
        .map(|index| clip_from_model(model, index))
        .collect()
}

fn rest(model: &Model3D, node: usize) -> AnimationResult<Transform> {
    let n = &model.nodes[node];
    Transform::new(n.translation, n.rotation, n.scale)
}

/// Maps a sampled [`SkeletonPose`] to the skin's joint palette.
#[derive(Clone, Debug, PartialEq)]
pub struct SkinBinding {
    /// For each skin joint (vertex joint index), its bone in the skeleton.
    pub bone_for_joint: Vec<usize>,
    /// Bone parents within the skeleton (earlier indices), as in [`Bone`].
    pub parents: Vec<Option<usize>>,
    /// For root bones, the default world matrix of their non-joint parent
    /// node (armature/root transforms); identity otherwise.
    pub root_parents: Vec<[[f32; 4]; 4]>,
    /// Inverse bind matrix per skin joint.
    pub inverse_bind_matrices: Vec<[[f32; 4]; 4]>,
}

impl SkinBinding {
    /// World matrix per bone for a pose (bones in skeleton order).
    pub fn bone_world(&self, pose: &SkeletonPose) -> Vec<[[f32; 4]; 4]> {
        let mut world: Vec<[[f32; 4]; 4]> = Vec::with_capacity(pose.bones().len());
        for (index, transform) in pose.bones().iter().enumerate() {
            let local = trs_matrix(transform.translation, transform.rotation, transform.scale);
            let parent = match self.parents.get(index).copied().flatten() {
                Some(parent) => world[parent],
                None => self.root_parents[index],
            };
            world.push(multiply_matrices(parent, local));
        }
        world
    }

    /// Skinning palette `world(joint) * inverse_bind` in skin joint order.
    pub fn joint_matrices(&self, pose: &SkeletonPose) -> Vec<[[f32; 4]; 4]> {
        let world = self.bone_world(pose);
        self.bone_for_joint
            .iter()
            .zip(&self.inverse_bind_matrices)
            .map(|(bone, inverse)| multiply_matrices(world[*bone], *inverse))
            .collect()
    }
}

/// Skeleton for skin `skin` of `model`, with bones ordered parents first and
/// named by [`node_bone_name`], plus the binding that produces its palette.
pub fn skeleton_from_model(
    model: &Model3D,
    skin: usize,
) -> AnimationResult<(Skeleton, SkinBinding)> {
    let skin_data = model
        .skins
        .get(skin)
        .ok_or(AnimationError::InvalidSkeleton)?;
    if skin_data
        .joints
        .iter()
        .any(|joint| *joint >= model.nodes.len())
    {
        return Err(AnimationError::InvalidSkeleton);
    }
    let depth = |mut node: usize| {
        let mut depth = 0usize;
        while let Some(parent) = model.nodes[node].parent {
            depth += 1;
            node = parent;
            if depth > model.nodes.len() {
                break;
            }
        }
        depth
    };
    // Parents-first order: sort joints by tree depth, stable on skin order.
    let mut order: Vec<usize> = (0..skin_data.joints.len()).collect();
    order.sort_by_key(|&joint| depth(skin_data.joints[joint]));
    let mut bone_for_joint = vec![0usize; skin_data.joints.len()];
    for (bone, &joint) in order.iter().enumerate() {
        bone_for_joint[joint] = bone;
    }
    let mut bones = Vec::with_capacity(order.len());
    let mut parents = Vec::with_capacity(order.len());
    let mut root_parents = Vec::with_capacity(order.len());
    for &joint in &order {
        let node = skin_data.joints[joint];
        // Nearest ancestor that is also a joint of this skin.
        let mut ancestor = model.nodes[node].parent;
        let mut parent_bone = None;
        while let Some(candidate) = ancestor {
            if let Some(position) = skin_data.joints.iter().position(|j| *j == candidate) {
                parent_bone = Some(bone_for_joint[position]);
                break;
            }
            ancestor = model.nodes[candidate].parent;
        }
        let root_parent = match (parent_bone, model.nodes[node].parent) {
            (None, Some(parent)) => model.nodes[parent].world,
            _ => IDENTITY,
        };
        bones.push(Bone::new(
            node_bone_name(model, node),
            parent_bone,
            rest(model, node)?,
        )?);
        parents.push(parent_bone);
        root_parents.push(root_parent);
    }
    let skeleton = Skeleton::new(bones)?;
    Ok((
        skeleton,
        SkinBinding {
            bone_for_joint,
            parents,
            root_parents,
            inverse_bind_matrices: skin_data.inverse_bind_matrices.clone(),
        },
    ))
}

const IDENTITY: [[f32; 4]; 4] = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

/// Local matrix per node from a sampled pose, falling back to each node's
/// authored translation/rotation/scale for properties the pose lacks. Feed
/// the result to [`Model3D::world_transforms`] to animate rigid-part rigs.
pub fn node_local_matrices(model: &Model3D, pose: &Pose) -> Vec<[[f32; 4]; 4]> {
    let mut same_name: HashMap<&str, usize> = HashMap::with_capacity(model.nodes.len());
    for node in &model.nodes {
        *same_name.entry(&node.name).or_default() += 1;
    }
    model
        .nodes
        .iter()
        .enumerate()
        .map(|(node, n)| {
            let name = bone_name(&n.name, node, same_name[n.name.as_str()] > 1);
            let property = |suffix| bone_property(&name, suffix);
            let translation = pose
                .vec3(&property(BONE_TRANSLATION_SUFFIX))
                .unwrap_or(n.translation);
            let rotation = pose
                .quat(&property(BONE_ROTATION_SUFFIX))
                .unwrap_or(n.rotation);
            let scale = pose.vec3(&property(BONE_SCALE_SUFFIX)).unwrap_or(n.scale);
            trs_matrix(translation, rotation, scale)
        })
        .collect()
}

/// A readable file about a model (`.model.json`), which can be named wherever
/// a glTF file can: the model, and other files whose clips it shares.
///
/// ```json
/// {
///   "model": "robot.glb",
///   "clips": [{"from": "dancer.glb", "bones": {"pelvis": "Hips", "back": "Spine"}}]
/// }
/// ```
#[cfg(all(feature = "math", feature = "serde"))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelFile {
    pub model: String,
    #[serde(default)]
    pub clips: Vec<SharedClips>,
    /// How far off a bone may be so that clips take less memory, as a share of
    /// the model's size: see [`Skeleton::pack`]. 0 keeps them exact.
    #[serde(default = "packed_error")]
    pub clip_error: f32,
    /// How it is drawn when it is small in the picture.
    #[serde(default)]
    pub detail: ModelDetail,
}

/// How a model is drawn when it is small in the picture.
#[cfg(all(feature = "math", feature = "serde"))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ModelDetail {
    /// Leave out triangles that nobody can see.
    pub automatic: bool,
    /// Simpler models made by hand, the finest first.
    pub models: Vec<FarModel>,
}

#[cfg(all(feature = "math", feature = "serde"))]
impl Default for ModelDetail {
    fn default() -> Self {
        Self {
            automatic: true,
            models: Vec::new(),
        }
    }
}

/// A model that is drawn instead of another one that is small.
#[cfg(all(feature = "math", feature = "serde"))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FarModel {
    /// A glTF file, or a `.model.json`.
    pub model: String,
    /// The part of the picture's height from which on it is drawn, for example 0.1.
    pub below: f32,
}

#[cfg(all(feature = "math", feature = "serde"))]
fn packed_error() -> f32 {
    Skeleton::PACKED_ERROR
}

#[cfg(all(feature = "math", feature = "serde"))]
impl Default for ModelFile {
    fn default() -> Self {
        Self {
            model: String::new(),
            clips: Vec::new(),
            clip_error: packed_error(),
            detail: ModelDetail::default(),
        }
    }
}

/// The clips that a [`ModelFile`] takes from another model.
#[cfg(all(feature = "math", feature = "serde"))]
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SharedClips {
    /// The glTF file with the clips. It doesn't need to have any shapes.
    pub from: String,
    /// Which bones of the model do what theirs do.
    #[serde(flatten)]
    pub map: crate::BoneMap,
}

/// A [`Skeleton`] of every node of a model: joints of all its skins, and parts
/// that are moved without a skin. Its space is the model's.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelRig {
    skeleton: Skeleton,
    /// The node of each bone, and the bone of each node.
    nodes: Vec<usize>,
    bones: Vec<usize>,
    /// What the file calls each bone.
    names: Vec<String>,
}

impl ModelRig {
    /// Fails for a model without nodes.
    pub fn new(model: &Model3D) -> AnimationResult<Self> {
        let count = model.nodes.len();
        let mut names = std::collections::HashSet::new();
        let mut shared = std::collections::HashSet::new();
        for node in &model.nodes {
            if !names.insert(node.name.as_str()) {
                shared.insert(node.name.as_str());
            }
        }
        const NONE: usize = usize::MAX;
        let mut rig = (Vec::with_capacity(count), vec![NONE; count]);
        let mut parts = Vec::with_capacity(count);
        for start in 0..count {
            // Parents first. A file whose nodes go round in circles is cut
            // open somewhere.
            let mut line = vec![start];
            while let Some(parent) = model.nodes[line[line.len() - 1]].parent
                && parent < count
                && rig.1[parent] == NONE
                && !line.contains(&parent)
            {
                line.push(parent);
            }
            for node in line
                .into_iter()
                .rev()
                .filter(|n| rig.1[*n] == NONE)
                .collect::<Vec<_>>()
            {
                let known = &model.nodes[node];
                let parent = known.parent.and_then(|p| rig.1.get(p).copied());
                let name = bone_name(&known.name, node, shared.contains(known.name.as_str()));
                rig.1[node] = parts.len();
                rig.0.push(node);
                let rest = rest(model, node).unwrap_or_default();
                parts.push(Bone::new(name, parent.filter(|p| *p != NONE), rest)?);
            }
        }
        Ok(Self {
            skeleton: Skeleton::new(parts)?,
            names: rig.0.iter().map(|n| model.nodes[*n].name.clone()).collect(),
            nodes: rig.0,
            bones: rig.1,
        })
    }

    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }

    /// The clips of `other` for this model (see [`Retarget`](crate::Retarget)).
    #[cfg(feature = "math")]
    pub fn clips_of(&self, other: &Model3D, map: &crate::BoneMap) -> AnimationResult<Vec<Clip>> {
        let from = Self::new(other)?;
        let retarget = crate::Retarget::new(&from.skeleton, &self.skeleton, map)?;
        let with_channels = |i: &usize| !other.animations[*i].channels.is_empty();
        (0..other.animations.len())
            .filter(with_channels)
            .map(|i| retarget.clip(&clip_from_model(other, i)?))
            .collect()
    }

    /// The bone with this name in the file; the first one if there are more.
    pub fn find(&self, name: &str) -> Option<usize> {
        let nodes = self.names.iter().zip(&self.nodes);
        let named = nodes.enumerate().filter(|(_, (n, _))| *n == name);
        named
            .min_by_key(|(_, (_, node))| **node)
            .map(|(bone, _)| bone)
    }

    /// The node of the model that `bone` is.
    pub fn node(&self, bone: usize) -> usize {
        self.nodes[bone]
    }

    /// The bone that `node` of the model is.
    pub fn bone(&self, node: usize) -> usize {
        self.bones[node]
    }

    /// Where every node of the model is in `pose`, by node: what
    /// [`ModelSkin::joint_matrices`](quasar_assets::model::ModelSkin::joint_matrices)
    /// takes.
    pub fn matrices(&self, pose: &SkeletonPose) -> Vec<[[f32; 4]; 4]> {
        let mut places: Vec<[[f32; 4]; 4]> = Vec::with_capacity(self.nodes.len());
        for (bone, local) in self.skeleton.bones().iter().zip(pose.bones()) {
            let local = trs_matrix(local.translation, local.rotation, local.scale);
            places.push(match bone.parent {
                Some(parent) => multiply_matrices(places[parent], local),
                None => local,
            });
        }
        self.bones.iter().map(|bone| places[*bone]).collect()
    }
}
