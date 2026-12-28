//! The timeline (feature `animation`): makes and changes the clips of a
//! `.clips.json` file (`quasar_animation::ClipSet`), which `PropertyClips`
//! plays, and shows them in the viewport while the scene is edited. It opens
//! files with a single clip (`.clip.json`, the JSON of a `Clip`) as well.
//!
//! A track is named by the field that it changes: `Transform.rotation` of the
//! node that plays the clip, or `lamp:Light.intensity` of the nearest node
//! below that has the ID or name `lamp`. Values are written as in the file: a
//! number, a boolean, or two to four numbers. The JSON form of
//! `quasar_animation::Value` (`{"Float": 1.0}`) works too.
//!
//! Every action takes the `path` of a file and the name of a `clip` in it;
//! without them it is for the ones that the panel shows. Times are in
//! seconds. Undoable:
//! - `timeline.new {path, clip?, node?}` writes a new file, and lets the node
//!   play it (only that is undoable)
//! - `timeline.clip.add {name, duration?, like?}`, `timeline.clip.rename
//!   {name}`, `timeline.clip.remove`, `timeline.duration {seconds}`
//! - `timeline.track.add {track, value?}`, `timeline.track.set {track,
//!   interpolation?, name?}`, `timeline.track.remove {track}`
//! - `timeline.key {track, time?, value?, interpolation?, ease?}` adds a key
//!   or replaces the one at that time; without a value, what is shown now
//! - `timeline.key.move {track, from, to}`, `timeline.key.delete {track,
//!   time}`
//! - `timeline.keys.move {keys?, by?, to?}`, `timeline.keys.copy {keys?,
//!   to?}`, `timeline.keys.ease {keys?, ease}`, `timeline.keys.delete {keys?}`
//!   change several keys, `[[track, time], ...]`; the selected ones when left
//!   out
//! - `timeline.marker {name, time?, was?}`, `timeline.marker.delete {name,
//!   time}`
//!
//! Not undoable, as they change no file: `timeline.select {clip?, node?,
//! track?, keys?, add?}`, `timeline.seek {time}`, `timeline.play {play?}`,
//! `timeline.show {on?}`, `timeline.record {on?}`, `timeline.view {from, to}`,
//! `timeline.sample {time?}` (every track's value) and `timeline.describe`
//! (tracks, keys, what they are for and which others there could be).
//!
//! While the clip is held at a time, what is changed in the viewport and in
//! the inspector becomes a key if its field has a track; while it records,
//! also if it has none yet.
use crate::docs::{Document, DocumentKind};
use crate::plugin::{Clock, EditorPlugin, Panel, PanelItem};
use crate::posed::Preview;
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_animation::{Clip, ClipSet, Ease, Interpolation, Marker, Value as AnimValue};
use serde_json::{Value, json};
use std::any::Any;
use std::time::{Duration, Instant};

mod draft;
mod panel;
mod shown;
use draft::{Draft, clips_text, ease_json, value_json};
use shown::{Part, Shown, key_value, part_of, parts, shown_value, tracks_for};

pub const KIND: &str = "clips";
/// What files of clips end with.
pub const SUFFIX: &str = ".clips.json";
/// The kind and the end of files with a single clip.
pub const SINGLE: (&str, &str) = ("clip", ".clip.json");
/// The panel's title.
pub const PANEL: &str = "Timeline";
/// The state key of what the panel shows.
const STATE: &str = "timeline";
/// How near two values are the same.
const EPS: f32 = 1e-5;
/// How near two times are the same.
const TOUCH: f32 = 5e-4;

/// Names for curves between two keys, beside `step`, `linear` and `smooth`.
const EASES: [(&str, [f32; 4]); 4] = [
    ("starts gently", [0.42, 0.0, 1.0, 1.0]),
    ("stops gently", [0.0, 0.0, 0.58, 1.0]),
    ("overshoots", [0.3, 0.0, 0.4, 1.6]),
    ("swings back first", [0.6, -0.5, 0.7, 1.0]),
];
/// The name for keys that go on as their track does.
const AS_TRACK: &str = "as the track";

/// An open file of clips.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipsDoc {
    pub set: ClipSet,
    /// The file is of a single clip.
    single: bool,
}

impl ClipsDoc {
    /// The change that puts `clip` in the place of the one called `name`, or
    /// removes that.
    fn op_with(&self, name: &str, clip: Option<Clip>) -> Value {
        let mut clips = json!({ name: null });
        if let Some(clip) = clip {
            clips[clip.name()] = json!(clip);
        }
        json!({ "clips": clips })
    }
}

impl Document for ClipsDoc {
    /// `{"clips": {name: the JSON of a clip, or null for none}}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let clips = op["clips"].as_object().ok_or("an op has 'clips'")?;
        let mut set = self.set.clone();
        let mut old = json!({});
        for (name, clip) in clips {
            old[name] = json!(set.remove(name));
            if !clip.is_null() {
                let clip: Clip = serde_json::from_value(clip.clone()).map_err(|e| e.to_string())?;
                if clip.name() != name {
                    return Err(format!("'{name}' is called '{}'", clip.name()));
                }
                set.insert(clip);
            }
        }
        if self.single && set.iter().count() != 1 {
            return Err("a .clip.json holds one clip; a .clips.json can have more".into());
        }
        self.set = set;
        Ok(json!({ "clips": old }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        let text = match self.set.iter().next() {
            Some(clip) if self.single => {
                let text = serde_json::to_string_pretty(clip).map_err(|e| e.to_string())?;
                text + "\n"
            }
            _ => clips_text(&self.set),
        };
        Ok(text.into_bytes())
    }

    fn summary(&self) -> Value {
        let clip = |clip: &Clip| {
            let tracks = clip.tracks().iter();
            let tracks: Vec<Value> = tracks
                .map(|t| json!({"property": t.property(), "keys": t.keyframes().len()}))
                .collect();
            json!({"name": clip.name(), "duration": clip.duration(), "tracks": tracks})
        };
        json!({ "clips": self.set.iter().map(clip).collect::<Vec<_>>() })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// An animation value from a number, an array or a bool, or from its JSON
/// form.
pub fn value_of(v: &Value) -> Result<AnimValue, String> {
    if let Ok(a) = serde_json::from_value::<AnimValue>(v.clone()) {
        return Ok(a);
    }
    let bad = || format!("not an animation value: {v}");
    let list = |v: &Value| -> Option<Vec<f32>> {
        let numbers = v.as_array()?.iter();
        numbers.map(|n| n.as_f64().map(|n| n as f32)).collect()
    };
    Ok(match v {
        Value::Number(n) => AnimValue::Float(n.as_f64().ok_or_else(bad)? as f32),
        Value::Bool(b) => AnimValue::Bool(*b),
        v => match *list(v).ok_or_else(bad)?.as_slice() {
            [x, y] => AnimValue::Vec2([x, y]),
            [x, y, z] => AnimValue::Vec3([x, y, z]),
            [x, y, z, w] => AnimValue::Vec4([x, y, z, w]),
            _ => return Err(bad()),
        },
    })
}

/// A key: its track and its time.
type KeyId = (String, f32);

/// What the timeline shows.
#[derive(Clone, Debug, PartialEq)]
struct Now {
    path: String,
    /// Empty if the file has no clips.
    clip: String,
    /// The node that the clip is shown on.
    node: Option<String>,
    /// Where the playhead is while the clip doesn't play.
    time: f32,
    /// Changes of fields without a track become keys as well.
    record: bool,
    track: Option<String>,
    keys: Vec<KeyId>,
    /// The times that the lanes begin and end with; all when `None`.
    view: Option<[f32; 2]>,
}

/// The file that a node's `PropertyClips` plays.
fn file_of<'a>(editor: &'a Editor, node: &str) -> Option<&'a str> {
    let clips = editor.scene().node(node)?.components.get("PropertyClips")?;
    clips["file"].as_str().filter(|f| !f.is_empty())
}

impl Now {
    fn of(editor: &Editor) -> Option<Self> {
        let state = editor.tool_settings(STATE);
        let docs = editor.documents();
        // Another file in front doesn't take the clips away.
        let (path, doc) = match editor.active_as::<ClipsDoc>() {
            Some((path, doc)) => (path, doc),
            None => {
                let path = state["path"].as_str()?;
                (path, docs.get_as::<ClipsDoc>(path)?)
            }
        };
        let clip = state["clip"].as_str().and_then(|c| doc.set.get(c));
        let clip = clip.or_else(|| doc.set.get(""));
        let plays = |id: &str| file_of(editor, id) == Some(path);
        let node = state["node"].as_str().filter(|id| plays(id));
        let node = node.or_else(|| {
            let mut nodes = editor.scene().nodes.iter().map(|n| n.id.as_str());
            let selected = editor.state().primary().filter(|id| plays(id));
            selected.or_else(|| nodes.find(|id| plays(id)))
        });
        let seconds = |v: &Value| v.as_f64().map(|v| v as f32);
        let mut keys = keys_of(&state["keys"]).unwrap_or_default();
        if docs.is_trying()
            && let Some(by) = seconds(&state["by"])
        {
            keys.iter_mut().for_each(|k| k.1 += by);
        }
        if let Some(clip) = clip {
            keys.retain(|(track, time)| has_key(clip, track, *time));
        }
        let view = [&state["view"][0], &state["view"][1]].map(seconds);
        Some(Self {
            path: path.to_owned(),
            clip: clip.map(|c| c.name().to_owned()).unwrap_or_default(),
            node: node.map(str::to_owned),
            time: seconds(&state["time"]).unwrap_or(0.0),
            record: state["record"] == true,
            track: state["track"].as_str().map(str::to_owned),
            keys,
            view: match view {
                [Some(from), Some(to)] if to > from => Some([from, to]),
                _ => None,
            },
        })
    }

    fn clip<'a>(&self, editor: &'a Editor) -> Option<&'a Clip> {
        let doc = editor.documents().get_as::<ClipsDoc>(&self.path)?;
        doc.set.get(&self.clip)
    }

    /// Whether the viewport shows the clip, and how.
    fn preview(&self, editor: &Editor) -> Option<Preview> {
        editor.animated().get(self.node.as_ref()?).copied()
    }

    /// Where the clip is now.
    fn time(&self, editor: &Editor) -> f32 {
        let clip = self.clip(editor);
        let (Some(clip), Some(node), Some(preview)) = (clip, &self.node, self.preview(editor))
        else {
            return self.time.min(clip.map_or(0.0, Clip::duration));
        };
        clock(editor, node, preview).time(clip.duration())
    }
}

fn has_key(clip: &Clip, track: &str, time: f32) -> bool {
    let track = clip.tracks().iter().find(|t| t.property() == track);
    track.is_some_and(|t| {
        let mut keys = t.keyframes().iter();
        keys.any(|k| (k.time - time).abs() <= TOUCH)
    })
}

fn keys_of(value: &Value) -> Option<Vec<KeyId>> {
    let key = |key: &Value| Some((key[0].as_str()?.to_owned(), key[1].as_f64()? as f32));
    value.as_array()?.iter().map(key).collect()
}

fn keys_json(keys: &[KeyId]) -> Value {
    keys.iter()
        .map(|(track, time)| json!([track, time]))
        .collect()
}

/// A time as people write it.
fn rounded(time: f32) -> f32 {
    (time * 1000.0).round() / 1000.0
}

fn number(args: &Value, key: &str) -> Result<Option<f32>, String> {
    match &args[key] {
        Value::Null => Ok(None),
        value => (value.as_f64().map(|v| Some(v as f32)))
            .ok_or_else(|| format!("'{key}' must be a number")),
    }
}

fn time_arg(args: &Value, key: &str) -> Result<f32, String> {
    number(args, key)?.ok_or_else(|| format!("'{key}' is required"))
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    let text = args[key].as_str().filter(|t| !t.trim().is_empty());
    text.ok_or_else(|| format!("'{key}' is required"))
}

/// The file and the clip that an action is for.
fn target(editor: &mut Editor, args: &Value) -> Result<(String, String), String> {
    let path = match super::doc_path(args) {
        Some(path) => editor.open_beside(path)?,
        None => {
            (Now::of(editor))
                .ok_or("open a file of clips first (doc.open), or make one (timeline.new)")?
                .path
        }
    };
    let doc = editor.documents().get_as::<ClipsDoc>(&path);
    let doc = doc.ok_or_else(|| format!("{path} has no clips"))?;
    let now = Now::of(editor).filter(|n| n.path == path);
    let wanted = args["clip"].as_str().map(str::to_owned);
    let name = wanted.or(now.map(|n| n.clip)).unwrap_or_default();
    match doc.set.get(&name) {
        Some(clip) => Ok((path, clip.name().to_owned())),
        None if name.is_empty() => Err(format!("{path} has no clip yet: timeline.clip.add")),
        None => Err(format!("{path} has no clip '{name}'")),
    }
}

/// Where a clip is, as the `Animation` of `node` plays it.
fn clock(editor: &Editor, node: &str, preview: Preview) -> Clock {
    let start = match preview {
        Preview::At(time) => return Clock::At(time),
        Preview::Since(start) => start,
    };
    let own = editor.scene().node(node).map(|n| &n.components);
    let animation = own.and_then(|c| c.get("Animation"));
    let speed = animation.and_then(|a| a["speed"].as_f64());
    let looping = animation.and_then(|a| a["looping"].as_bool());
    Clock::Since {
        start,
        speed: speed.unwrap_or(1.0) as f32,
        looping: looping.unwrap_or(true),
    }
}

/// Changes a clip as one undoable step.
fn edit(
    editor: &mut Editor,
    args: &Value,
    change: impl FnOnce(&Editor, &mut Draft) -> Result<(), String>,
) -> Result<Value, String> {
    let (path, name) = target(editor, args)?;
    let doc = editor.documents().get_as::<ClipsDoc>(&path);
    let doc = doc.expect("just found");
    let mut draft = Draft::of(doc.set.get(&name).expect("just found"));
    change(editor, &mut draft)?;
    if draft.name != name && doc.set.get(&draft.name).is_some() {
        return Err(format!("there is a clip '{}' already", draft.name));
    }
    let op = doc.op_with(&name, Some(draft.build()?));
    editor.edit_document(Some(&path), &op)
}

/// Changes what the panel shows, but not while a change is only tried out.
fn set_state(editor: &mut Editor, settings: Value) -> Result<(), String> {
    if editor.is_trying() {
        return Ok(());
    }
    editor.set_tool_settings(STATE, settings).map(drop)
}

/// The keys that an action is for, and that are there.
fn wanted_keys(editor: &mut Editor, args: &Value) -> Result<Vec<KeyId>, String> {
    if !args["keys"].is_null() {
        let keys = keys_of(&args["keys"]).ok_or("'keys' are [[track, time], ...]")?;
        let (path, name) = target(editor, args)?;
        let doc = editor.documents().get_as::<ClipsDoc>(&path);
        let clip = doc.and_then(|d| d.set.get(&name)).expect("just found");
        for (track, time) in &keys {
            if !has_key(clip, track, *time) {
                return Err(format!("'{track}' has no key at {time}"));
            }
        }
        return Ok(keys);
    }
    let keys = Now::of(editor).map(|n| n.keys).unwrap_or_default();
    match keys.is_empty() {
        true => Err("no keys are selected; give 'keys'".into()),
        false => Ok(keys),
    }
}

/// Moves or copies keys so that the first is at another time. Returns them
/// where they are then.
fn shift(draft: &mut Draft, keys: &[KeyId], by: f32, copy: bool) -> Result<Vec<KeyId>, String> {
    let mut moved = Vec::new();
    for (track, time) in keys {
        let from = draft.track(track)?;
        let at = (from.at(*time)).ok_or_else(|| format!("'{track}' has no key at {time}"))?;
        let mut key = from.keys[at];
        key.0.time = rounded(key.0.time + by).max(0.0);
        moved.push((track, at, key));
    }
    if !copy {
        // From the last, so that the others keep their places.
        let mut old: Vec<_> = moved.iter().map(|(track, at, _)| (*track, *at)).collect();
        old.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
        for (track, at) in old {
            draft.track(track)?.keys.remove(at);
        }
    }
    for (track, _, key) in &moved {
        draft.duration = draft.duration.max(key.0.time);
        draft.track(track)?.put(*key);
    }
    let places = moved.into_iter();
    Ok(places.map(|(t, _, k)| (t.clone(), k.0.time)).collect())
}

fn interpolation(value: &Value) -> Result<Option<Interpolation>, String> {
    Ok(
        match value.as_str().map(str::to_ascii_lowercase).as_deref() {
            None => None,
            Some("step") => Some(Interpolation::Step),
            Some("linear") => Some(Interpolation::Linear),
            Some("smooth") => Some(Interpolation::Smooth),
            Some("cubic") => Some(Interpolation::Cubic),
            Some(other) => return Err(format!("unknown interpolation '{other}'")),
        },
    )
}

fn ease_of(value: &Value) -> Result<Option<Ease>, String> {
    match value {
        Value::Null => return Ok(None),
        Value::String(name) if name == AS_TRACK => return Ok(None),
        Value::String(name) => {
            if let Some((_, curve)) = EASES.iter().find(|(n, _)| n == name) {
                return Ok(Some(Ease::Curve(*curve)));
            }
        }
        _ => {}
    }
    // Curves stand for themselves in files.
    let named = serde_json::from_value(value.clone());
    let ease = named.map_err(|_| {
        format!("'ease' is \"step\", \"linear\", \"smooth\" or [x1, y1, x2, y2], not {value}")
    })?;
    Ok(Some(ease))
}

/// Shows the clip on its node, held at a time or playing from there.
fn show(editor: &mut Editor, time: f32, play: bool) -> Result<(), String> {
    let Some(now) = Now::of(editor) else {
        return Err("open a file of clips first".into());
    };
    let Some(node) = now.node else {
        return match play {
            true => Err(format!(
                "nothing in the scene has a PropertyClips with {}",
                now.path
            )),
            false => Ok(()),
        };
    };
    let animation = editor.scene().node(&node);
    let animation = animation.and_then(|n| n.components.get("Animation"));
    let speed = animation.and_then(|a| a["speed"].as_f64()).unwrap_or(1.0);
    let preview = if play {
        let ago = Duration::from_secs_f64((f64::from(time) / speed.abs().max(1e-3)).min(1e6));
        let start = Instant::now();
        Preview::Since(start.checked_sub(ago).unwrap_or(start))
    } else {
        Preview::At(time)
    };
    editor.animate(&node, Some(preview));
    Ok(())
}

fn new_file(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = crate::docs::clean_path(text(args, "path")?)?;
    let path = match path.ends_with(SUFFIX) {
        true => path,
        false => format!("{}{SUFFIX}", path.trim_end_matches(".json")),
    };
    let file = editor.assets_root().join(&path);
    if file.exists() {
        return Err(format!("{path} exists already"));
    }
    let name = args["clip"].as_str().filter(|c| !c.is_empty());
    let name = name.unwrap_or("clip");
    let node = args["node"].as_str().filter(|n| !n.is_empty());
    if let Some(node) = node
        && editor.scene().node(node).is_none()
    {
        return Err(format!("no node '{node}'"));
    }
    let set = ClipSet::new([Draft::new(name, 1.0).build()?]);
    crate::docs::save(&file, clips_text(&set).as_bytes())?;
    if let Some(node) = node {
        let has = |c: &str| {
            let node = editor.scene().node(node);
            node.is_some_and(|n| n.components.contains_key(c))
        };
        let mut commands = Vec::new();
        for (component, value) in [
            ("PropertyClips", json!({ "file": path })),
            ("Animation", json!({ "clip": name })),
        ] {
            if component == "PropertyClips" || !has(component) {
                commands.push(EditCommand::SetComponent {
                    id: node.to_owned(),
                    component: component.to_owned(),
                    value,
                });
            }
        }
        editor.edit(commands)?;
    }
    open(editor, &path, node)?;
    Ok(json!({ "path": path }))
}

/// Shows the clips of a file, on a node that plays them.
fn open(editor: &mut Editor, path: &str, node: Option<&str>) -> Result<(), String> {
    let path = editor.open_beside(path)?;
    editor.state_mut().document = Some(path.clone());
    let clip = node.and_then(|n| editor.scene().node(n));
    let clip = clip.and_then(|n| n.components.get("Animation"));
    let clip = clip.map(|a| a["clip"].clone()).unwrap_or_default();
    let mut state = json!({"path": path, "keys": null, "track": null, "view": null, "time": 0});
    if let Some(node) = node {
        state["node"] = json!(node);
        state["clip"] = clip;
    }
    set_state(editor, state)
}

fn select(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let given = |key: &str| !args[key].is_null();
    if let Some(node) = args["node"].as_str() {
        let file = file_of(editor, node).map(str::to_owned);
        let file = file.ok_or_else(|| format!("{node} has no PropertyClips with a file"))?;
        open(editor, &file, Some(node))?;
    } else if let Some(path) = super::doc_path(args) {
        open(editor, path, None)?;
    }
    if given("clip") {
        let (path, clip) = target(editor, args)?;
        let settings =
            json!({"path": path, "clip": clip, "keys": null, "track": null, "view": null});
        set_state(editor, settings)?;
    }
    if given("track") {
        // An empty one is none.
        let track = args["track"].as_str().filter(|t| !t.is_empty());
        set_state(editor, json!({ "track": track }))?;
    }
    if given("keys") {
        let mut keys = match args["keys"].as_array().is_some_and(Vec::is_empty) {
            true => Vec::new(),
            false => wanted_keys(editor, args)?,
        };
        if args["add"] == true {
            let same = |a: &KeyId, b: &KeyId| a.0 == b.0 && (a.1 - b.1).abs() <= TOUCH;
            let mut all = Now::of(editor).map(|n| n.keys).unwrap_or_default();
            // A key that is selected already is let go, alone.
            match keys.as_slice() {
                [one] if all.iter().any(|k| same(k, one)) => all.retain(|k| !same(k, one)),
                _ => {
                    keys.retain(|key| !all.iter().any(|k| same(k, key)));
                    all.append(&mut keys);
                }
            }
            keys = all;
        }
        let track = match keys.as_slice() {
            [first, rest @ ..] if rest.iter().all(|k| k.0 == first.0) => json!(first.0),
            _ => editor.tool_settings(STATE)["track"].clone(),
        };
        set_state(editor, json!({"keys": keys_json(&keys), "track": track}))?;
    }
    let now = Now::of(editor).ok_or("open a file of clips first (doc.open)")?;
    Ok(json!({"path": now.path, "clip": now.clip, "node": now.node,
        "track": now.track, "keys": keys_json(&now.keys)}))
}

fn seek(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let now = Now::of(editor).ok_or("open a file of clips first (doc.open)")?;
    let clip = now.clip(editor);
    let end = clip.map_or(0.0, Clip::duration);
    let time = rounded(time_arg(args, "time")?.clamp(0.0, end));
    set_state(editor, json!({ "time": time }))?;
    show(editor, time, false)?;
    Ok(json!(time))
}

fn key(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let track = text(args, "track")?.to_owned();
    let mode = interpolation(&args["interpolation"])?;
    let ease = ease_of(&args["ease"])?;
    let now = Now::of(editor);
    let time = number(args, "time")?.or_else(|| now.as_ref().map(|n| n.time(editor)));
    let time = rounded(time.ok_or("'time' is required")?.max(0.0));
    edit(editor, args, |editor, draft| {
        let like = draft.value_at(&track, time);
        let value = match &args["value"] {
            Value::Null => value_now(editor, draft, &track, time)?,
            value => key_value(&track, value, like)?,
        };
        draft.key(&track, time, value);
        let track = draft.track(&track)?;
        if let Some(mode) = mode {
            track.interpolation = mode;
        }
        if ease.is_some()
            && let Some(at) = track.at(time)
        {
            track.keys[at].1 = ease;
        }
        Ok(())
    })
}

/// What a new key without a value gets: what the track has at that time, or
/// what the scene has.
fn value_now(editor: &Editor, draft: &Draft, track: &str, time: f32) -> Result<AnimValue, String> {
    if let Some(value) = draft.value_at(track, time) {
        return Ok(value);
    }
    let node = Now::of(editor).and_then(|n| n.node);
    let node = node.ok_or("nothing in the scene plays these clips; give a 'value'")?;
    let value = shown_value(editor, &parts(editor, &node), track)
        .ok_or_else(|| format!("{node} has no {track}; give a 'value'"))?;
    key_value(track, &value, None)
}

fn sample(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let (path, name) = target(editor, args)?;
    let now = Now::of(editor);
    let time = number(args, "time")?.or_else(|| now.map(|n| n.time(editor)));
    let doc = editor.documents().get_as::<ClipsDoc>(&path);
    let clip = doc.and_then(|d| d.set.get(&name)).expect("just found");
    let tracks = clip.tracks().iter();
    let values = tracks.map(|t| {
        let value = value_json(t.sample(time.unwrap_or(0.0)));
        (t.property().to_owned(), value)
    });
    Ok(Value::Object(values.collect()))
}

fn describe(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let (path, name) = target(editor, args)?;
    let doc = editor.documents().get_as::<ClipsDoc>(&path);
    let set = &doc.expect("just found").set;
    let clip = set.get(&name).expect("just found");
    let node = Now::of(editor).filter(|n| n.path == path);
    let node = node.and_then(|n| n.node);
    let parts = node.as_ref().map(|n| parts(editor, n)).unwrap_or_default();
    let tracks = clip.tracks().iter().map(|t| {
        let keys = t.keyframes().iter().enumerate().map(|(i, k)| {
            let mut key = json!({"time": k.time, "value": value_json(k.value)});
            if let Some(ease) = t.ease(i) {
                key["ease"] = ease_json(ease);
            }
            key
        });
        let mut track = json!({
            "track": t.property(),
            "interpolation": format!("{:?}", t.interpolation()).to_lowercase(),
            "keys": keys.collect::<Vec<_>>(),
        });
        if let Some(node) = &node {
            track["changes"] = json!(changes(editor, &parts, t.property()));
            if track["changes"].is_null() {
                track["problem"] = json!(format!("{node} and what is below it has no such field"));
            }
        }
        track
    });
    Ok(json!({
        "path": path,
        "clip": name,
        "clips": set.iter().map(Clip::name).collect::<Vec<_>>(),
        "node": node,
        "duration": clip.duration(),
        "tracks": tracks.collect::<Vec<_>>(),
        "markers": clip.markers(),
        "could_have": free_tracks(editor),
    }))
}

/// The address of the field that a track changes, if the scene has it.
fn changes(editor: &Editor, parts: &[Part], track: &str) -> Option<String> {
    shown_value(editor, parts, track)?;
    let (part, field) = part_of(parts, track)?;
    Some(format!("{}:{field}", part.path))
}

/// The tracks that the clip doesn't have yet: of the selected node if it is
/// one that the clip can change, otherwise of all of them.
pub(crate) fn free_tracks(editor: &Editor) -> Vec<String> {
    let Some(now) = Now::of(editor) else {
        return Vec::new();
    };
    let Some(node) = &now.node else {
        return Vec::new();
    };
    let parts = parts(editor, node);
    let selected = editor.state().primary();
    let own: Vec<&Part> = match parts.iter().find(|p| Some(p.path.as_str()) == selected) {
        Some(part) => vec![part],
        None => parts.iter().collect(),
    };
    let clip = now.clip(editor);
    let has = |track: &String| {
        let mut tracks = clip.into_iter().flat_map(Clip::tracks);
        tracks.any(|t| t.property() == track)
    };
    let mut all: Vec<String> = (own.iter())
        .flat_map(|part| tracks_for(editor, &parts, &part.path))
        .filter(|track| !has(track))
        .collect();
    // Where things are and how they are turned is what is moved most.
    all.sort_by_key(|track| !track.contains("Transform."));
    all
}

type Run = fn(&mut Editor, &Value) -> Result<Value, String>;

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct TimelinePlugin;

impl EditorPlugin for TimelinePlugin {
    fn name(&self) -> &str {
        "timeline"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let clips = |_: &std::path::Path, bytes: &[u8]| {
            let set = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(ClipsDoc { set, single: false }) as Box<dyn Document>)
        };
        let clip = |_: &std::path::Path, bytes: &[u8]| {
            let clip: Clip = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            let set = ClipSet::new([clip]);
            Ok(Box::new(ClipsDoc { set, single: true }) as Box<dyn Document>)
        };
        editor.register_document(DocumentKind::new(KIND, SUFFIX, clips).with_panel(PANEL))?;
        editor.register_document(DocumentKind::new(SINGLE.0, SINGLE.1, clip).with_panel(PANEL))?;
        editor.set_poser(Shown::default());
        actions(editor)?;
        editor.add_panel(Panel::new(PANEL, panel::panel));
        editor.add_inspector("PropertyClips", |_, id, value| {
            match value["file"].as_str().unwrap_or_default() {
                "" => vec![PanelItem::ask(
                    "New clips…",
                    ActionRequest::new(
                        "timeline.new",
                        json!({"path": format!("clips/{id}{SUFFIX}"), "clip": "open", "node": id}),
                    ),
                )],
                _ => vec![PanelItem::button(
                    "Edit clips",
                    ActionRequest::new("timeline.select", json!({ "node": id })),
                )],
            }
        });
        Ok(())
    }
}

fn actions(editor: &mut Editor) -> Result<(), String> {
    let (words, seconds) = (json!({"type": "string"}), json!({"type": "number"}));
    let (yes, any) = (json!({"type": "boolean"}), json!({}));
    let track = json!({"type": "string", "title": "Field", "description": "the field, as in Transform.rotation or lamp:Light.intensity"});
    let mode = json!({"enum": ["linear", "smooth", "cubic", "step"], "description": "how it goes from key to key: cubic runs through them in a curve, smooth stops at each"});
    let ease = json!({"description": "how it goes on from this key alone: \"step\", \"linear\", \"smooth\" or the curve [x1, y1, x2, y2]"});
    let keys = json!({"type": "array", "items": {"type": "array"}, "description": "[[track, time], ...]; the selected ones when left out"});
    let mut add = |name: &str, about: &str, own: Value, needs: &[&str], trial: bool, run: Run| {
        let common = json!({"path": {"type": "string", "description": "a file of clips; the open one when left out"}, "clip": {"type": "string", "description": "the clip in it; the one that shows when left out"}});
        let info = ActionInfo::new(name, about, super::schema(common, own, needs), false);
        editor.register_action(if trial { info.with_trial() } else { info }, run)
    };
    add(
        "timeline.new",
        "Writes a new file of clips. With `node`, that node then plays them.",
        json!({"path": words, "clip": {"type": "string", "description": "the name of its first clip"}, "node": words}),
        &["path"],
        false,
        new_file,
    )?;
    add(
        "timeline.clip.add",
        "Adds a clip, empty or like another one; undoable.",
        json!({"name": words, "duration": seconds, "like": {"type": "string", "description": "a clip to copy"}}),
        &["name"],
        false,
        |editor, args| {
            let path = match super::doc_path(args) {
                Some(path) => editor.open_beside(path)?,
                None => Now::of(editor).ok_or("open a file of clips first")?.path,
            };
            let name = text(args, "name")?;
            let doc = editor.documents().get_as::<ClipsDoc>(&path);
            let doc = doc.ok_or_else(|| format!("{path} has no clips"))?;
            if doc.set.get(name).is_some() {
                return Err(format!("there is a clip '{name}' already"));
            }
            let mut draft = match args["like"].as_str().filter(|l| !l.is_empty()) {
                Some(like) => {
                    let like = doc.set.get(like);
                    Draft::of(like.ok_or("there is no clip to copy with that name")?)
                }
                None => Draft::new(name, 1.0),
            };
            draft.name = name.to_owned();
            if let Some(duration) = number(args, "duration")? {
                draft.duration = duration;
            }
            let op = doc.op_with(name, Some(draft.build()?));
            let done = editor.edit_document(Some(&path), &op)?;
            let state = json!({"path": path, "clip": name, "keys": null, "track": null, "view": null, "time": 0});
            set_state(editor, state)?;
            Ok(done)
        },
    )?;
    add(
        "timeline.clip.rename",
        "Gives a clip another name; undoable. What plays it by name has to say the new one.",
        json!({ "name": words }),
        &["name"],
        false,
        |editor, args| {
            let name = text(args, "name")?.to_owned();
            let done = edit(editor, args, |_, draft| {
                draft.name = name.clone();
                Ok(())
            })?;
            set_state(editor, json!({ "clip": name }))?;
            Ok(done)
        },
    )?;
    add(
        "timeline.clip.remove",
        "Removes a clip; undoable.",
        json!({}),
        &[],
        false,
        |editor, args| {
            let (path, name) = target(editor, args)?;
            let doc = editor.documents().get_as::<ClipsDoc>(&path);
            let op = doc.expect("just found").op_with(&name, None);
            editor.edit_document(Some(&path), &op)
        },
    )?;
    add(
        "timeline.duration",
        "Sets how long a clip is; its keys and markers must fit. Undoable.",
        json!({ "seconds": seconds }),
        &["seconds"],
        true,
        |editor, args| {
            let seconds = time_arg(args, "seconds")?;
            edit(editor, args, |_, draft| {
                draft.duration = seconds;
                Ok(())
            })
        },
    )?;
    add(
        "timeline.track.add",
        "Adds a track with a key where the playhead is, of the value given or of the one that is shown; undoable. `timeline.describe` lists what there could be.",
        json!({"track": track, "value": any, "interpolation": mode}),
        &["track"],
        false,
        |editor, args| {
            let track = text(args, "track")?.to_owned();
            let (path, name) = target(editor, args)?;
            let doc = editor.documents().get_as::<ClipsDoc>(&path);
            let clip = doc.and_then(|d| d.set.get(&name)).expect("just found");
            if clip.tracks().iter().any(|t| t.property() == track) {
                return Err(format!("there is a track '{track}' already"));
            }
            let done = key(editor, args)?;
            set_state(editor, json!({ "track": track }))?;
            Ok(done)
        },
    )?;
    add(
        "timeline.track.set",
        "Changes how a track goes from key to key, or with `name` which field it is for; undoable.",
        json!({"track": track, "interpolation": mode, "name": words}),
        &["track"],
        false,
        |editor, args| {
            let track = text(args, "track")?.to_owned();
            let mode = interpolation(&args["interpolation"])?;
            let name = args["name"].as_str().filter(|n| !n.is_empty());
            let name = name.unwrap_or(&track).to_owned();
            let done = edit(editor, args, |_, draft| {
                if name != track && draft.track(&name).is_ok() {
                    return Err(format!("there is a track '{name}' already"));
                }
                let track = draft.track(&track)?;
                track.interpolation = mode.unwrap_or(track.interpolation);
                track.property = name.clone();
                Ok(())
            })?;
            set_state(editor, json!({ "track": name }))?;
            Ok(done)
        },
    )?;
    add(
        "timeline.track.remove",
        "Removes a track with its keys; undoable.",
        json!({ "track": track }),
        &["track"],
        false,
        |editor, args| {
            let track = text(args, "track")?.to_owned();
            edit(editor, args, |_, draft| {
                draft.track(&track)?;
                draft.tracks.retain(|t| t.property != track);
                Ok(())
            })
        },
    )?;
    add(
        "timeline.key",
        "Adds a key to a track, or replaces the one at that time, and adds the track if there is none; undoable. Without a time it is where the playhead is, and without a value what is shown there.",
        json!({"track": track, "time": seconds, "value": any, "interpolation": mode, "ease": ease}),
        &["track"],
        true,
        key,
    )?;
    add(
        "timeline.key.delete",
        "Deletes the key of a track at a time, and the track with its last key; undoable.",
        json!({"track": track, "time": seconds}),
        &["track", "time"],
        false,
        |editor, args| {
            let key = (text(args, "track")?.to_owned(), time_arg(args, "time")?);
            edit(editor, args, |_, draft| delete(draft, &[key]))
        },
    )?;
    add(
        "timeline.key.move",
        "Moves the key of a track from one time to another; undoable.",
        json!({"track": track, "from": seconds, "to": seconds}),
        &["track", "from", "to"],
        false,
        |editor, args| {
            let (from, to) = (time_arg(args, "from")?, time_arg(args, "to")?);
            let key = (text(args, "track")?.to_owned(), from);
            edit(editor, args, |_, draft| {
                shift(draft, &[key], to - from, false).map(drop)
            })
        },
    )?;
    several(&mut add, &keys, &ease)?;
    add(
        "timeline.marker",
        "Adds a marker, which the game hears of when the clip gets there, or moves the one that `was` at another time; undoable.",
        json!({"name": words, "time": seconds, "was": seconds}),
        &["name"],
        true,
        |editor, args| {
            let name = text(args, "name")?.to_owned();
            let now = Now::of(editor).map(|n| n.time(editor));
            let time = number(args, "time")?.or(now).unwrap_or(0.0);
            let was = number(args, "was")?;
            edit(editor, args, |_, draft| {
                if let Some(was) = was {
                    unmark(draft, &name, was)?;
                }
                let marker = Marker::new(rounded(time.max(0.0)), name);
                draft.duration = draft.duration.max(marker.time);
                let at = (draft.markers).partition_point(|m| m.time <= marker.time);
                draft.markers.insert(at, marker);
                Ok(())
            })
        },
    )?;
    add(
        "timeline.marker.delete",
        "Deletes a marker; undoable.",
        json!({"name": words, "time": seconds}),
        &["name", "time"],
        false,
        |editor, args| {
            let (name, time) = (text(args, "name")?.to_owned(), time_arg(args, "time")?);
            edit(editor, args, |_, draft| unmark(draft, &name, time))
        },
    )?;
    add(
        "timeline.select",
        "Chooses what the timeline shows: the clips of a node or a file, a clip, a track, or keys (with `add` besides those that are selected).",
        json!({"node": words, "track": track, "keys": keys, "add": yes}),
        &[],
        false,
        select,
    )?;
    showing(&mut add)
}

type Add<'a> = dyn FnMut(&str, &str, Value, &[&str], bool, Run) -> Result<(), String> + 'a;

/// Actions for several keys.
fn several(add: &mut Add<'_>, keys: &Value, ease: &Value) -> Result<(), String> {
    let seconds = json!({"type": "number"});
    add(
        "timeline.keys.move",
        "Moves keys by some seconds, or so that the first of them is at a time; undoable.",
        json!({"keys": keys, "by": seconds, "to": seconds}),
        &[],
        true,
        |editor, args| shift_keys(editor, args, false),
    )?;
    add(
        "timeline.keys.copy",
        "Copies keys so that the first of them is at a time, or where the playhead is; undoable.",
        json!({"keys": keys, "to": seconds}),
        &[],
        false,
        |editor, args| shift_keys(editor, args, true),
    )?;
    add(
        "timeline.keys.ease",
        "Sets how it goes on from keys; undoable. Without `ease` as their track says.",
        json!({"keys": keys, "ease": ease}),
        &[],
        true,
        |editor, args| {
            let (keys, ease) = (wanted_keys(editor, args)?, ease_of(&args["ease"])?);
            edit(editor, args, |_, draft| {
                for (track, time) in &keys {
                    let track = draft.track(track)?;
                    let at = track.at(*time).ok_or("no such key")?;
                    track.keys[at].1 = ease;
                }
                Ok(())
            })
        },
    )?;
    add(
        "timeline.keys.delete",
        "Deletes keys, and tracks that have none left; undoable.",
        json!({ "keys": keys }),
        &[],
        false,
        |editor, args| {
            let keys = wanted_keys(editor, args)?;
            edit(editor, args, |_, draft| delete(draft, &keys))
        },
    )
}

/// Actions for what the panel and the viewport show.
fn showing(add: &mut Add<'_>) -> Result<(), String> {
    let (yes, seconds) = (json!({"type": "boolean"}), json!({"type": "number"}));
    add(
        "timeline.seek",
        "Moves the playhead, and shows the clip there in the viewport.",
        json!({ "time": seconds }),
        &["time"],
        false,
        seek,
    )?;
    add(
        "timeline.play",
        "Plays the clip in the viewport from where the playhead is, or with `play` false holds it.",
        json!({ "play": yes }),
        &[],
        false,
        |editor, args| {
            let now = Now::of(editor).ok_or("open a file of clips first (doc.open)")?;
            let mut time = now.time(editor);
            let play = args["play"] != false;
            if play && time >= now.clip(editor).map_or(0.0, Clip::duration) - TOUCH {
                time = 0.0;
            }
            show(editor, time, play)?;
            set_state(editor, json!({ "time": rounded(time) }))?;
            Ok(json!({ "time": time }))
        },
    )?;
    add(
        "timeline.show",
        "Shows the clip in the viewport where the playhead is, or with `on` false the scene as it is.",
        json!({ "on": yes }),
        &[],
        false,
        |editor, args| {
            let now = Now::of(editor).ok_or("open a file of clips first (doc.open)")?;
            let time = now.time(editor);
            set_state(editor, json!({ "time": rounded(time) }))?;
            if args["on"] == false {
                set_state(editor, json!({ "record": null }))?;
                if let Some(node) = &now.node {
                    editor.animate(node, None);
                }
            } else {
                show(editor, rounded(time), false)?;
            }
            Ok(json!(time))
        },
    )?;
    add(
        "timeline.record",
        "While it records, every change in the viewport or the inspector to what the clip can change becomes a key where the playhead is.",
        json!({ "on": yes }),
        &[],
        false,
        |editor, args| {
            let on = args["on"] != false;
            let now = Now::of(editor).ok_or("open a file of clips first (doc.open)")?;
            if on && now.node.is_none() {
                return Err(format!(
                    "nothing in the scene has a PropertyClips with {}",
                    now.path
                ));
            }
            set_state(editor, json!({"record": on.then_some(true)}))?;
            if on {
                let time = rounded(now.time(editor));
                set_state(editor, json!({ "time": time }))?;
                show(editor, time, false)?;
            }
            Ok(json!(on))
        },
    )?;
    add(
        "timeline.view",
        "Shows only a stretch of the clip in the panel, or all of it without times.",
        json!({"from": seconds, "to": seconds}),
        &[],
        false,
        |editor, args| {
            let view = match (number(args, "from")?, number(args, "to")?) {
                (Some(from), Some(to)) if to > from => json!([from.max(0.0), to]),
                (None, None) => Value::Null,
                _ => return Err("'to' must be after 'from'".into()),
            };
            set_state(editor, json!({ "view": view }))?;
            Ok(view)
        },
    )?;
    add(
        "timeline.sample",
        "The value of every track at a time, or where the playhead is.",
        json!({ "time": seconds }),
        &[],
        false,
        sample,
    )?;
    add(
        "timeline.describe",
        "The clip's tracks and keys, which fields of the scene they change, and which tracks there could be.",
        json!({}),
        &[],
        false,
        describe,
    )
}

fn shift_keys(editor: &mut Editor, args: &Value, copy: bool) -> Result<Value, String> {
    let keys = wanted_keys(editor, args)?;
    let first = keys.iter().map(|k| k.1).fold(f32::INFINITY, f32::min);
    let to = match number(args, "to")? {
        None if copy => Now::of(editor).map(|n| n.time(editor)),
        to => to,
    };
    let by = match (number(args, "by")?, to) {
        (_, Some(to)) => to - first,
        (Some(by), None) => by,
        (None, None) => return Err("give 'by' or 'to'".into()),
    };
    // They stay as far from each other at the start of the clip.
    let by = by.max(-first);
    let mut moved = Vec::new();
    let done = edit(editor, args, |_, draft| {
        moved = shift(draft, &keys, by, copy)?;
        Ok(())
    })?;
    if editor.is_trying() {
        editor.set_tool_settings(STATE, json!({ "by": by }))?;
    } else {
        set_state(editor, json!({"keys": keys_json(&moved), "by": null}))?;
    }
    Ok(done)
}

fn delete(draft: &mut Draft, keys: &[KeyId]) -> Result<(), String> {
    for (track, time) in keys {
        let from = draft.track(track)?;
        let at = (from.at(*time)).ok_or_else(|| format!("'{track}' has no key at {time}"))?;
        from.keys.remove(at);
    }
    Ok(())
}

fn unmark(draft: &mut Draft, name: &str, time: f32) -> Result<(), String> {
    let mut markers = draft.markers.iter();
    let at = markers.position(|m| m.name == name && (m.time - time).abs() <= TOUCH);
    let at = at.ok_or_else(|| format!("no marker '{name}' at {time}"))?;
    draft.markers.remove(at);
    Ok(())
}
