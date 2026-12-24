//! Models with their skeletons and animation clips, loaded once and shared
//! by the game's world (how long is a clip?) and the renderer (what does it
//! look like now?).
use quasar_animation::model::{clip_from_model, node_bone_name};
use quasar_animation::{BONE_SCALE_SUFFIX, Track, Value};
use quasar_assets::model::{Model3D, trs_matrix};
use quasar_assets::{AssetCache, AssetFiles, Handle, ReadAhead, Seen};
use quasar_components::render::{
    Animation, AnimationState, Mesh, OnBone, PreviewAnimations, Shape,
};
use quasar_components::{
    AnimationEvent, AnimationEvents, AnimationLayers, DrawnTransforms, GlobalTransform, LayerState,
};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Mat4};
use quasar_runtime::{Clock, FrameTime};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

/// How long a file that did not load is left alone.
pub(super) const RETRY: Duration = Duration::from_secs(1);

type Matrix = [[f32; 4]; 4];

struct ModelClip {
    name: String,
    duration: f32,
    /// Each with the node it moves.
    tracks: Vec<(usize, Track)>,
}

/// A loaded model file.
pub struct SceneModel {
    data: Handle<Model3D>,
    clips: Vec<ModelClip>,
    /// Room the skinned parts take in the model's space, in any clip.
    skin_bounds: Option<([f32; 3], [f32; 3])>,
}

impl std::fmt::Debug for SceneModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneModel")
            .field("clips", &self.clips().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// A node's own transform.
#[derive(Clone, Copy)]
struct Local {
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}

fn mix<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn mix_rotation(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let (a, b) = (
        quasar_math::Quat::from_array(a),
        quasar_math::Quat::from_array(b),
    );
    a.slerp(b, t).to_array()
}

impl Local {
    /// Part of the way to `to`, easing in and out.
    fn toward(&self, to: &Self, weight: f32) -> Self {
        let weight = weight.clamp(0.0, 1.0);
        let weight = weight * weight * (3.0 - 2.0 * weight);
        Self {
            translation: mix(self.translation, to.translation, weight),
            rotation: mix_rotation(self.rotation, to.rotation, weight),
            scale: mix(self.scale, to.scale, weight),
        }
    }
}

impl SceneModel {
    fn new(data: Handle<Model3D>) -> Result<Self, String> {
        let nodes: HashMap<String, usize> = (0..data.nodes.len())
            .map(|n| (node_bone_name(&data, n), n))
            .collect();
        let mut clips = Vec::new();
        for (i, source) in data.animations.iter().enumerate() {
            // Only animated morph targets, for example.
            if source.channels.is_empty() {
                continue;
            }
            let clip = clip_from_model(&data, i)
                .map_err(|e| format!("animation {:?}: {e}", source.name))?;
            let tracks = clip.tracks().iter().filter_map(|t| {
                let (node, _) = t.property().strip_prefix("bone.")?.rsplit_once('.')?;
                Some((*nodes.get(node)?, t.clone()))
            });
            clips.push(ModelClip {
                name: source.name.clone(),
                duration: clip.duration(),
                tracks: tracks.collect(),
            });
        }
        let mut model = Self {
            data,
            clips,
            skin_bounds: None,
        };
        model.skin_bounds = model.room();
        Ok(model)
    }

    /// The model's geometry, nodes and skins.
    pub fn data(&self) -> &Model3D {
        &self.data
    }

    /// Which picture it is drawn without, if one is missing.
    pub(super) fn missing(&self) -> Option<String> {
        let (file, why) = self.data.missing_images.first()?;
        Some(format!("needs {file}: {why}"))
    }

    /// The names and lengths in seconds of its animation clips.
    pub fn clips(&self) -> impl Iterator<Item = (&str, f32)> {
        self.clips.iter().map(|c| (c.name.as_str(), c.duration))
    }

    fn find(&self, clip: &str) -> Option<&ModelClip> {
        if clip.is_empty() {
            return self.clips.first();
        }
        self.clips.iter().find(|c| c.name == clip)
    }

    /// The length of `clip` (the first clip when empty).
    pub fn duration(&self, clip: &str) -> Option<f32> {
        self.find(clip).map(|c| c.duration)
    }

    /// Whether something in it can move: bones or clips.
    pub fn is_posable(&self) -> bool {
        !self.data.skins.is_empty() || !self.clips.is_empty()
    }

    pub(super) fn skin_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.skin_bounds
    }

    fn locals(&self, clip: Option<&ModelClip>, time: f32) -> Vec<Local> {
        let mut out: Vec<Local> = self
            .data
            .nodes
            .iter()
            .map(|n| Local {
                translation: n.translation,
                rotation: n.rotation,
                scale: n.scale,
            })
            .collect();
        for (node, track) in clip.into_iter().flat_map(|c| &c.tracks) {
            let Some(local) = out.get_mut(*node) else {
                continue;
            };
            match track.sample(time) {
                Value::Quat(v) => local.rotation = v,
                Value::Vec3(v) if track.property().ends_with(BONE_SCALE_SUFFIX) => local.scale = v,
                Value::Vec3(v) => local.translation = v,
                _ => {}
            }
        }
        out
    }

    /// Whether `node` is `bone`, or on it.
    fn is_on(&self, node: usize, bone: usize) -> bool {
        let nodes = &self.data.nodes;
        // A file could go round in circles.
        std::iter::successors(Some(node), |n| nodes[*n].parent)
            .take(nodes.len())
            .any(|n| n == bone)
    }

    /// Lays the clips of the layers over the pose, those nearer the top of
    /// the model first.
    fn lay_over(&self, locals: &mut [Local], state: &AnimationState) {
        let bones = state.layers.iter().filter_map(|layer| {
            let bone = self.data.node_index(&layer.bone)?;
            let above = (0..self.data.nodes.len()).filter(|n| self.is_on(bone, *n));
            Some((above.count(), bone, layer))
        });
        let mut bones: Vec<_> = bones.collect();
        bones.sort_by_key(|(depth, ..)| *depth);
        for (_, bone, layer) in bones {
            let state = &layer.state;
            let names = [Some(&state.clip), state.previous.as_ref().map(|p| &p.0)];
            let clips = names.into_iter().flatten().filter_map(|c| self.find(c));
            let mut moved: Vec<usize> = clips.flat_map(|c| c.tracks.iter().map(|t| t.0)).collect();
            moved.sort_unstable();
            moved.dedup();
            let over = self.blended(state);
            for node in moved.into_iter().filter(|n| self.is_on(*n, bone)) {
                locals[node] = locals[node].toward(&over[node], layer.weight);
            }
        }
    }

    /// Every node's matrix in the model's space, in the pose of `state` (as
    /// the file has it without one).
    pub fn pose(&self, state: Option<&AnimationState>) -> Vec<Matrix> {
        let locals = match state {
            Some(state) => {
                let mut locals = self.blended(state);
                self.lay_over(&mut locals, state);
                locals
            }
            None => self.locals(None, 0.0),
        };
        self.data.world_transforms(|n| {
            let l = &locals[n];
            Some(trs_matrix(l.translation, l.rotation, l.scale))
        })
    }

    /// The clip of `state`, and the one it fades from.
    fn blended(&self, state: &AnimationState) -> Vec<Local> {
        let clip = self.find(&state.clip);
        let mut locals = self.locals(clip, state.time);
        if let Some((name, time)) = &state.previous
            && let Some(clip) = self.find(name)
        {
            for (to, from) in locals.iter_mut().zip(self.locals(Some(clip), *time)) {
                *to = from.toward(to, state.weight);
            }
        }
        locals
    }

    /// Finds [`Self::skin_bounds`]: where the joints go in every clip, and
    /// room for the skin around them.
    fn room(&self) -> Option<([f32; 3], [f32; 3])> {
        if self.data.skins.is_empty() {
            return None;
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut include = |p: [f32; 3]| {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        };
        // How far the skin reaches from the joint that moves it.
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
        let mut joints: Vec<usize> = self
            .data
            .skins
            .iter()
            .flat_map(|s| s.joints.iter().copied())
            .collect();
        joints.sort_unstable();
        joints.dedup();
        let mut poses = vec![rest];
        for clip in &self.clips {
            const LOOKS: usize = 12;
            for i in 0..=LOOKS {
                let time = clip.duration * i as f32 / LOOKS as f32;
                let state = AnimationState::at(clip.name.clone(), time);
                poses.push(self.pose(Some(&state)));
            }
        }
        for pose in &poses {
            for j in &joints {
                let m = pose[*j][3];
                include([m[0], m[1], m[2]]);
            }
        }
        let bounds = (min.map(|v| v - reach), max.map(|v| v + reach));
        let all = bounds.0.iter().chain(&bounds.1);
        all.copied().all(f32::is_finite).then_some(bounds)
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
}

/// A model in use: its path, its files, and the model.
type InUse = (String, Seen, Weak<SceneModel>);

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
        }
    }

    /// The model at `path`, or why it did not load.
    pub fn get(&self, path: &str) -> Result<Arc<SceneModel>, String> {
        let mut models = self.models.lock().unwrap_or_else(PoisonError::into_inner);
        let found = models.get(&self.files, path, |files, path| {
            match self.ahead.take(files, path) {
                Some(model) => Ok(model),
                None => load(files, path),
            }
        });
        found.content.clone()
    }

    /// Reads the file ahead, on any thread, without stopping others from
    /// getting theirs.
    pub fn read(&self, path: &str) {
        (self.ahead).read(&self.files, path, |files, path| load(files, path).ok());
    }
}

fn load(files: &AssetFiles, path: &str) -> Result<Arc<SceneModel>, String> {
    let shared = || SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    shared().retain(|(.., model)| model.strong_count() > 0);
    let known = shared()
        .iter()
        .filter(|(p, seen, _)| p == path && seen.is_current(files))
        .find_map(|(_, seen, model)| Some((seen.clone(), model.upgrade()?)));
    if let Some((seen, model)) = known {
        files.note(&seen);
        return Ok(model);
    }
    let (handle, seen) = files.watch(|files| Model3D::read(files, path));
    let model = Arc::new(SceneModel::new(
        handle.map_err(|e| e.message().to_owned())?,
    )?);
    shared().push((path.to_owned(), seen, Arc::downgrade(&model)));
    Ok(model)
}

/// Where `animation` is after it was watched for `seconds`, for a tool.
fn watched_for(
    models: &Models,
    mesh: &Mesh,
    animation: &Animation,
    mut seconds: f32,
) -> AnimationState {
    /// How long a clip that doesn't loop rests before it starts over.
    const PAUSE: f32 = 0.7;
    let model = match &mesh.shape {
        Shape::Model(path) => models.get(path).ok(),
        _ => None,
    };
    let length = |clip: &str| model.as_ref().and_then(|m| m.duration(clip));
    let mut animation = animation.clone();
    animation.playing = true;
    if !animation.looping
        && animation.speed != 0.0
        && let Some(length) = length(&animation.clip)
    {
        seconds %= length / animation.speed.abs() + PAUSE;
    }
    let mut state = AnimationState::default();
    state.advance(&animation, seconds, length);
    state
}

/// Where the animation of `entity` is as it is drawn now.
pub(super) fn shown(
    models: Option<&Models>,
    preview: Option<&PreviewAnimations>,
    entity: Entity,
    mesh: &Mesh,
    animation: &Animation,
    state: &AnimationState,
) -> AnimationState {
    let watched = preview.and_then(|p| p.0.get(&entity));
    if let (Some(seconds), Some(models)) = (watched, models) {
        watched_for(models, mesh, animation, *seconds)
    } else if state.duration > 0.0 {
        state.clone()
    } else {
        // Not started (an editor's scene): its first pose.
        AnimationState::at(animation.clip.clone(), 0.0)
    }
}

/// `Extract`: puts everything that is [`OnBone`] where its bone is drawn.
/// `printed` are the ones that said what is wrong.
pub(super) fn follow_bones(
    world: &mut World,
    mut printed: quasar_ecs::prelude::Local<HashSet<(Entity, String)>>,
) {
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
            let models = world.get_resource::<Models>();
            let mesh = world.get::<Mesh>(parent);
            let (Some(models), Some(mesh)) = (models, mesh) else {
                continue;
            };
            let Shape::Model(path) = &mesh.shape else {
                continue;
            };
            let Ok(model) = models.get(path) else {
                continue;
            };
            let animation = world.get::<Animation>(parent);
            let state = animation.zip(world.get::<AnimationState>(parent));
            let preview = world.get_resource::<PreviewAnimations>();
            let state = state.map(|(a, s)| shown(Some(models), preview, parent, mesh, a, s));
            let pose = model.pose(state.as_ref());
            entry.insert((model, pose));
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

/// `Frame`: moves every [`Animation`] on.
#[allow(clippy::type_complexity)]
pub(super) fn animate(
    models: Option<Res<Models>>,
    clock: Res<Clock>,
    time: Res<FrameTime>,
    mut entities: Query<(
        Entity,
        &Mesh,
        &Animation,
        &mut AnimationState,
        Option<&mut AnimationLayers>,
        Option<&AnimationEvents>,
    )>,
    mut events: MessageWriter<AnimationEvent>,
    mut printed: quasar_ecs::prelude::Local<HashSet<(Entity, String)>>,
) {
    let Some(models) = models else { return };
    let seconds = clock.shown(time.delta).as_secs_f32();
    if clock.is_frozen() && seconds == 0.0 {
        return;
    }
    for (entity, mesh, animation, mut state, mut layers, marks) in &mut entities {
        let Shape::Model(path) = &mesh.shape else {
            continue;
        };
        let model = models.get(path).ok();
        let duration = |clip: &str| model.as_ref().and_then(|m| m.duration(clip));
        state.advance(animation, seconds, duration);
        if let Some(layers) = &mut layers {
            for bone in state.advance_layers(layers, seconds, duration) {
                layers.stop(&bone);
            }
        }
        let Some(model) = &model else { continue };
        for LayerState { bone, .. } in &state.layers {
            if model.data.node_index(bone).is_none() && printed.insert((entity, bone.clone())) {
                eprintln!("AnimationLayers: {path} has no bone called {bone:?}");
            }
        }
        let Some(marks) = marks else { continue };
        let first = model.clips().next().map_or("", |(name, _)| name);
        for (clip, event) in marks.passed(&state, first) {
            events.write(AnimationEvent {
                entity,
                clip: clip.to_owned(),
                event: event.to_owned(),
            });
        }
    }
}
