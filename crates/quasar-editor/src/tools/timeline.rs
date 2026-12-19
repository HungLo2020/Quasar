//! A basic animation timeline (feature `animation`): keyframes of
//! `quasar-animation` clips (`.clip.json`, the clip's serde JSON).
//!
//! Values are `quasar-animation` values in their JSON form
//! (`{"Float": 1.0}`, `{"Vec3": [0, 1, 0]}`, `{"Quat": [0, 0, 0, 1]}`,
//! `{"Bool": true}`, `{"U32": 3}`); a bare number, `[x, y]`, `[x, y, z]`,
//! `[x, y, z, w]` or boolean is accepted too. Every edit rebuilds the clip
//! through `Clip::new`, so a refused edit leaves the clip valid.
//!
//! Actions (undoable, on the active document unless `path` is given):
//! `timeline.key {track, time, value, interpolation?}` (adds or replaces a
//! key, adding the track if needed), `timeline.key.delete {track, time}`,
//! `timeline.key.move {track, from, to}`, `timeline.duration {seconds}`.
//! Not undoable: `timeline.seek {time}` (the panel's playhead) and
//! `timeline.sample {time?}` (every track's value).
use super::doc_path;
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_animation::{Clip, Interpolation, Keyframe, Track, Value as AnimValue};
use serde_json::{Value, json};
use std::any::Any;

pub const KIND: &str = "clip";
pub const SUFFIX: &str = ".clip.json";
/// The state key holding the playhead (`{"time": seconds}`).
pub const PLAYHEAD: &str = "timeline";
const EPS: f32 = 1e-5;

/// An open clip.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipDoc {
    pub clip: Clip,
}

type Parts = (
    String,
    f32,
    Vec<(String, Interpolation, Vec<Keyframe>)>,
    Vec<quasar_animation::Marker>,
);

fn parts(clip: &Clip) -> Parts {
    (
        clip.name().to_owned(),
        clip.duration(),
        clip.tracks()
            .iter()
            .map(|t| {
                (
                    t.property().to_owned(),
                    t.interpolation(),
                    t.keyframes().to_vec(),
                )
            })
            .collect(),
        clip.markers().to_vec(),
    )
}

fn rebuild(p: Parts) -> Result<Clip, String> {
    let tracks =
        p.2.into_iter()
            .map(|(prop, i, keys)| Track::new(prop, i, keys).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
    Clip::new(p.0, p.1, tracks, p.3).map_err(|e| e.to_string())
}

impl Document for ClipDoc {
    /// `{"clip": <the whole clip's JSON>}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let v = op.get("clip").ok_or("a clip op has 'clip'")?;
        let clip: Clip = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        let clip = rebuild(parts(&clip))?;
        let old = serde_json::to_value(&self.clip).map_err(|e| e.to_string())?;
        self.clip = clip;
        Ok(json!({"clip": old}))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        let mut text = serde_json::to_string_pretty(&self.clip).map_err(|e| e.to_string())?;
        text.push('\n');
        Ok(text.into_bytes())
    }

    fn summary(&self) -> Value {
        let tracks: Vec<Value> = self
            .clip
            .tracks()
            .iter()
            .map(|t| json!({"property": t.property(), "keys": t.keyframes().len()}))
            .collect();
        json!({"name": self.clip.name(), "duration": self.clip.duration(), "tracks": tracks})
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// An animation value from its JSON form or a bare number, array or bool.
pub fn anim_value(v: &Value) -> Result<AnimValue, String> {
    if let Ok(a) = serde_json::from_value::<AnimValue>(v.clone()) {
        return Ok(a);
    }
    let f = |i: usize| v[i].as_f64().map(|x| x as f32).ok_or("numbers expected");
    Ok(match v {
        Value::Number(n) => AnimValue::Float(n.as_f64().ok_or("bad number")? as f32),
        Value::Bool(b) => AnimValue::Bool(*b),
        Value::Array(a) if a.len() == 2 => AnimValue::Vec2([f(0)?, f(1)?]),
        Value::Array(a) if a.len() == 3 => AnimValue::Vec3([f(0)?, f(1)?, f(2)?]),
        Value::Array(a) if a.len() == 4 => AnimValue::Vec4([f(0)?, f(1)?, f(2)?, f(3)?]),
        _ => return Err(format!("not an animation value: {v}")),
    })
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a ClipDoc, String> {
    match doc_path(args) {
        Some(p) => editor
            .documents()
            .get_as::<ClipDoc>(&crate::docs::clean_path(p)?),
        None => editor.active_as::<ClipDoc>().map(|(_, d)| d),
    }
    .ok_or_else(|| "open a clip first (doc.open a .clip.json)".into())
}

fn num(args: &Value, key: &str) -> Result<f32, String> {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .ok_or_else(|| format!("'{key}' must be a number"))
}

fn track_arg(args: &Value) -> Result<String, String> {
    args.get("track")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "'track' is required".into())
}

/// Edits the clip's parts and stores the result as one undoable step.
fn edit(
    editor: &mut Editor,
    args: &Value,
    f: impl FnOnce(&mut Parts) -> Result<(), String>,
) -> Result<Value, String> {
    let mut p = parts(&doc_for(editor, args)?.clip);
    f(&mut p)?;
    let clip = rebuild(p)?;
    let value = serde_json::to_value(&clip).map_err(|e| e.to_string())?;
    editor.edit_document(doc_path(args), &json!({"clip": value}))
}

/// The playhead.
pub fn playhead(editor: &Editor) -> f32 {
    editor
        .tool_settings(PLAYHEAD)
        .get("time")
        .and_then(Value::as_f64)
        .unwrap_or(0.0) as f32
}

fn interp(v: Option<&Value>) -> Result<Option<Interpolation>, String> {
    match v.and_then(Value::as_str) {
        None => Ok(None),
        Some("step" | "Step") => Ok(Some(Interpolation::Step)),
        Some("linear" | "Linear") => Ok(Some(Interpolation::Linear)),
        Some("smooth" | "Smooth") => Ok(Some(Interpolation::Smooth)),
        Some(o) => Err(format!("unknown interpolation '{o}'")),
    }
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct TimelinePlugin;

impl EditorPlugin for TimelinePlugin {
    fn name(&self) -> &str {
        "timeline"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_document(DocumentKind::new(KIND, SUFFIX, |_, bytes| {
            let clip: Clip = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(ClipDoc {
                clip: rebuild(parts(&clip))?,
            }) as Box<dyn Document>)
        }))?;
        let path = json!({"type": "string"});
        editor.register_action(
            ActionInfo::new(
                "timeline.key",
                "Adds or replaces the key of a track at a time (adding the track if needed); undoable.",
                json!({"type": "object", "properties": {"path": path, "track": {"type": "string"}, "time": {"type": "number"}, "value": {}, "interpolation": {"enum": ["step", "linear", "smooth"]}}, "required": ["track", "time", "value"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let (track, time) = (track_arg(args)?, num(args, "time")?);
                let value = anim_value(args.get("value").unwrap_or(&Value::Null))?;
                let mode = interp(args.get("interpolation"))?;
                edit(editor, args, |p| {
                    if time > p.1 + EPS {
                        p.1 = time;
                    }
                    let key = Keyframe::new(time, value);
                    match p.2.iter_mut().find(|t| t.0 == track) {
                        Some(t) => {
                            if let Some(m) = mode {
                                t.1 = m;
                            }
                            t.2.retain(|k| (k.time - time).abs() > EPS);
                            let at = t.2.partition_point(|k| k.time < time);
                            t.2.insert(at, key);
                        }
                        None => {
                            let default = if matches!(value, AnimValue::Bool(_) | AnimValue::U32(_)) {
                                Interpolation::Step
                            } else {
                                Interpolation::Linear
                            };
                            p.2.push((track, mode.unwrap_or(default), vec![key]));
                        }
                    }
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "timeline.key.delete",
                "Deletes a track's key at a time (and the track with its last key); undoable.",
                json!({"type": "object", "properties": {"path": path, "track": {"type": "string"}, "time": {"type": "number"}}, "required": ["track", "time"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let (track, time) = (track_arg(args)?, num(args, "time")?);
                edit(editor, args, |p| {
                    let t = p.2.iter_mut().find(|t| t.0 == track).ok_or(format!("no track '{track}'"))?;
                    let n = t.2.len();
                    t.2.retain(|k| (k.time - time).abs() > EPS);
                    if t.2.len() == n {
                        return Err(format!("'{track}' has no key at {time}"));
                    }
                    p.2.retain(|t| !t.2.is_empty());
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "timeline.key.move",
                "Moves a track's key from one time to another; undoable.",
                json!({"type": "object", "properties": {"path": path, "track": {"type": "string"}, "from": {"type": "number"}, "to": {"type": "number"}}, "required": ["track", "from", "to"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let (track, from, to) = (track_arg(args)?, num(args, "from")?, num(args, "to")?);
                edit(editor, args, |p| {
                    let t = p.2.iter_mut().find(|t| t.0 == track).ok_or(format!("no track '{track}'"))?;
                    let i = t.2.iter().position(|k| (k.time - from).abs() <= EPS).ok_or(format!("'{track}' has no key at {from}"))?;
                    let mut key = t.2.remove(i);
                    key.time = to;
                    t.2.retain(|k| (k.time - to).abs() > EPS);
                    let at = t.2.partition_point(|k| k.time < to);
                    t.2.insert(at, key);
                    if to > p.1 {
                        p.1 = to;
                    }
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "timeline.duration",
                "Sets the clip's length in seconds (keys must fit); undoable.",
                json!({"type": "object", "properties": {"path": path, "seconds": {"type": "number"}}, "required": ["seconds"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let s = num(args, "seconds")?;
                edit(editor, args, |p| {
                    p.1 = s;
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "timeline.seek",
                "Moves the timeline's playhead (clamped to the clip).",
                json!({"type": "object", "properties": {"time": {"type": "number"}}, "required": ["time"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let mut t = num(args, "time")?.max(0.0);
                if let Ok(doc) = doc_for(editor, &Value::Null) {
                    t = t.min(doc.clip.duration());
                }
                let t = (t * 1000.0).round() / 1000.0;
                editor.state_mut().tools.insert(PLAYHEAD.into(), json!({"time": t}));
                Ok(json!(t))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "timeline.sample",
                "Every track's value at a time (default: the playhead).",
                json!({"type": "object", "properties": {"path": path, "time": {"type": "number"}}, "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let t = args.get("time").and_then(Value::as_f64).map_or_else(|| playhead(editor), |v| v as f32);
                let doc = doc_for(editor, args)?;
                let mut out = serde_json::Map::new();
                for track in doc.clip.tracks() {
                    out.insert(track.property().to_owned(), serde_json::to_value(track.sample(t)).map_err(|e| e.to_string())?);
                }
                Ok(Value::Object(out))
            },
        )?;
        editor.add_panel(Panel::new("Timeline", |editor| {
            let mut items = vec![PanelItem::heading("Timeline")];
            let Some((path, doc)) = editor.active_as::<ClipDoc>() else {
                items.push(PanelItem::text("Open a .clip.json (doc.open)."));
                return items;
            };
            let clip = &doc.clip;
            let t = playhead(editor);
            items.push(PanelItem::text(format!(
                "{path}  ({}, {:.2} s)",
                clip.name(),
                clip.duration()
            )));
            items.push(PanelItem::text(format!("time {t:.2} s")));
            let seek = |label: &str, to: f32| {
                PanelItem::button(
                    label,
                    ActionRequest::new("timeline.seek", json!({"time": to})),
                )
            };
            items.push(PanelItem::Row(vec![
                seek("|<", 0.0),
                seek("-0.1", t - 0.1),
                seek("+0.1", t + 0.1),
                seek(">|", clip.duration()),
            ]));
            for track in clip.tracks() {
                let keys: Vec<String> = track
                    .keyframes()
                    .iter()
                    .map(|k| format!("{:.2}", k.time))
                    .collect();
                items.push(PanelItem::text(format!(
                    "{} [{:?}]: {}",
                    track.property(),
                    track.interpolation(),
                    keys.join(" ")
                )));
                let value = track.sample(t);
                items.push(PanelItem::text(format!("  = {value:?}")));
                let on_key = track.keyframes().iter().any(|k| (k.time - t).abs() <= EPS);
                let v = serde_json::to_value(value).unwrap_or(Value::Null);
                let mut row = vec![PanelItem::button(
                    "Key here",
                    ActionRequest::new(
                        "timeline.key",
                        json!({"track": track.property(), "time": t, "value": v}),
                    ),
                )];
                if on_key {
                    row.push(PanelItem::button(
                        "Delete key",
                        ActionRequest::new(
                            "timeline.key.delete",
                            json!({"track": track.property(), "time": t}),
                        ),
                    ));
                }
                items.push(PanelItem::Row(row));
            }
            items
        }));
        Ok(())
    }
}
