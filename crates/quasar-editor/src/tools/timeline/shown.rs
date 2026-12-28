//! What a clip shows in the viewport, and what becomes a key of it.
use super::{ClipsDoc, EPS, Now, value_of};
use crate::choices;
use crate::posed::{Keyed, Posed, Poser, Preview, with_posed};
use crate::xform::{quat_from_euler_degrees, quat_to_euler_degrees};
use crate::{EditCommand, Editor};
use quasar_animation::Value as AnimValue;
use quasar_systems::property_clips::{is_called, set_field};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A node that a clip can change: the one it plays on, or one below it.
#[derive(Clone, Debug)]
pub(super) struct Part {
    /// Its ID, or its path inside a prefab.
    pub path: String,
    name: String,
    /// The components of one inside a prefab; those of others are in the
    /// scene.
    inside: Option<BTreeMap<String, Value>>,
}

impl Part {
    /// `component` with all its fields, as the scene has it.
    pub fn component(&self, editor: &Editor, component: &str) -> Option<Value> {
        let own = match &self.inside {
            Some(own) => own.get(component)?,
            None => (editor.scene().node(&self.path)?.components).get(component)?,
        };
        Some(choices::complete(editor.schema(), component, own))
    }

    /// The names of its components.
    fn components<'a>(&'a self, editor: &'a Editor) -> Vec<&'a String> {
        let own = match &self.inside {
            Some(own) => Some(own),
            None => editor.scene().node(&self.path).map(|n| &n.components),
        };
        own.into_iter().flat_map(BTreeMap::keys).collect()
    }
}

/// The node `root` and all below it, the nearest first.
pub(super) fn parts(editor: &Editor, root: &str) -> Vec<Part> {
    let mut children: BTreeMap<&str, Vec<&quasar_scene::Node>> = BTreeMap::new();
    for node in &editor.scene().nodes {
        if let Some(parent) = &node.parent {
            children.entry(parent).or_default().push(node);
        }
    }
    let mut found: Vec<(usize, Part)> = Vec::new();
    let Some(root) = editor.scene().node(root) else {
        return Vec::new();
    };
    let mut next = vec![(0, root)];
    while let Some((depth, node)) = next.pop() {
        if found.len() > editor.scene().nodes.len() * 64 {
            break;
        }
        let part = Part {
            path: node.id.clone(),
            name: node.name.clone(),
            inside: None,
        };
        found.push((depth, part));
        let below = children.get(node.id.as_str()).into_iter().flatten();
        next.extend(below.map(|n| (depth + 1, *n)));
        let mut depths = BTreeMap::from([(node.id.clone(), depth)]);
        for inner in editor.inside_prefab(&node.id) {
            let above = inner.parent.as_ref().and_then(|p| depths.get(p));
            let depth = above.map_or(depth, |d| d + 1);
            depths.insert(inner.path.clone(), depth);
            let part = Part {
                path: inner.path,
                name: inner.name,
                inside: Some(inner.components),
            };
            found.push((depth, part));
        }
    }
    found.sort_by_key(|(depth, _)| *depth);
    found.into_iter().map(|(_, part)| part).collect()
}

/// The part and the field that a track is for.
pub(super) fn part_of<'a, 't>(parts: &'a [Part], track: &'t str) -> Option<(&'a Part, &'t str)> {
    let (id, field) = track.split_once(':').unwrap_or(("", track));
    if id.is_empty() {
        return Some((parts.first()?, field));
    }
    let mut below = parts.iter().skip(1);
    Some((below.find(|p| is_called(id, &p.path, &p.name))?, field))
}

/// What a track for the field of a part is called.
pub(super) fn track_name(parts: &[Part], path: &str, field: &str) -> Option<String> {
    if parts.first()?.path == path {
        return Some(field.to_owned());
    }
    // The last part of a path says it, unless something nearer has it too.
    let short = path.rsplit('/').next().unwrap_or(path);
    let names = [short, path].map(|id| format!("{id}:{field}"));
    let right = |name: &String| part_of(parts, name).is_some_and(|(p, _)| p.path == path);
    names.into_iter().find(right)
}

/// The fields of `value` that a key can hold, with their paths.
fn leaves<'v>(path: &str, value: &'v Value, out: &mut Vec<(String, &'v Value)>) {
    let below = |key: &str| match path {
        "" => key.to_owned(),
        _ => format!("{path}.{key}"),
    };
    match value {
        Value::Number(_) | Value::Bool(_) => out.push((path.to_owned(), value)),
        Value::Array(list)
            if (2..=4).contains(&list.len()) && list.iter().all(Value::is_number) =>
        {
            out.push((path.to_owned(), value));
        }
        Value::Array(list) => {
            for (i, value) in list.iter().enumerate() {
                leaves(&below(&i.to_string()), value, out);
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                leaves(&below(key), value, out);
            }
        }
        _ => {}
    }
}

/// All tracks that the node `path` below `root` can have.
pub(super) fn tracks_for(editor: &Editor, parts: &[Part], path: &str) -> Vec<String> {
    let Some(part) = parts.iter().find(|p| p.path == path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for component in part.components(editor) {
        // What plays the clip isn't changed by it.
        if ["PropertyClips", "Animation"].contains(&component.as_str()) {
            continue;
        }
        let Some(value) = part.component(editor, component) else {
            continue;
        };
        let mut fields = Vec::new();
        leaves("", &value, &mut fields);
        let named = fields.iter().filter_map(|(field, _)| {
            let field = match field.as_str() {
                "" => component.clone(),
                _ => format!("{component}.{field}"),
            };
            track_name(parts, path, &field)
        });
        out.extend(named);
    }
    out
}

/// What a track's field is now: as a clip shows it, or as the scene has it.
pub(super) fn shown_value(editor: &Editor, parts: &[Part], track: &str) -> Option<Value> {
    let (part, field) = part_of(parts, track)?;
    let component = field.split('.').next()?;
    let own = part.component(editor, component)?;
    let shown = with_posed(editor.posed().get(&part.path), component, &own);
    choices::at(&shown, &field[component.len()..]).cloned()
}

/// `value`, a field as JSON, as a key next to ones that are `like` that.
pub(super) fn key_value(
    track: &str,
    value: &Value,
    like: Option<AnimValue>,
) -> Result<AnimValue, String> {
    let given = value_of(value)?;
    Ok(match (given, like) {
        (AnimValue::Vec4(q) | AnimValue::Quat(q), Some(AnimValue::Quat(_))) => AnimValue::Quat(q),
        (AnimValue::Vec4(q) | AnimValue::Quat(q), like) if track.ends_with("rotation") => {
            let near = like.and_then(AnimValue::as_vec3).unwrap_or_default();
            AnimValue::Vec3(degrees_near(q, near))
        }
        (AnimValue::Vec3(v), Some(AnimValue::Quat(_))) => {
            AnimValue::Quat(quat_from_euler_degrees(v))
        }
        // A color without its last number.
        (AnimValue::Vec4([x, y, z, _]), Some(AnimValue::Vec3(_))) => AnimValue::Vec3([x, y, z]),
        (AnimValue::Vec3([x, y, z]), Some(AnimValue::Vec4(like))) => {
            AnimValue::Vec4([x, y, z, like[3]])
        }
        (AnimValue::Float(v), Some(AnimValue::U32(_))) => AnimValue::U32(v.max(0.0).round() as u32),
        (given, _) => given,
    })
}

/// The angles of a rotation that are nearest to the ones it had, which may
/// have gone round.
fn degrees_near(q: [f32; 4], near: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = quat_to_euler_degrees(q);
    let turned = |angles: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|i| {
            let rounds = ((near[i] - angles[i]) / 360.0).round();
            ((angles[i] + rounds * 360.0) * 100.0).round() / 100.0 + 0.0
        })
    };
    let far = |a: &[f32; 3]| (0..3).map(|i| (a[i] - near[i]).abs()).sum::<f32>();
    let [one, other] = [turned([x, y, z]), turned([x + 180.0, 180.0 - y, z + 180.0])];
    if far(&other) + 0.01 < far(&one) {
        other
    } else {
        one
    }
}

type Known = ((u64, u64), String, Arc<Vec<Part>>);

/// The timeline's [`Poser`].
#[derive(Default)]
pub(super) struct Shown {
    known: Mutex<Option<Known>>,
}

impl Shown {
    fn parts(&self, editor: &Editor, root: &str) -> Arc<Vec<Part>> {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        let key = editor.scene_key();
        if let Some((at, of, parts)) = known.as_ref()
            && *at == key
            && of == root
        {
            return parts.clone();
        }
        let parts = Arc::new(parts(editor, root));
        *known = Some((key, root.to_owned(), parts.clone()));
        parts
    }
}

impl Poser for Shown {
    fn posed(&self, editor: &Editor) -> Posed {
        let mut out = Posed::new();
        let now = Now::of(editor);
        for (node, preview) in editor.animated() {
            let Some(components) = editor.scene().node(node).map(|n| &n.components) else {
                continue;
            };
            let file = components.get("PropertyClips");
            let file = file.and_then(|c| c["file"].as_str()).unwrap_or_default();
            let Some(doc) = editor.documents().get_as::<ClipsDoc>(file) else {
                continue;
            };
            let edited = now
                .as_ref()
                .filter(|n| n.path == file && n.node.as_ref() == Some(node));
            let name = match edited {
                Some(now) => now.clip.clone(),
                None => (components.get("Animation"))
                    .and_then(|a| a["clip"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            };
            let Some(clip) = doc.set.get(&name) else {
                continue;
            };
            let model = components.get("Mesh");
            if edited.is_some() && model.is_some_and(|m| m["shape"].get("model").is_some()) {
                // Its model plays along with the clip of the same name.
                let shown = out.entry(node.clone()).or_default();
                shown.insert("Animation.clip".into(), json!(name));
                if let Preview::At(_) = preview {
                    shown.insert("Animation.speed".into(), json!(1.0));
                    shown.insert("Animation.looping".into(), json!(false));
                }
            }
            let parts = self.parts(editor, node);
            let pose = clip.sample(super::clock(editor, node, *preview).time(clip.duration()));
            for (track, value) in pose.iter() {
                let Some((part, field)) = part_of(&parts, track) else {
                    continue;
                };
                let component = field.split('.').next().unwrap_or(field);
                let rest = &field[component.len()..];
                let Some(mut whole) = part.component(editor, component) else {
                    continue;
                };
                if set_field(&mut whole, rest, value).is_ok()
                    && let Some(value) = choices::at(&whole, rest)
                {
                    let shown = out.entry(part.path.clone()).or_default();
                    shown.insert(field.to_owned(), value.clone());
                }
            }
        }
        out
    }

    fn keys(&self, editor: &Editor, commands: &mut Vec<EditCommand>) -> Option<Keyed> {
        let now = Now::of(editor)?;
        let node = now.node.as_ref()?;
        let Some(Preview::At(time)) = editor.animated().get(node).copied() else {
            return None;
        };
        let doc = editor.documents().get_as::<ClipsDoc>(&now.path)?;
        let mut draft = super::Draft::of(doc.set.get(&now.clip)?);
        let parts = self.parts(editor, node);
        let mut keyed = false;
        let mut take = |command: &mut EditCommand| -> bool {
            let took = take(editor, &parts, now.record, &draft, command);
            for (track, value) in took.keys {
                let like = draft.value_at(&track, time);
                if let Ok(value) = key_value(&track, &value, like) {
                    draft.key(&track, time, value);
                    keyed = true;
                }
            }
            took.done
        };
        commands.retain_mut(|command| match command {
            EditCommand::Batch { commands } => {
                commands.retain_mut(|c| !take(c));
                !commands.is_empty()
            }
            one => !take(one),
        });
        let clip = draft.build().ok().filter(|_| keyed)?;
        Some(Keyed {
            document: now.path.clone(),
            op: doc.op_with(&now.clip, Some(clip)),
        })
    }
}

#[derive(Default)]
struct Took {
    keys: Vec<(String, Value)>,
    /// Nothing is left for the scene.
    done: bool,
}

/// Finds what `command` changes that has a track, or with `record` could have
/// one, and leaves the rest in it.
fn take(
    editor: &Editor,
    parts: &[Part],
    record: bool,
    draft: &super::Draft,
    command: &mut EditCommand,
) -> Took {
    let mut out = Took::default();
    let (path, component) = match &*command {
        EditCommand::SetComponent { id, component, .. } => (id.clone(), component.clone()),
        EditCommand::SetField { address, .. } => match address.split_once(':') {
            Some((id, field)) => (id.to_owned(), first(field)),
            None => return out,
        },
        EditCommand::SetOverride {
            id,
            key,
            value: Some(_),
        } => match key.split_once(':') {
            Some((inner, field)) => (format!("{id}/{inner}"), first(field)),
            None => return out,
        },
        _ => return out,
    };
    let Some(part) = parts.iter().find(|p| p.path == path) else {
        return out;
    };
    let Some(own) = part.component(editor, &component) else {
        return out;
    };
    let shown = with_posed(editor.posed().get(&path), &component, &own);
    let new = match &*command {
        EditCommand::SetComponent { value, .. } => {
            choices::complete(editor.schema(), &component, value)
        }
        EditCommand::SetField {
            address: field,
            value,
        }
        | EditCommand::SetOverride {
            key: field,
            value: Some(value),
            ..
        } => {
            let field = field
                .split_once(':')
                .map_or("", |(_, f)| &f[component.len()..]);
            match choices::with(&shown, field, value.clone()) {
                Some(new) => new,
                None => return out,
            }
        }
        _ => return out,
    };
    let mut fields = Vec::new();
    leaves("", &new, &mut fields);
    let mut rest = new.clone();
    let mut held = false;
    for (field, value) in fields {
        let address = match field.as_str() {
            "" => component.clone(),
            _ => format!("{component}.{field}"),
        };
        let has = draft.tracks.iter().find(|t| {
            let of = part_of(parts, &t.property);
            of.is_some_and(|(p, f)| p.path == path && f == address)
        });
        let changed = choices::at(&shown, &field).is_none_or(|old| !near(old, value));
        let track = match has {
            Some(track) => Some(track.property.clone()),
            None if record && changed => track_name(parts, &path, &address),
            None => None,
        };
        let Some(track) = track else {
            continue;
        };
        if let Some(own) = choices::at(&own, &field) {
            held = true;
            rest = choices::with(&rest, &field, own.clone()).unwrap_or(rest);
        }
        if changed {
            out.keys.push((track, value.clone()));
        }
    }
    if !held {
        return out;
    }
    // The scene keeps its own value where a clip shows another.
    match command {
        EditCommand::SetComponent { value, .. } => {
            out.done = near(&rest, &own);
            *value = choices::tidy(rest);
        }
        _ => out.done = !out.keys.is_empty(),
    }
    out
}

fn first(field: &str) -> String {
    field.split('.').next().unwrap_or(field).to_owned()
}

/// Whether two values are the same, but for rounding.
fn near(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            let [a, b] = [a, b].map(|n| n.as_f64().unwrap_or(f64::NAN));
            (a - b).abs() <= f64::from(EPS).max(a.abs() * 1e-6)
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| near(a, b)))
        }
        _ => a == b,
    }
}
