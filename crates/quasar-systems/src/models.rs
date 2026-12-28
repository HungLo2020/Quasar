//! Models in a running game: [`ModelPlugin`] reads the files that
//! [`Mesh`]es name, plays their [`Animation`]s and sends their
//! [`AnimationEvent`]s. The standard renderer adds it and draws the pose each
//! one is in.
//!
//! Animations move on with the ticks, also on a server that draws nothing,
//! and are drawn between the last two like everything else that moves.
use quasar_animation::model::{
    FarModel, ModelDetail, ModelFile, ModelRig, SharedClips, clip_from_model,
};
use quasar_animation::{BoneStep, MotionIndex, MotionMatching, SkeletonClip, SkeletonPose};
use quasar_assets::model::{LevelOptions, MODEL_FILE, Model3D};
use quasar_assets::{AssetCache, AssetFiles, Handle, ReadAhead, Seen};
use quasar_components::animator::{Animator, FindClips};
use quasar_components::multiplayer::{Mine, Replica};
use quasar_components::physics::Character;
use quasar_components::render::{
    Animation, AnimationState, ClipStep, Mesh, OnBone, PreviewAnimations, Shape,
};
use quasar_components::{
    AnimationEvent, AnimationEvents, AnimationLayers, AssetRoot, DrawnTransforms, GlobalTransform,
    LayerState, MotionSystems, MovesBone, Ragdoll, RootMotion, RootMoved, RootMoves, Transform,
};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Mat4, Quat, Vec3};
use quasar_runtime::{App, Clock, Extract, Plugin, PostTick};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

/// How long a file that did not load is left alone.
pub const RETRY: Duration = Duration::from_secs(1);

type Matrix = [[f32; 4]; 4];

/// A loaded model file.
pub struct SceneModel {
    data: Model3D,
    /// None for a file without any nodes.
    rig: Option<ModelRig>,
    clips: Vec<SkeletonClip>,
    /// Room the skinned parts take in the model's space, in any clip.
    skin_bounds: Option<([f32; 3], [f32; 3])>,
    /// How far the skin reaches from the joints that move it.
    skin_reach: f32,
    /// What motion matching looked at, the latest last.
    moments: Mutex<Vec<Looked>>,
    far: Vec<FarModel>,
    /// Stands for the names of its nodes and what they are on.
    bones: u64,
}

/// A way to choose from a model's clips, and what came out of it.
type Looked = (
    (MotionMatching, RootMotion),
    Result<Arc<MotionIndex>, String>,
);

/// What changes the pose of a model besides its clips.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoseChanges {
    /// Leaves out how the clips move the whole model.
    pub stays: Option<RootMotion>,
    /// Done after the clips, in this order.
    pub steps: Vec<BoneStep>,
}

impl std::fmt::Debug for SceneModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneModel")
            .field("clips", &self.clips().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Eases in and out.
fn eased(weight: f32) -> f32 {
    let weight = weight.clamp(0.0, 1.0);
    weight * weight * (3.0 - 2.0 * weight)
}

impl SceneModel {
    /// `shared` are the clips of other models, with their bones.
    fn new(
        mut data: Model3D,
        shared: &[(Handle<Model3D>, SharedClips)],
        clip_error: f32,
        far: Vec<FarModel>,
    ) -> Result<Self, String> {
        let rig = match data.nodes.is_empty() {
            true => None,
            false => Some(ModelRig::new(&data).map_err(|e| e.to_string())?),
        };
        let mut clips = Vec::new();
        for (i, source) in data.animations.iter().enumerate() {
            // Only animated morph targets, for example.
            let Some(rig) = rig.as_ref().filter(|_| !source.channels.is_empty()) else {
                continue;
            };
            let clip = clip_from_model(&data, i)
                .map_err(|e| format!("animation {:?}: {e}", source.name))?;
            clips.push(rig.skeleton().pack(&clip, clip_error));
        }
        // They are in `clips` now.
        data.animations = Vec::new();
        for (other, about) in shared {
            let failed = |e| format!("the clips from {}: {e}", about.from);
            let Some(rig) = &rig else { break };
            for clip in rig.clips_of(other, &about.map).map_err(failed)? {
                // Its own come first.
                if !clips.iter().any(|c| c.name() == clip.name()) {
                    clips.push(rig.skeleton().pack(&clip, clip_error));
                }
            }
        }
        let mut bones = DefaultHasher::new();
        for node in &data.nodes {
            (&node.name, node.parent).hash(&mut bones);
        }
        let bones = bones.finish();
        let mut model = Self {
            data,
            rig,
            clips,
            skin_bounds: None,
            skin_reach: 0.0,
            moments: Mutex::default(),
            far,
            bones,
        };
        model.skin_reach = model.reach();
        model.skin_bounds = model.room();
        Ok(model)
    }

    /// The model's geometry, nodes and skins. Its animations are in
    /// [`clips`](Self::clips) only.
    pub fn data(&self) -> &Model3D {
        &self.data
    }

    /// The models that are drawn instead of it when it is small in the
    /// picture, the finest first.
    pub fn far(&self) -> &[FarModel] {
        &self.far
    }

    /// Which picture it is drawn without, if one is missing.
    pub fn missing(&self) -> Option<String> {
        let (file, why) = self.data.missing_images.first()?;
        Some(format!("needs {file}: {why}"))
    }

    /// The names and lengths in seconds of its animation clips.
    pub fn clips(&self) -> impl Iterator<Item = (&str, f32)> {
        self.clips.iter().map(|c| (c.name(), c.duration()))
    }

    fn find(&self, clip: &str) -> Option<&SkeletonClip> {
        if clip.is_empty() {
            return self.clips.first();
        }
        self.clips.iter().find(|c| c.name() == clip)
    }

    /// The length of `clip` (the first clip when empty).
    pub fn duration(&self, clip: &str) -> Option<f32> {
        self.find(clip).map(SkeletonClip::duration)
    }

    /// Whether something in it can move: bones or clips.
    pub fn is_posable(&self) -> bool {
        !self.data.skins.is_empty() || !self.clips.is_empty()
    }

    /// The room its skinned parts take in the model's space, in any clip.
    pub fn skin_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.skin_bounds
    }

    /// The room they take in one pose, from [`pose`](Self::pose).
    pub fn skin_bounds_in(&self, pose: &[Matrix]) -> Option<([f32; 3], [f32; 3])> {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for joint in self.data.skins.iter().flat_map(|s| &s.joints) {
            let at = pose.get(*joint)?[3];
            for i in 0..3 {
                min[i] = min[i].min(at[i]);
                max[i] = max[i].max(at[i]);
            }
        }
        let far = self.skin_reach;
        let bounds = (min.map(|v| v - far), max.map(|v| v + far));
        let all = bounds.0.iter().chain(&bounds.1);
        all.copied().all(f32::is_finite).then_some(bounds)
    }

    /// Its nodes as bones; none if the file has no nodes.
    pub fn rig(&self) -> Option<&ModelRig> {
        self.rig.as_ref()
    }

    /// Whether both have the same bones, so that one can take the poses of the
    /// other.
    pub fn has_same_bones(&self, other: &Self) -> bool {
        self.bones == other.bones
    }

    /// Lays the clips of the layers over the pose, those nearer the top of
    /// the model first.
    fn lay_over(&self, rig: &ModelRig, pose: &mut SkeletonPose, state: &AnimationState) {
        let skeleton = rig.skeleton();
        let bones = state.layers.iter().filter_map(|layer| {
            let bone = rig.find(&layer.bone)?;
            let above = (0..skeleton.len()).filter(|b| skeleton.is_on(bone, *b));
            Some((above.count(), bone, layer))
        });
        let mut bones: Vec<_> = bones.collect();
        bones.sort_by_key(|(depth, ..)| *depth);
        for (_, bone, layer) in bones {
            let state = &layer.state;
            let clips = state.clips().filter_map(|c| self.find(c.clip));
            let mut moved: Vec<usize> = clips.flat_map(SkeletonClip::bones).collect();
            moved.sort_unstable();
            moved.dedup();
            let over = self.blended(rig, state, None);
            for b in moved.into_iter().filter(|b| skeleton.is_on(*b, bone)) {
                let now = &mut pose.bones_mut()[b];
                *now = now.blended(over.bones()[b], eased(layer.weight));
            }
        }
    }

    /// Every node's matrix in the model's space, in the pose of `state` (as
    /// the file has it without one).
    pub fn pose(&self, state: Option<&AnimationState>) -> Vec<Matrix> {
        self.changed_pose(state, &PoseChanges::default())
    }

    /// The same, with changes after the clips.
    pub fn changed_pose(
        &self,
        state: Option<&AnimationState>,
        changes: &PoseChanges,
    ) -> Vec<Matrix> {
        let pose = self.bones(state, changes);
        let matrices = |(rig, pose): (&ModelRig, _)| rig.matrices(&pose);
        self.rig.as_ref().zip(pose).map_or_else(Vec::new, matrices)
    }

    /// The pose of its bones; none if the file has no nodes.
    pub(crate) fn bones(
        &self,
        state: Option<&AnimationState>,
        changes: &PoseChanges,
    ) -> Option<SkeletonPose> {
        let rig = self.rig.as_ref()?;
        let mut pose = match state {
            Some(state) => {
                let mut pose = self.blended(rig, state, changes.stays.as_ref());
                self.lay_over(rig, &mut pose, state);
                pose
            }
            None => rig.skeleton().rest_pose(),
        };
        rig.skeleton().change(&mut pose, &changes.steps);
        Some(pose)
    }

    /// The clips of `state` together, as they fade or are blended.
    fn blended(
        &self,
        rig: &ModelRig,
        state: &AnimationState,
        stays: Option<&RootMotion>,
    ) -> SkeletonPose {
        let mut blended: Option<SkeletonPose> = None;
        let mut sum = 0.0;
        for now in state.clips() {
            let mut pose = rig.skeleton().rest_pose();
            if let Some(clip) = self.find(now.clip) {
                clip.apply(now.to, &mut pose);
                if let Some(motion) = stays.and_then(|m| self.carries(rig, clip, m)) {
                    motion.stay(rig.skeleton(), clip, now.to, &mut pose);
                }
            }
            sum += now.weight;
            blended = Some(match blended {
                Some(before) if sum > 0.0 => before.blend(&pose, now.weight / sum),
                _ => pose,
            });
        }
        blended.unwrap_or_else(|| rig.skeleton().rest_pose())
    }

    /// Every moment of the clips that `how` names, for motion matching.
    /// `motion` says what carries the model along in them. It looks at them
    /// once, which takes a moment for minutes of clips.
    pub fn moments(
        &self,
        how: &MotionMatching,
        motion: &RootMotion,
    ) -> Result<Arc<MotionIndex>, String> {
        /// A tool that changes a number makes many of them.
        const KEPT: usize = 8;
        let mut known = self.moments.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, found)) = known.iter().find(|((h, m), _)| h == how && m == motion) {
            return found.clone();
        }
        let found = self.look_at(how, motion).map(Arc::new);
        if known.len() >= KEPT {
            known.drain(..1);
        }
        known.push(((how.clone(), motion.clone()), found.clone()));
        found
    }

    fn look_at(&self, how: &MotionMatching, motion: &RootMotion) -> Result<MotionIndex, String> {
        let rig = self.rig.as_ref().ok_or("the model has no bones")?;
        let find = |name: &String| {
            let clip = self.clips.iter().find(|c| c.name() == name);
            clip.ok_or_else(|| format!("the model has no clip called {name:?}"))
        };
        let clips = how.clips.iter().map(find).collect::<Result<Vec<_>, _>>()?;
        let carries = clips.iter().find_map(|c| self.carries(rig, c, motion));
        let carries = carries.ok_or("no bone carries the model along in its clips")?;
        MotionIndex::new(rig.skeleton(), &clips, carries, how).map_err(|e| e.to_string())
    }

    /// What `clip` moves the whole model by, if it does.
    fn carries(
        &self,
        rig: &ModelRig,
        clip: &SkeletonClip,
        motion: &RootMotion,
    ) -> Option<quasar_animation::RootMotion> {
        let bone = match motion.bone.is_empty() {
            true => quasar_animation::RootMotion::find_bone(rig.skeleton(), clip)?,
            false => rig.find(&motion.bone)?,
        };
        Some(quasar_animation::RootMotion {
            bone,
            height: motion.height,
            turn: motion.turn,
        })
    }

    /// How far the last step of `state` took the whole model.
    pub fn moved(&self, state: &AnimationState, motion: &RootMotion) -> RootMoved {
        let step = |step: &ClipStep<'_>| {
            let (rig, clip) = (self.rig.as_ref()?, self.find(step.clip)?);
            let motion = self.carries(rig, clip, motion)?;
            Some(motion.moved(rig.skeleton(), clip, step.from, step.to, step.rounds))
        };
        let mut moved = quasar_animation::Transform::default();
        let mut sum = 0.0;
        for now in state.clips().filter(|c| c.weight > 0.0) {
            sum += now.weight;
            moved = moved.blended(step(&now).unwrap_or_default(), now.weight / sum);
        }
        let (translation, rotation, _) = moved.to_glam();
        RootMoved {
            translation,
            rotation,
        }
    }

    /// Finds [`Self::skin_bounds`]: the room they take in every clip.
    fn room(&self) -> Option<([f32; 3], [f32; 3])> {
        const LOOKS: usize = 12;
        let mut room = self.skin_bounds_in(&self.pose(None))?;
        for clip in &self.clips {
            for i in 0..=LOOKS {
                let time = clip.duration() * i as f32 / LOOKS as f32;
                let state = AnimationState::at(clip.name(), time);
                let (min, max) = self.skin_bounds_in(&self.pose(Some(&state)))?;
                for i in 0..3 {
                    room.0[i] = room.0[i].min(min[i]);
                    room.1[i] = room.1[i].max(max[i]);
                }
            }
        }
        Some(room)
    }

    /// How far the skin reaches from the joint that moves it.
    fn reach(&self) -> f32 {
        let mut reach = 0f32;
        let rest = self.pose(None);
        for instance in &self.data.instances {
            let Some(skin) = instance.skin.and_then(|s| self.data.skins.get(s)) else {
                continue;
            };
            let part = &self.data.primitives[instance.primitive];
            let Some(weights) = &part.skin else { continue };
            let palette = skin.joint_matrices(&rest);
            for ((v, joints), w) in part
                .vertices
                .iter()
                .zip(&weights.joints)
                .zip(&weights.weights)
            {
                let strongest = (0..4).max_by(|a, b| w[*a].total_cmp(&w[*b])).unwrap_or(0);
                let joint = joints[strongest] as usize;
                let (Some(m), Some(node)) = (palette.get(joint), skin.joints.get(joint)) else {
                    continue;
                };
                let p = v.position;
                let at: [f32; 3] = std::array::from_fn(|r| {
                    m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r]
                });
                let bone = rest[*node][3];
                let far = (0..3).map(|i| (at[i] - bone[i]).powi(2)).sum::<f32>();
                reach = reach.max(far.sqrt());
            }
        }
        reach
    }

    /// The matrix of the node called `name` in a pose from [`Self::pose`].
    pub fn node(&self, pose: &[Matrix], name: &str) -> Option<Matrix> {
        pose.get(self.data.node_index(name)?).copied()
    }
}

/// The models of the asset files, by path (a resource). Each is read when it
/// is first needed, and again when one of its files changes.
#[derive(Resource, Clone)]
pub struct Models {
    files: AssetFiles,
    models: Arc<Mutex<AssetCache<Arc<SceneModel>>>>,
    ahead: Arc<ReadAhead<Arc<SceneModel>>>,
    drawn: Arc<AtomicBool>,
}

/// A model in use: its path and whether it is drawn, its files, and the model.
type InUse = ((String, bool), Seen, Weak<SceneModel>);

/// Models in use anywhere in this process, so an editor that rebuilds its
/// preview world doesn't read them again.
static SHARED: Mutex<Vec<InUse>> = Mutex::new(Vec::new());

impl Models {
    /// Reads models from `files`.
    pub fn new(files: AssetFiles) -> Self {
        Self {
            files,
            models: Arc::default(),
            ahead: Arc::new(ReadAhead::new(256)),
            drawn: Arc::default(),
        }
    }

    /// Makes simpler versions of the models that are read from now on, for
    /// when they are far away
    /// ([`add_levels`](quasar_assets::model::Model3D::add_levels)). A renderer calls it;
    /// a server doesn't need them.
    pub fn will_be_drawn(&self) {
        self.drawn.store(true, Ordering::Relaxed);
    }

    /// The model at `path`, or why it did not load.
    pub fn get(&self, path: &str) -> Result<Arc<SceneModel>, String> {
        let drawn = self.drawn.load(Ordering::Relaxed);
        let mut models = self.models.lock().unwrap_or_else(PoisonError::into_inner);
        let found = models.get(&self.files, path, |files, path| {
            match self.ahead.take(files, path) {
                Some(model) => Ok(model),
                None => load(files, path, drawn),
            }
        });
        found.content.clone()
    }

    /// Reads the file ahead, on any thread, without stopping others from
    /// getting theirs.
    pub fn read(&self, path: &str) {
        let drawn = self.drawn.load(Ordering::Relaxed);
        (self.ahead).read(&self.files, path, move |files, path| {
            load(files, path, drawn).ok()
        });
    }
}

fn load(files: &AssetFiles, path: &str, drawn: bool) -> Result<Arc<SceneModel>, String> {
    let shared = || SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    shared().retain(|(.., model)| model.strong_count() > 0);
    let known = shared()
        .iter()
        .filter(|((p, d), seen, _)| p == path && *d == drawn && seen.is_current(files))
        .find_map(|(_, seen, model)| Some((seen.clone(), model.upgrade()?)));
    if let Some((seen, model)) = known {
        files.note(&seen);
        return Ok(model);
    }
    let (model, seen) = files.watch(|files| read(files, path, drawn));
    let model = Arc::new(model?);
    shared().push(((path.to_owned(), drawn), seen, Arc::downgrade(&model)));
    Ok(model)
}

fn read(files: &AssetFiles, path: &str, drawn: bool) -> Result<SceneModel, String> {
    let why = |e: quasar_assets::AssetError| e.message().to_owned();
    let model = Model3D::read(files, path).map_err(why)?;
    let mut model = model.into_inner().ok_or("something else holds it")?;
    let mut about = ModelFile::default();
    if path.ends_with(MODEL_FILE) {
        let text = files.read_text(path).map_err(why)?;
        about = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    }
    let ModelDetail { automatic, models } = about.detail;
    if !automatic {
        model.primitives.iter_mut().for_each(|p| p.levels.clear());
    } else if drawn {
        model.add_levels(&LevelOptions::default());
    }
    let shared = about.clips.into_iter().map(|shared| {
        let other = Model3D::read_clips(files, &shared.from);
        Ok((
            other.map_err(|e| format!("{}: {}", shared.from, e.message()))?,
            shared,
        ))
    });
    let shared = shared.collect::<Result<Vec<_>, String>>()?;
    SceneModel::new(model, &shared, about.clip_error, models)
}

/// The clips of a model for an [`AnimationState`].
#[derive(Clone, Copy)]
struct ClipsOf<'a> {
    model: Option<&'a SceneModel>,
    motion: Option<&'a RootMotion>,
}

impl ClipsOf<'_> {
    fn look(&self, how: &MotionMatching) -> Option<Result<Arc<MotionIndex>, String>> {
        let without = || "motion matching needs a RootMotion beside its Animation".to_owned();
        let motion = self.motion.ok_or_else(without);
        self.model.map(|model| model.moments(how, motion?))
    }
}

impl FindClips for ClipsOf<'_> {
    fn length(&self, clip: &str) -> Option<f32> {
        self.model?.duration(clip)
    }

    fn moments(&self, how: &MotionMatching) -> Option<Arc<MotionIndex>> {
        self.look(how)?.ok()
    }
}

/// Where `animation` is after it was watched for `seconds`, for a tool.
fn watched_for(
    clips: ClipsOf<'_>,
    animation: &Animation,
    animator: Option<&Animator>,
    mut seconds: f32,
) -> AnimationState {
    /// How long a clip that doesn't loop rests before it starts over.
    const PAUSE: f32 = 0.7;
    /// How long motion matching is shown before it starts over, and in which
    /// steps.
    const SHOWN: (f32, f32) = (10.0, 1.0 / 30.0);
    let mut animation = animation.clone();
    animation.playing = true;
    let mut state = AnimationState::default();
    if animator.is_some_and(|a| a.matching(&animation.clip).is_some()) {
        seconds %= SHOWN.0;
        while seconds > SHOWN.1 {
            state.advance(&animation, SHOWN.1, animator, clips);
            seconds -= SHOWN.1;
        }
    } else if !animation.looping
        && animation.speed != 0.0
        && let Some(length) = clips.length(&animation.clip)
    {
        seconds %= length / animation.speed.abs() + PAUSE;
    }
    state.advance(&animation, seconds, animator, clips);
    state
}

/// Plays the [`Animation`]s of models, and puts what is [`OnBone`] in its
/// place. The standard render plugin adds it; a server that wants their
/// events or [`RootMotion`] adds it too.
pub struct ModelPlugin;

/// The systems that move models' animations on, in `PostTick`: before
/// physics.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModelSystems;

impl Plugin for ModelPlugin {
    fn build(&self, app: &mut App) {
        // It also chooses clips by the rules of `Animator`s.
        app.add_plugins(crate::sprites::SpritePlugin);
        let files = app.world().resource::<AssetRoot>().0.clone();
        app.insert_resource(Models::new(files))
            .init_resource::<DrawnPoses>()
            .add_systems(
                PostTick,
                (animate, walk)
                    .chain()
                    .in_set(ModelSystems)
                    .after(crate::animator::choose),
            )
            .add_systems(
                Extract,
                (find_poses, follow_bones)
                    .chain()
                    .in_set(MotionSystems)
                    .after(quasar_components::motion::extract_transforms),
            );
        #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
        app.configure_sets(
            PostTick,
            ModelSystems.before(crate::physics::PhysicsSystems),
        );
        #[cfg(feature = "physics-3d")]
        crate::ragdolls::add(app);
        app.configure_sets(
            PostTick,
            ModelSystems.before(quasar_components::propagate_transforms),
        );
    }
}

/// How one model is posed in this frame.
#[derive(Clone, Debug)]
pub struct DrawnPose {
    pub model: Arc<SceneModel>,
    /// Where its animation is, if it has one.
    pub animation: Option<AnimationState>,
    pub changes: PoseChanges,
}

impl DrawnPose {
    /// Every node's matrix in the model's space.
    pub fn matrices(&self) -> Vec<Matrix> {
        (self.model).changed_pose(self.animation.as_ref(), &self.changes)
    }
}

/// How the models that move are posed in this frame (a resource). Written in
/// `Extract`, in [`MotionSystems`].
#[derive(Resource, Clone, Debug, Default)]
pub struct DrawnPoses {
    poses: HashMap<Entity, DrawnPose>,
}

impl DrawnPoses {
    /// The pose of `entity`, or nothing if it is drawn as its file has it.
    pub fn get(&self, entity: Entity) -> Option<&DrawnPose> {
        self.poses.get(&entity)
    }

    /// The entities with a pose of their own.
    pub fn entities(&self) -> impl Iterator<Item = Entity> {
        self.poses.keys().copied()
    }
}

/// The bodies that the parts of a [`Ragdoll`] make for `model`.
pub(crate) fn bodies_of(
    model: &SceneModel,
    ragdoll: &Ragdoll,
) -> Result<quasar_animation::Ragdoll, String> {
    let rig = model.rig().ok_or("the model has no bones")?;
    let mut parts = Vec::with_capacity(ragdoll.parts.len());
    for part in &ragdoll.parts {
        let bone = rig.find(&part.bone);
        let bone = bone.ok_or_else(|| format!("the model has no bone called {:?}", part.bone))?;
        parts.push((bone, part));
    }
    let bodies = quasar_animation::Ragdoll::with_bones(rig.skeleton(), &parts);
    bodies.map_err(|e| e.to_string())
}

/// One body of a [`Ragdoll`] as a tool shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimbShape {
    /// Where it starts, in the model's space. It goes on along its Y.
    pub place: quasar_animation::Transform,
    pub radius: f32,
    pub length: f32,
}

/// The bodies of a figure's [`Ragdoll`] in the pose that it is drawn in, for a
/// tool. None if its parts don't fit its model.
pub fn limb_shapes(world: &World, figure: Entity) -> Vec<LimbShape> {
    let shapes = || {
        let ragdoll = world.get::<Ragdoll>(figure)?;
        let (_, path) = model_of((figure, world.get::<Mesh>(figure)?))?;
        let model = world.get_resource::<Models>()?.get(&path).ok()?;
        let bodies = bodies_of(&model, ragdoll).ok()?;
        let drawn = world.get_resource::<DrawnPoses>();
        let pose = match drawn.and_then(|d| d.get(figure)) {
            Some(pose) => model.bones(pose.animation.as_ref(), &pose.changes)?,
            None => model.bones(None, &PoseChanges::default())?,
        };
        let places = bodies.places(model.rig()?.skeleton(), &pose);
        let shape = |(body, place): (&quasar_animation::RagdollBody, _)| LimbShape {
            place,
            radius: body.radius,
            length: body.length,
        };
        Some(bodies.bodies().iter().zip(places).map(shape).collect())
    };
    shapes().unwrap_or_default()
}

/// How `entity` is posed after this tick and before it, with what
/// [`MovesBone`]s do to it now.
#[cfg(feature = "physics-3d")]
pub(crate) fn poses_now(
    world: &mut World,
    entity: Entity,
) -> Option<(Arc<SceneModel>, [SkeletonPose; 2])> {
    let (_, path) = model_of((entity, world.get::<Mesh>(entity)?))?;
    let model = world.get_resource::<Models>()?.get(&path).ok()?;
    let mut moving = world.query::<(Entity, &MovesBone)>();
    let mut moving: Vec<_> = (moving.iter(world))
        .filter(|(_, m)| m.weight > 0.0)
        .map(|(e, m)| (m.order, e))
        .collect();
    moving.sort_unstable();
    let world: &World = world;
    let rig_of = |e| (e == entity).then(|| model.rig()).flatten();
    let local = |e| world.get::<Transform>(e).copied().unwrap_or_default();
    let steps = moving.iter().filter_map(|(_, e)| {
        let moves = world.get::<MovesBone>(*e)?;
        Some(step_of(world, &rig_of, &local, *e, moves)?.1)
    });
    let changes = PoseChanges {
        stays: world.get::<RootMotion>(entity).cloned(),
        steps: steps.collect(),
    };
    let state = world.get::<AnimationState>(entity);
    let state = state.filter(|s| s.duration > 0.0);
    let before = state.map(|s| s.before(1.0));
    let poses = [
        model.bones(state, &changes)?,
        model.bones(before.as_ref(), &changes)?,
    ];
    Some((model, poses))
}

/// `Extract`: finds [`DrawnPoses`].
fn find_poses(
    world: &mut World,
    mut models_shown: Local<Vec<(Entity, String)>>,
    mut printed: Local<HashSet<(Entity, String)>>,
) {
    let mut moving = world.query::<(Entity, &MovesBone)>();
    let mut moving: Vec<_> = (moving.iter(world))
        .filter(|(_, m)| m.weight > 0.0)
        .map(|(e, m)| (m.order, e))
        .collect();
    moving.sort_unstable();
    // Models with an animation, and those that have something else that can
    // pose them.
    let mut animated = world.query_filtered::<(Entity, &Mesh), With<Animation>>();
    models_shown.clear();
    models_shown.extend(animated.iter(world).filter_map(model_of));
    for (_, entity) in &moving {
        let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
        let above = std::iter::successors(above(entity), above);
        let models = above.filter_map(|e| model_of((e, world.get::<Mesh>(e)?)));
        models_shown.extend(models);
    }
    #[cfg(feature = "physics-3d")]
    let limp = crate::ragdolls::limp(world);
    #[cfg(feature = "physics-3d")]
    models_shown.extend(limp.iter().filter_map(|e| model_of((*e, world.get(*e)?))));
    let Some(models) = world.get_resource::<Models>() else {
        return;
    };
    let ahead = world.get_resource::<DrawnTransforms>();
    let ahead = ahead.map_or(0.0, DrawnTransforms::ahead);
    let mut poses: HashMap<Entity, DrawnPose> = HashMap::with_capacity(models_shown.len());
    for (entity, path) in models_shown.drain(..) {
        if poses.contains_key(&entity) {
            continue;
        }
        let Some(model) = models.get(&path).ok().filter(|m| m.is_posable()) else {
            continue;
        };
        let animation = world.get::<Animation>(entity);
        let state = animation.zip(world.get::<AnimationState>(entity));
        let pose = DrawnPose {
            animation: state.map(|(a, s)| shown(&model, world, ahead, entity, a, s)),
            changes: PoseChanges {
                stays: world.get::<RootMotion>(entity).cloned(),
                steps: Vec::new(),
            },
            model,
        };
        poses.insert(entity, pose);
    }
    for (_, entity) in moving {
        let Some(moves) = world.get::<MovesBone>(entity) else {
            continue;
        };
        let rig_of = |e| poses.get(&e).and_then(|p| p.model.rig());
        let local = |e| DrawnTransforms::local(world, e).unwrap_or_default();
        match step_of(world, &rig_of, &local, entity, moves) {
            Some((model, step)) => {
                let pose = poses.get_mut(&model).expect("it was just there");
                pose.changes.steps.push(step);
            }
            None if !moves.bone.is_empty() && printed.insert((entity, moves.bone.clone())) => {
                eprintln!(
                    "MovesBone: no model above it has a bone called {:?}",
                    moves.bone
                );
            }
            None => {}
        }
    }
    // Physics has the last word.
    #[cfg(feature = "physics-3d")]
    for entity in limp {
        if let Some(pose) = poses.get_mut(&entity) {
            let steps = crate::ragdolls::steps(world, entity, ahead);
            pose.changes.steps.extend(steps);
        }
    }
    world.insert_resource(DrawnPoses { poses });
}

fn model_of((entity, mesh): (Entity, &Mesh)) -> Option<(Entity, String)> {
    match &mesh.shape {
        Shape::Model(path) => Some((entity, path.clone())),
        _ => None,
    }
}

/// The model whose bone `entity` moves, and how. `local` says where things
/// are on their parents.
fn step_of<'a>(
    world: &World,
    rig_of: &dyn Fn(Entity) -> Option<&'a ModelRig>,
    local: &dyn Fn(Entity) -> Transform,
    entity: Entity,
    moves: &MovesBone,
) -> Option<(Entity, BoneStep)> {
    let own = local(entity);
    let mut place = own.affine();
    let mut below = entity;
    loop {
        let model = world.get::<ChildOf>(below)?.parent();
        if let Some((rig, bone)) = rig_of(model).and_then(|r| Some((r, r.find(&moves.bone)?))) {
            let on = world.get::<OnBone>(below);
            let on = on.and_then(|on| rig.find(&on.bone));
            let (_, rotation, translation) = place.to_scale_rotation_translation();
            let target = quasar_animation::Transform::from_glam(translation, rotation, own.scale);
            let step = BoneStep {
                on,
                weight: moves.weight,
                ..BoneStep::new(bone, moves.change.clone(), target)
            };
            return Some((model, step));
        }
        place = local(model).affine() * place;
        below = model;
    }
}

/// Where the animation of `entity` is as it is drawn now.
fn shown(
    model: &SceneModel,
    world: &World,
    ahead: f32,
    entity: Entity,
    animation: &Animation,
    state: &AnimationState,
) -> AnimationState {
    let preview = world.get_resource::<PreviewAnimations>();
    let animator = world.get::<Animator>(entity);
    let clips = ClipsOf {
        model: Some(model),
        motion: world.get(entity),
    };
    if let Some(seconds) = preview.and_then(|p| p.0.get(&entity)) {
        watched_for(clips, animation, animator, *seconds)
    } else if state.duration > 0.0 {
        state.before(ahead)
    } else {
        // Not started (an editor's scene): its first pose.
        watched_for(clips, animation, animator, 0.0)
    }
}
/// `Extract`: puts everything that is [`OnBone`] where its bone is drawn.
/// `printed` are the ones that said what is wrong.
fn follow_bones(world: &mut World, mut printed: Local<HashSet<(Entity, String)>>) {
    let mut found = world.query::<(Entity, &OnBone, &ChildOf)>();
    let depth = |mut entity: Entity| {
        let above = |e| world.get::<ChildOf>(e).map(ChildOf::parent);
        std::iter::from_fn(|| above(entity).inspect(|up| entity = *up)).count()
    };
    // Something on a bone can have bones itself.
    let mut found: Vec<_> = (found.iter(world))
        .map(|(e, on, of)| (depth(e), e, on.bone.clone(), of.parent()))
        .collect();
    found.sort_unstable();
    let mut poses: HashMap<Entity, (Arc<SceneModel>, Vec<Matrix>)> = HashMap::new();
    for (_, entity, bone, parent) in found {
        if let std::collections::hash_map::Entry::Vacant(entry) = poses.entry(parent) {
            let drawn = world
                .get_resource::<DrawnPoses>()
                .and_then(|p| p.get(parent));
            if let Some(pose) = drawn {
                entry.insert((pose.model.clone(), pose.matrices()));
            } else {
                let mesh = world.get::<Mesh>(parent).map(|m| (parent, m));
                let models = world.get_resource::<Models>();
                let model = mesh.and_then(model_of).zip(models);
                let Some(Ok(model)) = model.map(|((_, path), models)| models.get(&path)) else {
                    continue;
                };
                let pose = model.pose(None);
                entry.insert((model, pose));
            }
        }
        let (model, pose) = &poses[&parent];
        let Some(bone) = model.node(pose, &bone) else {
            if !bone.is_empty() && printed.insert((entity, bone.clone())) {
                eprintln!("OnBone: the model has no bone called {bone:?}");
            }
            continue;
        };
        let (Some(global), Some(local)) = (
            world.get::<GlobalTransform>(parent),
            DrawnTransforms::local(world, entity),
        ) else {
            continue;
        };
        let drawn = world.get_resource::<DrawnTransforms>();
        let parent = drawn.map_or(*global, |d| d.get(parent, global)).0;
        let (_, turn, at) = Mat4::from_cols_array_2d(&bone).to_scale_rotation_translation();
        let place = parent * Affine3A::from_rotation_translation(turn, at) * local.affine();
        DrawnTransforms::place(world, entity, place);
    }
}

/// `PostTick`: moves every [`Animation`] on.
#[allow(clippy::type_complexity)]
fn animate(
    models: Res<Models>,
    clock: Res<Clock>,
    mut entities: Query<(
        Entity,
        &Mesh,
        &Animation,
        &mut AnimationState,
        Option<&mut AnimationLayers>,
        Option<&AnimationEvents>,
        (Option<&Animator>, Option<&RootMotion>),
    )>,
    mut events: MessageWriter<AnimationEvent>,
    mut printed: Local<HashSet<(Entity, String)>>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    let mut told = Vec::new();
    for (entity, mesh, animation, mut state, mut layers, marks, (animator, motion)) in &mut entities
    {
        let Shape::Model(path) = &mesh.shape else {
            continue;
        };
        let model = match models.get(path) {
            Ok(model) => Some(model),
            Err(e) => {
                if printed.insert((entity, e.clone())) {
                    eprintln!("Animation: {path}: {e}");
                }
                None
            }
        };
        let clips = ClipsOf {
            model: model.as_deref(),
            motion,
        };
        state.advance(animation, seconds, animator, clips);
        if let Some(layers) = &mut layers {
            for bone in state.advance_layers(layers, seconds, animator, clips) {
                layers.stop(&bone);
            }
        }
        let Some(model) = &model else { continue };
        for LayerState { bone, .. } in &state.layers {
            if model.data.node_index(bone).is_none() && printed.insert((entity, bone.clone())) {
                eprintln!("AnimationLayers: {path} has no bone called {bone:?}");
            }
        }
        let how = animator.and_then(|a| a.matching(&state.clip));
        if let Some(how) = how.filter(|_| state.matched.is_empty())
            && let Some(Err(e)) = clips.look(how)
            && printed.insert((entity, e.clone()))
        {
            eprintln!("Animator: {path}: {:?}: {e}", state.clip);
        }
        let Some(marks) = marks else { continue };
        let first = model.clips().next().map_or("", |(name, _)| name);
        for (clip, event) in marks.passed(&state, first) {
            told.push(AnimationEvent {
                entity,
                clip: clip.to_owned(),
                event: event.to_owned(),
            });
        }
    }
    // In an order that is the same in every run.
    told.sort_by_key(|event| event.entity);
    events.write_batch(told);
}

/// `PostTick`: moves everything with [`RootMotion`] by what its clips do.
#[allow(clippy::type_complexity)]
fn walk(
    models: Res<Models>,
    clock: Res<Clock>,
    mut entities: Query<(
        Entity,
        &Mesh,
        &AnimationState,
        &RootMotion,
        &mut RootMoved,
        &mut Transform,
        Option<&mut Character>,
        // The host moves these.
        (Has<Replica>, Has<Mine>),
    )>,
    places: Query<&GlobalTransform>,
    parents: Query<&ChildOf>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    for (entity, mesh, state, motion, mut out, mut at, character, (replica, mine)) in &mut entities
    {
        let Shape::Model(path) = &mesh.shape else {
            continue;
        };
        let moved = models.get(path).map(|m| m.moved(state, motion));
        let moved = moved.unwrap_or_default();
        out.set_if_neq(moved);
        if motion.moves == RootMoves::Nothing || (replica && !mine) {
            continue;
        }
        let way = at.rotation * (at.scale * moved.translation);
        match (motion.moves, character) {
            (RootMoves::Character, Some(mut character)) => {
                // Where it walks counts in the world's directions.
                let above = parents.get(entity).ok();
                let above = above.and_then(|p| places.get(p.parent()).ok());
                let way = above.map_or(way, |g| g.0.transform_vector3(way));
                let walk = Vec3::new(way.x, 0.0, way.z) / seconds;
                if character.walk != walk {
                    character.walk = walk;
                }
            }
            (RootMoves::Transform, _) if way != Vec3::ZERO => at.translation += way,
            _ => {}
        }
        if moved.rotation != Quat::IDENTITY {
            at.rotation = (at.rotation * moved.rotation).normalize();
        }
    }
}
