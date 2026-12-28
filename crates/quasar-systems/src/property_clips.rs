//! Clips that change components in a running game: [`PropertyClipPlugin`]
//! reads the files that [`PropertyClips`] name, and writes what the
//! [`Animation`]s beside them play. The standard renderer adds it; a server
//! adds it itself.
pub use quasar_animation::ClipSet;
pub use quasar_components::PropertyClips;

use crate::files::text;
use crate::sprites::SHEET;
use quasar_animation::{Clip, Pose, Value};
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::animator::Animator;
use quasar_components::render::{Animation, AnimationState, Mesh, Shape, Sprite};
use quasar_components::sprites::AnimationEvent;
use quasar_components::{AssetRoot, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{EulerRot, Quat, Vec3};
use quasar_reflect::reflect_change;
use quasar_runtime::{App, Clock, Plugin, PostTick};
use quasar_scene::ecs::SceneId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The files that were read (a resource).
#[derive(Resource, Default)]
pub struct ClipSets {
    files: AssetCache<Arc<ClipSet>>,
}

impl ClipSets {
    /// The clips in the file `name`, or `None` when it can't be used. A file
    /// that changes is read again.
    pub fn get(&mut self, files: &AssetFiles, name: &str) -> Option<Arc<ClipSet>> {
        let read = |_: &AssetFiles, json: &str| {
            let set = serde_json::from_str(json).map_err(|e| e.to_string())?;
            Ok(Arc::new(set))
        };
        text(&mut self.files, files, name, "clips", read).cloned()
    }

    /// Why files could not be used, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files.problems()
    }
}

/// Plays [`PropertyClips`].
pub struct PropertyClipPlugin;

/// The systems that change what clips say, in `PostTick`: after other
/// animations, and before physics.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PropertyClipSystems;

impl Plugin for PropertyClipPlugin {
    fn build(&self, app: &mut App) {
        // It also chooses clips by the rules of `Animator`s.
        app.add_plugins(crate::sprites::SpritePlugin);
        app.init_resource::<ClipSets>().add_systems(
            PostTick,
            (advance, change)
                .chain()
                .in_set(PropertyClipSystems)
                .after(crate::sprites::SpriteSystems)
                .before(quasar_components::propagate_transforms),
        );
        #[cfg(feature = "models")]
        app.configure_sets(
            PostTick,
            PropertyClipSystems.after(crate::models::ModelSystems),
        );
        #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
        app.configure_sets(
            PostTick,
            PropertyClipSystems.before(crate::physics::PhysicsSystems),
        );
    }
}

/// Moves the [`Animation`]s on that belong to no model or sheet.
#[allow(clippy::type_complexity)]
fn advance(
    root: Res<AssetRoot>,
    clock: Res<Clock>,
    mut sets: ResMut<ClipSets>,
    mut entities: Query<(
        Entity,
        &PropertyClips,
        &Animation,
        &mut AnimationState,
        Option<&Animator>,
        Option<&Mesh>,
        Option<&Sprite>,
    )>,
    mut events: MessageWriter<AnimationEvent>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    let mut told = Vec::new();
    for (entity, clips, animation, mut state, animator, mesh, sprite) in &mut entities {
        let model = mesh.is_some_and(|m| matches!(m.shape, Shape::Model(_)));
        if model || sprite.is_some_and(|s| s.image.ends_with(SHEET)) {
            continue;
        }
        let Some(set) = sets.get(&root.0, &clips.file) else {
            continue;
        };
        let length = |clip: &str| set.get(clip).map(Clip::duration);
        state.advance(animation, seconds, animator, length);
        let Some(clip) = set.get(state.main_clip()) else {
            continue;
        };
        for marker in state.passed(clip.markers()) {
            told.push(AnimationEvent {
                entity,
                clip: clip.name().to_owned(),
                event: marker.name.clone(),
            });
        }
    }
    // In an order that is the same in every run.
    told.sort_by_key(|event| event.entity);
    events.write_batch(told);
}

/// Where the parts of entities are that clips change, and what was said to be
/// wrong.
#[derive(Default)]
struct Found {
    parts: HashMap<(Entity, String), Entity>,
    printed: HashSet<(Entity, String)>,
}

/// Writes what the clips say now.
fn change(
    world: &mut World,
    playing: &mut QueryState<(Entity, &PropertyClips, &AnimationState)>,
    mut found: Local<Found>,
) {
    let mut moving: Vec<_> = playing
        .iter(world)
        .filter(|(.., state)| state.clips().any(|c| c.from != c.to || c.rounds != 0))
        .map(|(entity, clips, _)| (entity, clips.file.clone()))
        .collect();
    if moving.is_empty() {
        return;
    }
    moving.sort_unstable();
    let files = world.resource::<AssetRoot>().0.clone();
    for (entity, file) in moving {
        let set = world.resource_mut::<ClipSets>().get(&files, &file);
        let (Some(set), Some(state)) = (set, world.get::<AnimationState>(entity)) else {
            continue;
        };
        let pose = pose(&set, state);
        for problem in write(world, &mut found.parts, entity, &pose) {
            if found.printed.insert((entity, problem.clone())) {
                eprintln!("{file}: {problem}");
            }
        }
    }
}

/// The values of all clips that play, as they fade or are blended.
fn pose(set: &ClipSet, state: &AnimationState) -> Pose {
    let mut pose = Pose::new();
    let mut sum = 0.0;
    for now in state.clips().filter(|c| c.weight > 0.0) {
        let Some(clip) = set.get(now.clip) else {
            continue;
        };
        sum += now.weight;
        pose = pose.blend(&clip.sample(now.to), now.weight / sum);
    }
    pose
}

/// Writes the values of `pose` into the entities they name, `entity` and
/// those below it. Gives what couldn't be written, and why.
fn write(
    world: &mut World,
    parts: &mut HashMap<(Entity, String), Entity>,
    entity: Entity,
    pose: &Pose,
) -> Vec<String> {
    let mut problems = Vec::new();
    // In the order of their names, so those of one component come together.
    let mut values = pose.iter().peekable();
    while let Some((property, value)) = values.next() {
        let (id, path) = property.split_once(':').unwrap_or(("", property));
        let component = path.split('.').next().unwrap_or(path);
        let whole = &property[..property.len() - path.len() + component.len()];
        let same = |other: &str| {
            other
                .strip_prefix(whole)
                .is_some_and(|r| r.starts_with('.'))
        };
        let mut fields = vec![(path, value)];
        while let Some((other, value)) = values.next_if(|(other, _)| same(other)) {
            fields.push((&other[property.len() - path.len()..], value));
        }
        let Some(part) = part(world, parts, entity, id) else {
            problems.push(format!("{property}: nothing below it is called {id:?}"));
            continue;
        };
        if component == "Transform"
            && let Some(mut at) = world.get_mut::<Transform>(part)
            && let Some(now) = moved(*at, &fields)
        {
            at.set_if_neq(now);
            continue;
        }
        let of = &property[..property.len() - path.len()];
        let change = |now: &mut serde_json::Value| {
            for (path, value) in &fields {
                if let Err(why) = set_field(now, &path[component.len()..], *value) {
                    problems.push(format!("{of}{path}: {why}"));
                }
            }
            Ok(())
        };
        if let Err(e) = reflect_change(world, part, component, change) {
            problems.push(format!("{of}{component}: {e}"));
        }
    }
    problems
}

/// `at` with these fields, if they are all ones that go straight into it.
fn moved(mut at: Transform, fields: &[(&str, Value)]) -> Option<Transform> {
    for (path, value) in fields {
        match (*path, *value) {
            ("Transform.translation", Value::Vec3(v)) => at.translation = v.into(),
            ("Transform.scale", Value::Vec3(v)) => at.scale = v.into(),
            ("Transform.rotation", Value::Vec3(v)) => at.rotation = degrees(v),
            ("Transform.rotation", Value::Quat(q)) => {
                at.rotation = Quat::from_array(q).normalize();
            }
            _ => return None,
        }
    }
    Some(at)
}

/// The rotation of degrees around X, then Y, then Z, as the editor shows
/// them.
fn degrees(angles: [f32; 3]) -> Quat {
    let [x, y, z] = Vec3::from_array(angles)
        .to_array()
        .map(|a| (a % 360.0).to_radians());
    Quat::from_euler(EulerRot::ZYX, z, y, x)
}

/// Puts `value` where `path` (`a.0.b`) leads in `whole`, a component as its
/// JSON, the way clips do in a game. Says why if it doesn't fit there.
pub fn set_field(whole: &mut serde_json::Value, path: &str, value: Value) -> Result<(), String> {
    use serde_json::Value as Json;
    let mut now = whole;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        now = match now {
            Json::Object(fields) => fields.get_mut(part),
            Json::Array(items) => part.parse::<usize>().ok().and_then(|i| items.get_mut(i)),
            _ => None,
        }
        .ok_or("there is no such field")?;
    }
    let number = |now: &Json, value: f32| match now {
        // It has whole numbers only.
        Json::Number(n) if !n.is_f64() => Some(Json::from(f64::from(value).round() as i64)),
        Json::Number(_) => Some(Json::from(value)),
        _ => None,
    };
    let list = |now: &mut Json, values: &[f32]| {
        let items = now.as_array_mut()?;
        if items.len() < values.len() {
            return None;
        }
        // A colour without its last number keeps that one.
        for (item, value) in items.iter_mut().zip(values) {
            *item = number(item, *value)?;
        }
        Some(())
    };
    let done = match value {
        Value::Bool(value) if now.is_boolean() => {
            *now = value.into();
            Some(())
        }
        Value::Bool(_) => None,
        Value::Float(value) => number(now, value).map(|new| *now = new),
        Value::U32(value) => number(now, value as f32).map(|new| *now = new),
        Value::Vec2(values) => list(now, &values),
        Value::Vec3(values) if path.ends_with("rotation") => list(now, &degrees(values).to_array()),
        Value::Vec3(values) => list(now, &values),
        Value::Vec4(values) | Value::Quat(values) => list(now, &values),
    };
    done.ok_or_else(|| format!("a {} doesn't fit where {now} is", value.kind()))
}

/// Whether a track that begins with `id` and a colon can mean something with
/// this scene ID or `name`. The nearest one below the entity counts.
pub fn is_called(id: &str, scene_id: &str, name: &str) -> bool {
    let rest = scene_id.strip_suffix(id);
    rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('/')) || name == id
}

/// `entity`, or what is below it with the ID or name `id`.
fn part(
    world: &World,
    parts: &mut HashMap<(Entity, String), Entity>,
    entity: Entity,
    id: &str,
) -> Option<Entity> {
    if id.is_empty() {
        return Some(entity);
    }
    let named = |e: Entity| {
        let path = world.get::<SceneId>(e).map(|s| s.0.as_str());
        let name = world.get::<Name>(e).map(Name::as_str);
        is_called(id, path.unwrap_or_default(), name.unwrap_or_default())
    };
    let key = (entity, id.to_owned());
    if let Some(known) = parts.get(&key).filter(|e| named(**e)) {
        return Some(*known);
    }
    // Nearest first.
    let mut level = vec![entity];
    while !level.is_empty() {
        let below = level.iter().filter_map(|e| world.get::<Children>(*e));
        level = below.flat_map(|c| c.iter()).collect();
        if let Some(part) = level.iter().copied().find(|e| named(*e)) {
            parts.retain(|(of, _), _| world.get_entity(*of).is_ok());
            parts.insert(key, part);
            return Some(part);
        }
    }
    None
}
