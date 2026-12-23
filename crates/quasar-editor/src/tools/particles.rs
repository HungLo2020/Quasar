//! Particle effects (`.particles.json`, feature `tools`): how smoke,
//! sparks, rain and magic look. The scene shows an effect while it changes.
//!
//! An effect has one or more parts, such as the smoke, the flames and the
//! sparks of a fire. Actions (undoable, on the active document unless `path`
//! is given; `part` is the selected part unless given, from 0):
//!
//! - `particles.set {part?, rate?, burst?, life?, ...}`: any of the fields of
//!   [`ParticleEffect`]
//! - `particles.color.add {part?, at?, color?}`, `particles.color.set {part?,
//!   at, color}`, `particles.color.remove {part?, at}`
//! - `particles.part.add {like?}`, `particles.part.remove {part?}`,
//!   `particles.part.move {part?, to}`
//!
//! Not undoable: `particles.new {path, like?, node?}` writes a new effect
//! from one of [`EXAMPLES`], or from what a node with `Particles` has, and
//! `particles.select {part}`.
use super::doc_path;
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor, ViewMode};
use quasar_components::ParticleEffect;
use quasar_ui::property::PropertyValue;
use serde_json::{Map, Value, json};
use std::any::Any;

pub const KIND: &str = "particles";
/// What the files of effects end with.
pub const SUFFIX: &str = ".particles.json";
/// The panel's title, and the state key of the selected part.
pub const PANEL: &str = "Particles";
const SELECTED: &str = "particles";

/// Effects to start from: a name and the parts in JSON.
#[rustfmt::skip]
pub const EXAMPLES: &[(&str, &str)] = &[
    ("plain", "[{}]"),
    ("sparks", r#"[{"rate": 40, "life": [0.3, 0.8], "spread": 60, "speed": [2, 5], "pull": [0, -9, 0],
        "size": [0.08, 0.02], "stretch": 0.04, "glow": true,
        "colors": [[1, 0.9, 0.5, 1], [1, 0.4, 0.05, 0]]}]"#),
    ("smoke", r#"[{"rate": 8, "life": [2, 3], "area": [0.3, 0.1, 0.3], "spread": 15, "speed": [0.6, 0.9],
        "sway": 0.3, "size": [0.4, 1.4], "spin": [-20, 20],
        "colors": [[0.6, 0.6, 0.62, 0], [0.5, 0.5, 0.52, 0.3], [0.4, 0.4, 0.42, 0]]}]"#),
    ("fire", r#"[{"rate": 6, "life": [2, 3], "area": [0.3, 0.1, 0.3], "spread": 15, "speed": [0.6, 0.9],
        "sway": 0.3, "size": [0.3, 1.1], "spin": [-20, 20],
        "colors": [[0.6, 0.6, 0.62, 0], [0.5, 0.5, 0.52, 0.3], [0.4, 0.4, 0.42, 0]]},
       {"rate": 60, "life": [0.4, 0.8], "area": [0.4, 0.05, 0.4], "spread": 15, "speed": [0.6, 1.3],
        "sway": 0.3, "size": [0.55, 0.15], "size_varies": 0.3, "glow": true, "spin": [-90, 90],
        "colors": [[1, 0.7, 0.2, 0], [1, 0.4, 0.08, 0.7], [0.9, 0.12, 0.02, 0.4], [0.3, 0.02, 0, 0]]},
       {"rate": 6, "life": [0.6, 1.2], "area": [0.3, 0.1, 0.3], "spread": 25, "speed": [1.5, 3],
        "sway": 1, "size": [0.05, 0.02], "glow": true, "colors": [[1, 0.8, 0.4, 1], [1, 0.3, 0, 0]]}]"#),
    ("explosion", r#"[{"rate": 0, "burst": 24, "life": [0.6, 1.2], "area": [0.4, 0.4, 0.4], "spread": 180,
        "speed": [1, 3], "drag": 2, "size": [0.5, 1.4], "size_varies": 0.4, "spin": [-60, 60],
        "colors": [[0.35, 0.33, 0.32, 0.8], [0.2, 0.2, 0.2, 0]]},
       {"rate": 0, "burst": 30, "life": [0.2, 0.5], "area": [0.2, 0.2, 0.2], "spread": 180, "speed": [2, 6],
        "drag": 3, "size": [0.7, 0.2], "glow": true,
        "colors": [[1, 0.9, 0.6, 1], [1, 0.4, 0.1, 0.8], [0.6, 0.05, 0, 0]]},
       {"rate": 0, "burst": 40, "life": [0.4, 1], "spread": 180, "speed": [5, 11], "pull": [0, -9, 0],
        "drag": 1, "size": [0.08, 0.02], "stretch": 0.04, "glow": true,
        "colors": [[1, 0.9, 0.6, 1], [1, 0.4, 0, 0]]}]"#),
    ("dust", r#"[{"rate": 0, "burst": 10, "life": [0.3, 0.6], "area": [0.5, 0, 0.5], "spread": 80,
        "speed": [0.6, 1.4], "drag": 3, "size": [0.15, 0.4], "size_varies": 0.4,
        "colors": [[0.75, 0.68, 0.55, 0.6], [0.75, 0.68, 0.55, 0]]}]"#),
    ("magic", r#"[{"rate": 30, "life": [0.6, 1.4], "area": [0.8, 0.8, 0.8], "spread": 180, "speed": [0.1, 0.5],
        "pull": [0, 0.8, 0], "sway": 0.8, "size": [0.14, 0], "size_varies": 0.5, "glow": true,
        "colors": [[0.4, 0.8, 1, 0], [0.6, 0.5, 1, 1], [1, 0.4, 0.9, 0]]}]"#),
    ("rain", r#"[{"rate": 300, "life": [0.7, 0.9], "area": [20, 0, 20], "direction": [0.1, -1, 0], "spread": 1,
        "speed": [14, 17], "size": [0.04, 0.04], "stretch": 0.05,
        "colors": [[0.7, 0.8, 1, 0.5], [0.7, 0.8, 1, 0.3]]}]"#),
    ("snow", r#"[{"rate": 60, "life": [6, 8], "area": [20, 0, 20], "direction": [0, -1, 0], "spread": 10,
        "speed": [1, 1.6], "sway": 0.5, "size": [0.1, 0.1], "size_varies": 0.5,
        "colors": [[1, 1, 1, 0], [1, 1, 1, 0.9], [1, 1, 1, 0.9], [1, 1, 1, 0]]}]"#),
];

/// A field: its name in the file, what people read, and what it does.
type Field = (&'static str, &'static str, &'static str);

/// Every field but the colors, under the headings of the panel.
#[rustfmt::skip]
const FIELDS: &[(&str, &[Field])] = &[
    ("When", &[
        ("rate", "A second", "how many a second"),
        ("burst", "At once", "how many at once when it starts"),
        ("duration", "Goes on (s)", "how many seconds it lets out new ones; 0 is forever"),
        ("repeat", "Again", "start over when `duration` has passed"),
        ("delay", "Waits (s)", "seconds before it starts"),
        ("life", "Lives (s)", "how many seconds each lives, at least and at most"),
        ("many", "Very many", "let the graphics card move them, for tens of thousands and more"),
    ]),
    ("Way", &[
        ("area", "Area", "the size of the box they appear in"),
        ("direction", "Direction", "which way they fly off"),
        ("spread", "Spread°", "how far from the direction they may go: 0 is straight, 180 every way"),
        ("speed", "Speed", "units a second, at least and at most"),
        ("pull", "Pull", "speeds them up each second: 0, -9.8, 0 falls"),
        ("drag", "Drag", "how much of its speed one loses each second"),
        ("sway", "Sway", "how strongly they waver, in units a second"),
        ("follow", "Follow", "move along with the entity after they appeared"),
    ]),
    ("Look", &[
        ("size", "Size", "how large they are at first and at the end"),
        ("size_varies", "Size varies", "how much larger or smaller one may be: 0.5 is by half"),
        ("image", "Picture", "a PNG in the asset folder; soft dots without one"),
        ("spin", "Spin°", "degrees a second they turn, at least and at most"),
        ("stretch", "Stretch", "makes fast ones long: how many seconds of their way they cover"),
        ("glow", "Glow", "add to what is behind them, as light does"),
        ("flat", "Flat (2D)", "stay in the plane of the entity, for 2D games"),
        ("layer", "Layer", "drawn on the same layer as sprites with this number"),
    ]),
];

/// An open effect: its parts, each drawn over the one before.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectDoc {
    pub parts: Vec<ParticleEffect>,
}

impl Document for EffectDoc {
    /// `{"parts": [<every part>]}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let parts = op.get("parts").ok_or("an effect op has 'parts'")?;
        let parts: Vec<ParticleEffect> =
            serde_json::from_value(parts.clone()).map_err(|e| e.to_string())?;
        if parts == self.parts {
            return Ok(Value::Null);
        }
        let old = serde_json::to_value(&self.parts).map_err(|e| e.to_string())?;
        self.parts = parts;
        Ok(json!({ "parts": old }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(effect_text(&self.parts).into_bytes())
    }

    fn summary(&self) -> Value {
        let parts: Vec<Value> = self.parts.iter().map(own_fields).map(Value::from).collect();
        json!({ "parts": parts })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A number as people write it: 0.1, and not 0.10000000149011612.
pub(super) fn tidy(value: &Value) -> Value {
    match value {
        Value::Array(all) => all.iter().map(tidy).collect(),
        Value::Number(n) if n.is_f64() => {
            let n = n.as_f64().unwrap_or(0.0);
            let short: f64 = (n as f32).to_string().parse().unwrap_or(n);
            if short.fract() == 0.0 && short.abs() < 1e9 {
                json!(short as i64)
            } else {
                json!(short)
            }
        }
        other => other.clone(),
    }
}

/// What a part says other than the defaults, in the order of the panel.
fn own_fields(part: &ParticleEffect) -> Map<String, Value> {
    let all = |part| serde_json::to_value(part).unwrap_or_default();
    let (own, usual) = (all(part), all(&ParticleEffect::default()));
    field_names()
        .filter(|name| own[name] != usual[name])
        .map(|name| (name.to_owned(), tidy(&own[name])))
        .collect()
}

fn field_names() -> impl Iterator<Item = &'static str> {
    let fields = FIELDS.iter().flat_map(|(_, fields)| fields.iter());
    fields.map(|(name, _, _)| *name).chain(["colors"])
}

/// An effect's file: what isn't as usual, one field on each line.
fn effect_text(parts: &[ParticleEffect]) -> String {
    let part_text = |part: &ParticleEffect, indent: &str| {
        let own = own_fields(part);
        let line = |value: &Value| value.to_string().replace(',', ", ");
        let lines: Vec<String> = field_names()
            .filter_map(|name| Some((name, own.get(name)?)))
            .map(|(name, value)| match value {
                Value::String(_) => format!("{indent}  \"{name}\": {value}"),
                value => format!("{indent}  \"{name}\": {}", line(value)),
            })
            .collect();
        match lines.is_empty() {
            true => format!("{indent}{{}}"),
            false => format!("{indent}{{\n{}\n{indent}}}", lines.join(",\n")),
        }
    };
    match parts {
        [one] => part_text(one, "") + "\n",
        parts => {
            let parts: Vec<String> = parts.iter().map(|p| part_text(p, "  ")).collect();
            format!("[\n{}\n]\n", parts.join(",\n"))
        }
    }
}

/// Reads an effect's file: one part or a list of them.
fn read(bytes: &[u8]) -> Result<Vec<ParticleEffect>, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let parts = if value.is_array() {
        serde_json::from_value(value)
    } else {
        serde_json::from_value(value).map(|part| vec![part])
    };
    parts.map_err(|e| e.to_string())
}

/// The parts of an example, for a 2D or a 3D scene.
fn example(name: &str, flat: bool) -> Result<Vec<ParticleEffect>, String> {
    let found = EXAMPLES.iter().find(|(n, _)| *n == name);
    let names = || {
        let names: Vec<&str> = EXAMPLES.iter().map(|(n, _)| *n).collect();
        names.join(", ")
    };
    let (_, parts) = found.ok_or_else(|| format!("no example '{name}': there are {}", names()))?;
    let mut parts: Vec<ParticleEffect> =
        serde_json::from_str(parts).map_err(|e| format!("{name}: {e}"))?;
    if flat {
        for part in &mut parts {
            part.flat = true;
            part.area[2] = 0.0;
            // In front of what a scene usually has.
            part.layer = 10;
        }
    }
    Ok(parts)
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a EffectDoc, String> {
    match doc_path(args) {
        Some(p) => (editor.documents()).get_as::<EffectDoc>(&crate::docs::clean_path(p)?),
        None => editor.active_as::<EffectDoc>().map(|(_, d)| d),
    }
    .ok_or_else(|| "open a particle effect first (doc.open a .particles.json)".into())
}

fn whole(args: &Value, key: &str) -> Result<Option<usize>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => (v.as_u64())
            .map(|n| Some(n as usize))
            .ok_or_else(|| format!("'{key}' must be a whole number")),
    }
}

/// The selected part.
fn selected(editor: &Editor, doc: &EffectDoc) -> usize {
    let part = editor.tool_settings(SELECTED).get("part");
    let part = part.and_then(Value::as_u64).unwrap_or(0) as usize;
    part.min(doc.parts.len().saturating_sub(1))
}

fn select(editor: &mut Editor, part: usize) -> Result<Value, String> {
    editor.set_tool_settings(SELECTED, json!({ "part": part }))
}

/// The part an action is about.
fn part_of(editor: &Editor, args: &Value) -> Result<usize, String> {
    let doc = doc_for(editor, args)?;
    let part = whole(args, "part")?.unwrap_or_else(|| selected(editor, doc));
    match doc.parts.len() {
        count if part < count => Ok(part),
        count => Err(format!("the effect has {count} parts")),
    }
}

/// Changes the parts as one step to undo.
fn edit(
    editor: &mut Editor,
    args: &Value,
    change: impl FnOnce(&mut Vec<ParticleEffect>) -> Result<(), String>,
) -> Result<Value, String> {
    let mut parts = doc_for(editor, args)?.parts.clone();
    change(&mut parts)?;
    let parts = serde_json::to_value(&parts).map_err(|e| e.to_string())?;
    editor.edit_document(doc_path(args), &json!({ "parts": parts }))
}

fn set_fields(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let part = part_of(editor, args)?;
    let fields = args.as_object().cloned().unwrap_or_default();
    edit(editor, args, |parts| {
        let mut now = serde_json::to_value(&parts[part]).map_err(|e| e.to_string())?;
        for (key, value) in fields {
            if field_names().any(|name| name == key) {
                now[&key] = value;
            }
        }
        parts[part] = serde_json::from_value(now).map_err(|e| e.to_string())?;
        Ok(())
    })
}

fn color_of(args: &Value) -> Result<Option<[f32; 4]>, String> {
    let color = args.get("color").filter(|c| !c.is_null());
    let read = |c: &Value| serde_json::from_value(c.clone());
    color
        .map(read)
        .transpose()
        .map_err(|_| "'color' is red, green, blue and alpha, from 0 to 1".into())
}

fn new_effect(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = doc_path(args).ok_or("give the 'path' of the new effect")?;
    let mut path = crate::docs::clean_path(path)?;
    if !path.ends_with(SUFFIX) {
        path += SUFFIX;
    }
    let file = editor.assets_root().join(&path);
    if file.exists() {
        return Err(format!("{path} is there already"));
    }
    let node = args.get("node").and_then(Value::as_str).map(str::to_owned);
    let own = match &node {
        Some(id) => Some(
            (editor.scene().node(id))
                .and_then(|n| n.components.get("Particles"))
                .ok_or_else(|| format!("{id} has no Particles"))?,
        ),
        None => None,
    };
    let like = args.get("like").and_then(Value::as_str);
    let flat = args.get("flat").and_then(Value::as_bool);
    let flat = flat.unwrap_or(editor.state().camera.mode == ViewMode::TwoD);
    let parts = match (like.filter(|l| !l.is_empty()), own) {
        (Some(like), _) => example(like, flat)?,
        (None, Some(own)) if own.get("effect").is_some() => {
            vec![serde_json::from_value(own["effect"].clone()).map_err(|e| e.to_string())?]
        }
        _ => example("plain", flat)?,
    };
    crate::docs::save(&file, effect_text(&parts).as_bytes())?;
    if let Some(id) = node {
        editor.edit(vec![EditCommand::SetField {
            address: format!("{id}:Particles.file"),
            value: json!(path),
        }])?;
    }
    select(editor, 0)?;
    Ok(json!({ "path": path }))
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct ParticlesPlugin;

impl EditorPlugin for ParticlesPlugin {
    fn name(&self) -> &str {
        "particles"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let load = |_: &std::path::Path, bytes: &[u8]| {
            let parts = read(bytes)?;
            Ok(Box::new(EffectDoc { parts }) as Box<dyn Document>)
        };
        editor.register_document(
            DocumentKind::new(KIND, SUFFIX, load)
                .with_panel(PANEL)
                .live(),
        )?;
        let args = |mut properties: Value, required: &[&str]| {
            properties["path"] = json!({"type": "string"});
            json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
        };
        let (int, text) = (
            json!({"type": "integer", "minimum": 0}),
            json!({"type": "string"}),
        );
        let names: Vec<&str> = EXAMPLES.iter().map(|(name, _)| *name).collect();
        let like = json!({"type": "string", "enum": names, "title": "Start from", "description": "an example to start from"});
        let color = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "red, green, blue and alpha, from 0 to 1"});
        let mut fields = json!({"part": int, "colors": {"type": "array", "items": color,
            "description": "the colors they go through while they live"}});
        let usual = serde_json::to_value(ParticleEffect::default()).map_err(|e| e.to_string())?;
        for (name, _, about) in FIELDS.iter().flat_map(|(_, fields)| fields.iter()) {
            fields[name] = match &usual[name] {
                Value::Bool(_) => json!({"type": "boolean", "description": about}),
                Value::String(_) => json!({"type": "string", "description": about}),
                Value::Array(all) => {
                    json!({"type": "array", "items": {"type": "number"}, "minItems": all.len(), "maxItems": all.len(), "description": about})
                }
                _ => json!({"type": "number", "description": about}),
            };
        }
        editor.register_action(
            ActionInfo::new(
                "particles.new",
                "Writes a new particle effect, from an example to start with. With `node`, it is what that node's Particles has, and the node then uses the file. In the 2D view it is made for 2D.",
                args(json!({"like": like, "node": text, "flat": {"type": "boolean", "title": "For 2D", "description": "for a 2D scene"}}), &["path"]),
                false,
            ),
            new_effect,
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.set",
                "Changes fields of a part of a particle effect; undoable.",
                args(fields, &[]),
                false,
            )
            .with_trial(),
            set_fields,
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.color.add",
                "Adds a color to those particles go through while they live, at the end unless `at` gives a place; undoable.",
                args(json!({"part": int, "at": int, "color": color}), &[]),
                false,
            ),
            |editor, args| {
                let part = part_of(editor, args)?;
                let (at, color) = (whole(args, "at")?, color_of(args)?);
                edit(editor, args, |parts| {
                    let colors = &mut parts[part].colors;
                    let at = at.unwrap_or(colors.len()).min(colors.len());
                    let like = colors.get(at.saturating_sub(1)).copied();
                    colors.insert(at, color.or(like).unwrap_or([1.0; 4]));
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.color.set",
                "Changes one of the colors of a part of a particle effect; undoable.",
                args(
                    json!({"part": int, "at": int, "color": color}),
                    &["at", "color"],
                ),
                false,
            )
            .with_trial(),
            |editor, args| {
                let part = part_of(editor, args)?;
                let at = whole(args, "at")?.ok_or("'at' is required")?;
                let color = color_of(args)?.ok_or("'color' is required")?;
                edit(editor, args, |parts| {
                    let slot = parts[part].colors.get_mut(at);
                    *slot.ok_or_else(|| format!("there is no color {at}"))? = color;
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.color.remove",
                "Removes one of the colors of a part of a particle effect; undoable. The last one stays.",
                args(json!({"part": int, "at": int}), &["at"]),
                false,
            ),
            |editor, args| {
                let part = part_of(editor, args)?;
                let at = whole(args, "at")?.ok_or("'at' is required")?;
                edit(editor, args, |parts| {
                    let colors = &mut parts[part].colors;
                    if at >= colors.len() || colors.len() == 1 {
                        return Err(format!("color {at} can't be removed"));
                    }
                    colors.remove(at);
                    Ok(())
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.part.add",
                "Adds a part to a particle effect, drawn over the others, and selects it; undoable. It is as the selected one, or as the first part of an example.",
                args(json!({ "like": like }), &[]),
                false,
            ),
            |editor, args| {
                let doc = doc_for(editor, args)?;
                let now = doc.parts.get(selected(editor, doc)).cloned();
                let flat = now.as_ref().is_some_and(|p| p.flat);
                let new = match args.get("like").and_then(Value::as_str) {
                    Some(like) => example(like, flat)?.into_iter().next(),
                    None => now,
                };
                let at = doc.parts.len();
                edit(editor, args, |parts| {
                    parts.push(new.unwrap_or_default());
                    Ok(())
                })?;
                select(editor, at)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.part.remove",
                "Removes a part of a particle effect; undoable. The last one stays.",
                args(json!({ "part": int }), &[]),
                false,
            ),
            |editor, args| {
                let part = part_of(editor, args)?;
                edit(editor, args, |parts| {
                    if parts.len() == 1 {
                        return Err("an effect needs a part; delete its file instead".into());
                    }
                    parts.remove(part);
                    Ok(())
                })?;
                select(editor, part.saturating_sub(1))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.part.move",
                "Moves a part of a particle effect to another place; later ones are drawn over earlier ones. Undoable.",
                args(json!({"part": int, "to": int}), &["to"]),
                false,
            ),
            |editor, args| {
                let part = part_of(editor, args)?;
                let to = whole(args, "to")?.ok_or("'to' is required")?;
                let to = to.min(doc_for(editor, args)?.parts.len() - 1);
                edit(editor, args, |parts| {
                    let moved = parts.remove(part);
                    parts.insert(to, moved);
                    Ok(())
                })?;
                select(editor, to)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "particles.select",
                "Selects a part of the open particle effect.",
                args(json!({ "part": int }), &["part"]),
                false,
            ),
            |editor, args| {
                let part = part_of(editor, args)?;
                select(editor, part)
            },
        )?;
        editor.add_panel(Panel::new(PANEL, panel));
        editor.add_inspector("Particles", |_, id, value| {
            match value["file"].as_str().unwrap_or_default() {
                "" => vec![PanelItem::ask(
                    "New effect file…",
                    ActionRequest::new(
                        "particles.new",
                        json!({"path": format!("effects/{id}{SUFFIX}"), "node": id, "like": null, "flat": null}),
                    ),
                )],
                file => vec![PanelItem::button(
                    "Edit effect",
                    ActionRequest::new("doc.open", json!({ "path": file })),
                )],
            }
        });
        Ok(())
    }
}

/// What a field of an effect is edited as.
fn property(name: &str, value: &Value) -> PropertyValue {
    let speed = match name {
        "rate" | "spread" | "spin" => 0.5,
        _ => 0.02,
    };
    let list = |v: &Value| {
        v.as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
    };
    match value {
        Value::Bool(on) => PropertyValue::Bool(*on),
        Value::String(text) => PropertyValue::Asset(text.clone()),
        Value::Array(_) => PropertyValue::Numbers {
            values: list(value).unwrap_or_default(),
            speed,
            color: false,
        },
        value => {
            let integer = matches!(name, "burst" | "layer");
            PropertyValue::Number {
                value: value.as_f64().unwrap_or(0.0),
                speed: if integer { 0.1 } else { speed },
                integer,
            }
        }
    }
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let act = |action: &str, args: Value| ActionRequest::new(action, args);
    let Some((path, doc)) = editor.active_as::<EffectDoc>() else {
        let new = json!({"path": "effects/new.particles.json", "like": "fire", "node": null});
        return vec![
            PanelItem::heading("Particle effects"),
            PanelItem::text("Double-click a .particles.json in Assets to edit it here,"),
            PanelItem::text("or make one:"),
            PanelItem::ask("New particle effect…", act("particles.new", new)),
        ];
    };
    let dirty = editor.documents().is_dirty(path);
    let shown = (editor.scene().nodes.iter())
        .filter_map(|n| n.components.get("Particles"))
        .any(|p| p["file"].as_str() == Some(path));
    let mut items = vec![
        PanelItem::heading(format!("{path}{}", if dirty { " *" } else { "" })),
        PanelItem::Row(vec![
            PanelItem::button("Save", act("doc.save", json!({ "path": path }))),
            PanelItem::button(
                "Add to scene",
                act("asset.instance", json!({ "path": path })),
            ),
        ]),
    ];
    if !shown {
        items.push(PanelItem::text(
            "Nothing in the scene uses it: add it to see it while you change it.",
        ));
    }
    let at = selected(editor, doc);
    let Some(part) = doc.parts.get(at) else {
        items.push(PanelItem::button(
            "+ Part",
            act("particles.part.add", json!({})),
        ));
        return items;
    };
    let mut parts: Vec<PanelItem> = (0..doc.parts.len())
        .map(|i| {
            let select = act("particles.select", json!({ "part": i }));
            PanelItem::toggle(format!("Part {}", i + 1), i == at, select)
        })
        .collect();
    parts.push(PanelItem::button(
        "+ Part",
        act("particles.part.add", json!({})),
    ));
    if doc.parts.len() > 1 {
        let to = |to: usize| act("particles.part.move", json!({"part": at, "to": to}));
        parts.push(PanelItem::button("Behind", to(at.saturating_sub(1))));
        parts.push(PanelItem::button("In front", to(at + 1)));
        parts.push(PanelItem::button(
            "Remove part",
            act("particles.part.remove", json!({ "part": at })),
        ));
    }
    items.push(PanelItem::Grid {
        min_width: 90.0,
        items: parts,
    });
    let values = tidy_fields(part);
    let mut columns: Vec<Vec<PanelItem>> = (FIELDS.iter())
        .map(|(heading, fields)| {
            let mut column = vec![PanelItem::heading(*heading)];
            for (name, label, _) in *fields {
                let value = property(name, &values[*name]);
                let set = act("particles.set", json!({ "part": at }));
                column.push(PanelItem::field(*label, value, set, *name));
            }
            column
        })
        .collect();
    let mut colors = vec![PanelItem::heading("Colors, one after another")];
    for (i, color) in part.colors.iter().enumerate() {
        let value = PropertyValue::Numbers {
            values: color.iter().map(|c| f64::from(*c)).collect(),
            speed: 0.01,
            color: true,
        };
        let set = act("particles.color.set", json!({"part": at, "at": i}));
        colors.push(PanelItem::field((i + 1).to_string(), value, set, "color"));
    }
    let last = part.colors.len().saturating_sub(1);
    let mut row = vec![PanelItem::button(
        "+ Color",
        act("particles.color.add", json!({ "part": at })),
    )];
    if last > 0 {
        row.push(PanelItem::button(
            "- Color",
            act("particles.color.remove", json!({"part": at, "at": last})),
        ));
    }
    colors.push(PanelItem::Row(row));
    // Under the shortest column, so that all fits beside one another.
    columns[0].extend(colors);
    items.push(PanelItem::Grid {
        min_width: 290.0,
        items: columns.into_iter().map(PanelItem::Column).collect(),
    });
    items
}

/// Every field of a part.
fn tidy_fields(part: &ParticleEffect) -> Value {
    let all = serde_json::to_value(part).unwrap_or_default();
    let tidied = |(name, value): (&String, &Value)| (name.clone(), tidy(value));
    let fields = all.as_object().into_iter().flatten();
    Value::Object(fields.map(tidied).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_is_in_the_panel_and_examples_read_back() {
        let usual = serde_json::to_value(ParticleEffect::default()).unwrap();
        let mut all: Vec<&str> = usual.as_object().unwrap().keys().map(|k| &**k).collect();
        let mut named: Vec<&str> = field_names().collect();
        all.sort_unstable();
        named.sort_unstable();
        assert_eq!(all, named);
        for (name, _) in EXAMPLES {
            for flat in [false, true] {
                let parts = example(name, flat).unwrap();
                let text = effect_text(&parts);
                assert_eq!(read(text.as_bytes()).unwrap(), parts);
                assert!(!text.contains("00001") && !text.contains(".0,"), "{text}");
            }
        }
    }
}
