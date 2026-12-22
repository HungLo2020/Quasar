//! A tool of this game for Quasar's editor (feature `editor`): draws the
//! maps of [`brush`](crate::brush) and changes them. A project adds it with
//! `editor.add_plugin(BrushPlugin)`.
//!
//! Files ending in `.brush.json` open as brush maps; any other map file
//! opens with `doc.open {"path": ..., "kind": "brush-map"}`. Every edit
//! is checked by building the map (`BrushMap::build`), so a refused edit
//! leaves the file valid. Actions (undoable, on the active document unless
//! `path` is given): `brush.add {min, max, contents?}`,
//! `brush.move {index, offset}`, `brush.resize {index, min, max}`,
//! `brush.delete {index}`, `brush.set {list, index, value}` and
//! `brush.insert {list, value, index?}` for any entry of `brushes`,
//! `cells`, `portals` or `props`, and `brush.create {path, name?}` for a
//! new, empty map.
//!
//! The `brush.box` tool: drag on the ground to add a box brush (snapped to
//! the tool's `snap`, `height` tall), click to select a brush, Shift+drag
//! to move the brush under the pointer, Ctrl+click to delete it.
use crate::brush::{BrushMap, MapFile, Shape};
use quasar_editor::docs::{Document, DocumentKind};
use quasar_editor::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
use quasar_editor::tools::{color_of, doc_path, setting, vec3_arg, wire_box};
use quasar_editor::view::{HOT, ViewCamera, ViewPaint};
use quasar_editor::{ActionInfo, ActionRequest, Editor};
use serde_json::{Value, json};
use std::any::Any;

pub const KIND: &str = "brush-map";
pub const SUFFIX: &str = ".brush.json";
pub const TOOL: &str = "brush.box";
const LISTS: [&str; 4] = ["brushes", "cells", "portals", "props"];

/// An open brush map.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushMapDoc {
    pub file: MapFile,
    newline: bool,
}

impl BrushMapDoc {
    pub fn parse(text: &str) -> Result<Self, String> {
        let map = BrushMap::from_json(text).map_err(|e| e.to_string())?;
        Ok(Self {
            file: map.file().clone(),
            newline: text.ends_with('\n'),
        })
    }

    /// A brush's box (its bounds for plane brushes).
    pub fn bounds(&self, index: usize) -> Option<([f32; 3], [f32; 3])> {
        match &self.file.brushes.get(index)?.shape {
            Shape::Box { min, max } => Some((min.to_array(), max.to_array())),
            Shape::Planes(_) => None,
        }
    }
}

impl Document for BrushMapDoc {
    /// `{"list": "brushes", "index": i, "set" | "insert": value}` or
    /// `{"list": .., "index": i, "remove": true}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let list = op
            .get("list")
            .and_then(Value::as_str)
            .ok_or("'list' is required")?;
        if !LISTS.contains(&list) {
            return Err(format!("'list' is one of {LISTS:?}"));
        }
        let mut doc = serde_json::to_value(&self.file).map_err(|e| e.to_string())?;
        let items = doc
            .get_mut(list)
            .and_then(Value::as_array_mut)
            .ok_or("bad map")?;
        let index = op
            .get("index")
            .and_then(Value::as_u64)
            .map(|i| i as usize)
            .ok_or("'index' is required")?;
        let undo = if let Some(v) = op.get("set") {
            let old = items
                .get_mut(index)
                .ok_or(format!("no {list} entry {index}"))?;
            let old = std::mem::replace(old, v.clone());
            json!({"list": list, "index": index, "set": old})
        } else if let Some(v) = op.get("insert") {
            if index > items.len() {
                return Err(format!("{list} has {} entries", items.len()));
            }
            items.insert(index, v.clone());
            json!({"list": list, "index": index, "remove": true})
        } else if op.get("remove").and_then(Value::as_bool) == Some(true) {
            if index >= items.len() {
                return Err(format!("no {list} entry {index}"));
            }
            let old = items.remove(index);
            json!({"list": list, "index": index, "insert": old})
        } else {
            return Err("a brush-map op has 'set', 'insert' or 'remove'".into());
        };
        let file: MapFile = serde_json::from_value(doc).map_err(|e| e.to_string())?;
        let built = BrushMap::build(file).map_err(|e| e.to_string())?;
        self.file = built.file().clone();
        Ok(undo)
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        let mut text = serde_json::to_string_pretty(&self.file).map_err(|e| e.to_string())?;
        if self.newline {
            text.push('\n');
        }
        Ok(text.into_bytes())
    }

    fn summary(&self) -> Value {
        json!({"name": self.file.name, "brushes": self.file.brushes.len(), "cells": self.file.cells.len(),
               "portals": self.file.portals.len(), "props": self.file.props.len()})
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn active(editor: &Editor) -> Option<&BrushMapDoc> {
    editor.active_as::<BrushMapDoc>().map(|(_, d)| d)
}

fn snap_of(editor: &Editor) -> f32 {
    setting(editor, TOOL, "snap")
        .and_then(Value::as_f64)
        .unwrap_or(0.5)
        .max(0.001) as f32
}

fn height_of(editor: &Editor) -> f32 {
    setting(editor, TOOL, "height")
        .and_then(Value::as_f64)
        .unwrap_or(3.0) as f32
}

fn snap(v: f32, s: f32) -> f32 {
    ((v / s).round() * s * 1000.0).round() / 1000.0
}

/// The nearest box brush a ray hits.
pub fn pick(doc: &BrushMapDoc, origin: [f32; 3], dir: [f32; 3]) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for i in 0..doc.file.brushes.len() {
        let Some((min, max)) = doc.bounds(i) else {
            continue;
        };
        let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
        let mut hit = true;
        for a in 0..3 {
            if dir[a].abs() < 1e-9 {
                if origin[a] < min[a] || origin[a] > max[a] {
                    hit = false;
                    break;
                }
                continue;
            }
            let (mut n, mut f) = ((min[a] - origin[a]) / dir[a], (max[a] - origin[a]) / dir[a]);
            if n > f {
                std::mem::swap(&mut n, &mut f);
            }
            t0 = t0.max(n);
            t1 = t1.min(f);
        }
        if hit && t0 <= t1 && best.is_none_or(|(t, _)| t0 < t) {
            best = Some((t0, i));
        }
    }
    best.map(|(_, i)| i)
}

fn plane(input: &ToolInput, g: [f32; 3]) -> [f32; 2] {
    match input.mode {
        quasar_editor::state::ViewMode::ThreeD => [g[0], g[2]],
        quasar_editor::state::ViewMode::TwoD => [g[0], g[1]],
    }
}

/// The box a drag would add.
fn drag_box(editor: &Editor, input: &ToolInput) -> Option<([f32; 3], [f32; 3])> {
    let (a, b) = (
        plane(input, (*input.ground.first()?)?),
        plane(input, (*input.ground.last()?)?),
    );
    let s = snap_of(editor);
    let (x0, x1) = (snap(a[0].min(b[0]), s), snap(a[0].max(b[0]), s));
    let (z0, z1) = (snap(a[1].min(b[1]), s), snap(a[1].max(b[1]), s));
    if x1 - x0 < s * 0.5 || z1 - z0 < s * 0.5 {
        return None;
    }
    let h = height_of(editor);
    Some(match input.mode {
        quasar_editor::state::ViewMode::ThreeD => ([x0, 0.0, z0], [x1, h, z1]),
        quasar_editor::state::ViewMode::TwoD => ([x0, z0, 0.0], [x1, z1, h]),
    })
}

fn gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let doc = active(editor)?;
    let (o, d) = *input.rays.first()?;
    let hit = pick(doc, o, d);
    if input.control && !input.dragged {
        return Some(ActionRequest::new("brush.delete", json!({"index": hit?})));
    }
    if input.shift && input.dragged {
        let index = hit?;
        let (a, b) = ((*input.ground.first()?)?, (*input.ground.last()?)?);
        let s = snap_of(editor);
        let offset = [
            snap(b[0] - a[0], s),
            snap(b[1] - a[1], s),
            snap(b[2] - a[2], s),
        ];
        return Some(ActionRequest::new(
            "brush.move",
            json!({"index": index, "offset": offset}),
        ));
    }
    if !input.dragged {
        return Some(ActionRequest::new(
            "tool.set",
            json!({"tool": TOOL, "settings": {"selected": hit}}),
        ));
    }
    let (min, max) = drag_box(editor, input)?;
    Some(ActionRequest::new(
        "brush.add",
        json!({"min": min, "max": max}),
    ))
}

fn paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let Some(doc) = active(editor) else {
        return out;
    };
    let selected = setting(editor, TOOL, "selected").and_then(Value::as_u64);
    for (i, brush) in doc.file.brushes.iter().enumerate() {
        if let Some((min, max)) = doc.bounds(i) {
            let color = if selected == Some(i as u64) {
                HOT
            } else if brush.contents == crate::brush::contents::SOLID {
                [150, 165, 190, 255]
            } else {
                color_of(&brush.contents.to_string())
            };
            wire_box(view, min, max, color, &mut out);
        }
    }
    for prop in &doc.file.props {
        let b = prop.world_bounds();
        wire_box(
            view,
            b.min.to_array(),
            b.max.to_array(),
            [110, 200, 120, 255],
            &mut out,
        );
    }
    for portal in &doc.file.portals {
        let points: Vec<[f32; 2]> = portal
            .points
            .iter()
            .chain(portal.points.first())
            .filter_map(|p| view.project(p.to_array()))
            .collect();
        if points.len() > 2 {
            out.push(ViewPaint::Polyline {
                points,
                width: 1.5,
                color: [230, 120, 220, 255],
            });
        }
    }
    if let Some(input) = input
        && input.dragged
        && !input.shift
        && let Some((min, max)) = drag_box(editor, input)
    {
        wire_box(view, min, max, HOT, &mut out);
    }
    out
}

fn brush_index(editor: &Editor, args: &Value) -> Result<usize, String> {
    args.get("index")
        .and_then(Value::as_u64)
        .map(|i| i as usize)
        .or_else(|| {
            setting(editor, TOOL, "selected")
                .and_then(Value::as_u64)
                .map(|i| i as usize)
        })
        .ok_or_else(|| "'index' is required".into())
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a BrushMapDoc, String> {
    let doc = match doc_path(args) {
        Some(p) => editor
            .documents()
            .get_as::<BrushMapDoc>(&quasar_editor::docs::clean_path(p)?),
        None => active(editor),
    };
    doc.ok_or_else(|| "open a brush map first (doc.open)".into())
}

fn set_box(
    editor: &mut Editor,
    args: &Value,
    index: usize,
    min: [f32; 3],
    max: [f32; 3],
) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let mut brush = doc
        .file
        .brushes
        .get(index)
        .cloned()
        .ok_or(format!("no brush {index}"))?;
    if !matches!(brush.shape, Shape::Box { .. }) {
        return Err(format!("brush {index} is not a box"));
    }
    brush.shape = Shape::Box {
        min: min.into(),
        max: max.into(),
    };
    let value = serde_json::to_value(brush).map_err(|e| e.to_string())?;
    editor.edit_document(
        doc_path(args),
        &json!({"list": "brushes", "index": index, "set": value}),
    )
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct BrushPlugin;

impl EditorPlugin for BrushPlugin {
    fn name(&self) -> &str {
        "brush"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_document(DocumentKind::new(KIND, SUFFIX, |_, bytes| {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(BrushMapDoc::parse(text)?) as Box<dyn Document>)
        }))?;
        let v3 =
            json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let path = json!({"type": "string"});
        editor.register_action(
            ActionInfo::new(
                "brush.add",
                "Adds a box brush from min to max (contents: 1 solid by default); undoable.",
                json!({"type": "object", "properties": {"path": path, "min": v3, "max": v3, "contents": {"type": "integer"}}, "required": ["min", "max"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let (min, max) = (vec3_arg(args, "min")?, vec3_arg(args, "max")?);
                let contents = args.get("contents").and_then(Value::as_u64).unwrap_or(crate::brush::contents::SOLID as u64);
                let index = doc_for(editor, args)?.file.brushes.len();
                let brush = json!({"shape": {"box": {"min": min, "max": max}}, "contents": contents});
                editor.edit_document(doc_path(args), &json!({"list": "brushes", "index": index, "insert": brush}))?;
                Ok(json!({"index": index}))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "brush.move",
                "Moves a box brush (index, or the selected one) by offset; undoable.",
                json!({"type": "object", "properties": {"path": path, "index": {"type": "integer"}, "offset": v3}, "required": ["offset"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let index = brush_index(editor, args)?;
                let o = vec3_arg(args, "offset")?;
                let doc = doc_for(editor, args)?;
                if index >= doc.file.brushes.len() {
                    return Err(format!("no brush {index}"));
                }
                let (min, max) = doc.bounds(index).ok_or(format!("brush {index} is not a box"))?;
                let add = |p: [f32; 3]| [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                set_box(editor, args, index, add(min), add(max))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "brush.resize",
                "Sets a box brush's corners (index, or the selected one); undoable.",
                json!({"type": "object", "properties": {"path": path, "index": {"type": "integer"}, "min": v3, "max": v3}, "required": ["min", "max"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let index = brush_index(editor, args)?;
                set_box(editor, args, index, vec3_arg(args, "min")?, vec3_arg(args, "max")?)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "brush.delete",
                "Deletes a brush (index, or the selected one); undoable.",
                json!({"type": "object", "properties": {"path": path, "index": {"type": "integer"}}, "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let index = brush_index(editor, args)?;
                let r = editor.edit_document(doc_path(args), &json!({"list": "brushes", "index": index, "remove": true}))?;
                if setting(editor, TOOL, "selected").and_then(Value::as_u64) == Some(index as u64)
                    && let Some(Value::Object(m)) = editor.state_mut().tools.get_mut(TOOL)
                {
                    m.remove("selected");
                }
                Ok(r)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "brush.set",
                "Replaces one entry of a brush map's brushes, cells, portals or props with a value in the map file's JSON form; undoable.",
                json!({"type": "object", "properties": {"path": path, "list": {"enum": LISTS}, "index": {"type": "integer"}, "value": {}}, "required": ["list", "index", "value"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let op = json!({"list": args.get("list"), "index": args.get("index"), "set": args.get("value")});
                editor.edit_document(doc_path(args), &op)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "brush.insert",
                "Inserts an entry into a brush map's brushes, cells, portals or props (at index, default the end), in the map file's JSON form; undoable.",
                json!({"type": "object", "properties": {"path": path, "list": {"enum": LISTS}, "index": {"type": "integer"}, "value": {}}, "required": ["list", "value"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let list = args.get("list").and_then(Value::as_str).ok_or("'list' is required")?;
                let doc = doc_for(editor, args)?;
                let len = match list {
                    "brushes" => doc.file.brushes.len(),
                    "cells" => doc.file.cells.len(),
                    "portals" => doc.file.portals.len(),
                    "props" => doc.file.props.len(),
                    _ => return Err(format!("'list' is one of {LISTS:?}")),
                };
                let index = args.get("index").and_then(Value::as_u64).map_or(len, |i| i as usize);
                let op = json!({"list": list, "index": index, "insert": args.get("value")});
                editor.edit_document(doc_path(args), &op)?;
                Ok(json!({"index": index}))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "brush.create",
                "Creates an empty brush map file (format 1) and opens it as the active document.",
                json!({"type": "object", "properties": {"path": path, "name": {"type": "string"}}, "required": ["path"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let path = quasar_editor::docs::clean_path(doc_path(args).ok_or("'path' is required")?)?;
                let file = editor.assets_root().join(&path);
                if file.exists() {
                    return Err(format!("'{path}' exists"));
                }
                let name = args.get("name").and_then(Value::as_str).unwrap_or_else(|| {
                    let stem = path.rsplit('/').next().unwrap_or("");
                    stem.split('.').next().unwrap_or(stem)
                });
                let map = MapFile {
                    format: 1,
                    name: name.to_owned(),
                    ..MapFile::default()
                };
                let mut text = serde_json::to_string_pretty(&map).map_err(|e| e.to_string())?;
                text.push('\n');
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&file, text).map_err(|e| e.to_string())?;
                editor.perform(ActionRequest::new("doc.open", json!({"path": path, "kind": KIND})))
            },
        )?;
        editor.add_tool(ViewportTool::new(TOOL, "Brush", gesture).with_paint(paint));
        editor.add_panel(Panel::new("Brushes", |editor| {
            let mut items = vec![PanelItem::heading("Brush map")];
            let Some((path, doc)) = editor.active_as::<BrushMapDoc>() else {
                items.push(PanelItem::text("Open a map: doc.open with"));
                items.push(PanelItem::text("kind \"brush-map\" (or a .brush.json)."));
                return items;
            };
            let f = &doc.file;
            items.push(PanelItem::text(path.to_owned()));
            items.push(PanelItem::text(format!(
                "{} brushes, {} cells, {} portals, {} props",
                f.brushes.len(),
                f.cells.len(),
                f.portals.len(),
                f.props.len()
            )));
            let selected = setting(editor, TOOL, "selected")
                .and_then(Value::as_u64)
                .map(|i| i as usize);
            match selected.and_then(|i| doc.bounds(i).map(|b| (i, b))) {
                Some((i, (min, max))) => {
                    items.push(PanelItem::text(format!("brush {i}: {min:?} to {max:?}")));
                    let up = [max[0], max[1] + 0.5, max[2]];
                    let down = [max[0], (max[1] - 0.5).max(min[1] + 0.25), max[2]];
                    items.push(PanelItem::Row(vec![
                        PanelItem::button(
                            "Taller",
                            ActionRequest::new(
                                "brush.resize",
                                json!({"index": i, "min": min, "max": up}),
                            ),
                        ),
                        PanelItem::button(
                            "Shorter",
                            ActionRequest::new(
                                "brush.resize",
                                json!({"index": i, "min": min, "max": down}),
                            ),
                        ),
                        PanelItem::button(
                            "Delete",
                            ActionRequest::new("brush.delete", json!({"index": i})),
                        ),
                    ]));
                }
                None => items.push(PanelItem::text("Click a brush to select it.")),
            }
            let h = height_of(editor);
            items.push(PanelItem::text("New brush height"));
            items.push(PanelItem::Row(
                [1.0f32, 3.0, 6.0]
                    .iter()
                    .map(|&v| {
                        PanelItem::toggle(
                            format!("{v}"),
                            (h - v).abs() < 1e-3,
                            ActionRequest::new(
                                "tool.set",
                                json!({"tool": TOOL, "settings": {"height": v}}),
                            ),
                        )
                    })
                    .collect(),
            ));
            items.push(PanelItem::toggle(
                "Use the brush tool",
                editor.state().tool.as_deref() == Some(TOOL),
                ActionRequest::new("tool.select", json!({"tool": TOOL})),
            ));
            items.push(PanelItem::text("Drag adds a box, Shift+drag moves,"));
            items.push(PanelItem::text("Ctrl+click deletes."));
            items
        }));
        Ok(())
    }
}
