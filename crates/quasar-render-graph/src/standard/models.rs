//! Models with their skeletons and animation clips, loaded once and shared
//! by the game's world (how long is a clip?) and the renderer (what does it
//! look like now?).
use quasar_animation::model::{clip_from_model, node_bone_name};
use quasar_animation::{BONE_SCALE_SUFFIX, Track, Value};
use quasar_assets::Handle;
use quasar_assets::model::{Model3D, trs_matrix};
use quasar_components::render::{Animation, AnimationState, Mesh, Shape};
use quasar_ecs::prelude::*;
use quasar_runtime::{Clock, FrameTime};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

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

    /// Every node's matrix in the model's space, in the pose of `state` (as
    /// the file has it without one).
    pub fn pose(&self, state: Option<&AnimationState>) -> Vec<Matrix> {
        let clip = state.and_then(|s| self.find(&s.clip));
        let mut locals = self.locals(clip, state.map_or(0.0, |s| s.time));
        if let Some((state, (name, time))) = state.and_then(|s| s.previous.as_ref().map(|p| (s, p)))
            && let Some(clip) = self.find(name)
        {
            let weight = state.weight.clamp(0.0, 1.0);
            // Eases in and out.
            let weight = weight * weight * (3.0 - 2.0 * weight);
            for (to, from) in locals.iter_mut().zip(self.locals(Some(clip), *time)) {
                to.translation = mix(from.translation, to.translation, weight);
                to.rotation = mix_rotation(from.rotation, to.rotation, weight);
                to.scale = mix(from.scale, to.scale, weight);
            }
        }
        self.data.world_transforms(|n| {
            let l = &locals[n];
            Some(trs_matrix(l.translation, l.rotation, l.scale))
        })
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

struct Entry {
    model: Result<Arc<SceneModel>, String>,
    at: Instant,
}

impl Entry {
    fn new(model: Result<Arc<SceneModel>, String>) -> Self {
        Self {
            model,
            at: Instant::now(),
        }
    }
}

/// The models of the asset folder, by path (a resource). Each file is read
/// once, when it is first needed; one that failed is tried again a second
/// later at the earliest.
#[derive(Resource, Clone, Default)]
pub struct Models {
    root: PathBuf,
    entries: Arc<Mutex<HashMap<String, Entry>>>,
}

/// A model in use: its full path, the file's time, and the model.
type InUse = (PathBuf, Option<SystemTime>, Weak<SceneModel>);

/// Models in use anywhere in this process, so an editor that rebuilds its
/// preview world doesn't read them again.
static SHARED: Mutex<Vec<InUse>> = Mutex::new(Vec::new());

impl Models {
    /// Reads models from the folder `root`.
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            entries: Arc::default(),
        }
    }

    /// The model at `path` in the asset folder, or why it did not load.
    pub fn get(&self, path: &str) -> Result<Arc<SceneModel>, String> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries.get_mut(path)
            && (entry.at.elapsed() < RETRY || entry.model.is_ok())
        {
            let waits = entry.model.as_ref().is_ok_and(|m| m.missing().is_some());
            if !waits || entry.at.elapsed() < RETRY {
                return entry.model.clone();
            }
            // Read again once one of the pictures it lacks is there.
            entry.at = Instant::now();
            let lacks = entry.model.iter().flat_map(|m| &m.data.missing_images);
            if !lacks.clone().any(|(file, _)| self.root.join(file).exists()) {
                return entry.model.clone();
            }
        }
        let model = load(&self.root, path);
        entries.insert(path.to_owned(), Entry::new(model.clone()));
        model
    }

    /// Reads the file ahead, on any thread, without stopping others from
    /// getting theirs.
    pub fn read(&self, file: &Path) {
        let path = file.strip_prefix(&self.root).ok().and_then(Path::to_str);
        let Some(path) = path else { return };
        let lock = || self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if lock().get(path).is_none_or(|e| e.model.is_err()) {
            let model = load(&self.root, path);
            lock().insert(path.to_owned(), Entry::new(model));
        }
    }
}

fn load(root: &Path, path: &str) -> Result<Arc<SceneModel>, String> {
    let file = root.join(path);
    let changed = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
    {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, _, m)| m.strong_count() > 0);
        let known = shared
            .iter()
            .find(|(f, t, _)| *f == file && *t == changed)
            .and_then(|(_, _, m)| m.upgrade());
        if let Some(model) = known {
            return Ok(model);
        }
    }
    let mut server = quasar_assets::AssetServer::new();
    server.register(quasar_assets::GltfLoader::lenient());
    server.mount_file("", root).map_err(|e| e.to_string())?;
    let handle = server
        .load::<quasar_assets::GltfLoader>(path)
        .map_err(|e| e.message().to_owned())?;
    let model = Arc::new(SceneModel::new(handle)?);
    // One without its pictures is read again when they are there.
    if model.missing().is_none() {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.push((file, changed, Arc::downgrade(&model)));
    }
    Ok(model)
}

/// Where `animation` is after it was watched for `seconds`, for a tool.
pub(super) fn watched(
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

/// `Frame`: moves every [`Animation`] on.
pub(super) fn animate(
    models: Option<Res<Models>>,
    clock: Res<Clock>,
    time: Res<FrameTime>,
    mut entities: Query<(&Mesh, &Animation, &mut AnimationState)>,
) {
    let Some(models) = models else { return };
    if clock.is_frozen() {
        return;
    }
    let seconds = time.delta.as_secs_f32();
    for (mesh, animation, mut state) in &mut entities {
        let Shape::Model(path) = &mesh.shape else {
            continue;
        };
        let model = models.get(path).ok();
        state.advance(animation, seconds, |clip| {
            model.as_ref().and_then(|m| m.duration(clip))
        });
    }
}
