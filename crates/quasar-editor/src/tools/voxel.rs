//! Voxel structure editing (feature `voxel`): place, remove and box fill on
//! `quasar-voxel-world` structures (`.structure.json`).
//!
//! Actions (all undoable, on the active document unless `path` is given):
//! `voxel.create {path, name?}`, `voxel.place {cells, block?}`,
//! `voxel.remove {cells}`, `voxel.fill {from, to, block?, air?}`. The block
//! defaults to the tool's `block` setting
//! (`tool.set {"tool": "voxel.place", "settings": {"block": "stone"}}`).
//!
//! The `voxel.place` tool: click places a block against the face under
//! the pointer (or on the ground), Shift+click removes the block under the
//! pointer, a drag fills the box between the first and last cell, and
//! Ctrl+drag clears it. One cell is one world unit, origin at the
//! structure's origin.
use super::{cell_arg, color_of, doc_path, setting, wire_box};
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
use crate::state::ViewMode;
use crate::view::{HOT, ViewPaint};
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_voxel_world::structure::{Cell, Structure};
use serde_json::{Value, json};
use std::any::Any;

pub const KIND: &str = "voxel-structure";
pub const SUFFIX: &str = ".structure.json";
pub const TOOL: &str = "voxel.place";
/// An open structure file.
#[derive(Clone, Debug)]
pub struct StructureDoc {
    pub structure: Structure,
    /// The surface cells (at least one open face) and their colours, kept
    /// up to date by each edit: a MattMC-sized region has tens of
    /// thousands, too many to find again after every click.
    surface: std::collections::BTreeMap<Cell, [u8; 4]>,
}

impl PartialEq for StructureDoc {
    fn eq(&self, other: &Self) -> bool {
        self.structure == other.structure
    }
}

const SIDES: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

impl StructureDoc {
    pub fn new(structure: Structure) -> Self {
        let mut doc = Self {
            structure,
            surface: Default::default(),
        };
        let cells: Vec<Cell> = doc.structure.cells().map(|(c, _)| c).collect();
        for c in cells {
            doc.refresh(c);
        }
        doc
    }

    /// Re-checks whether `c` is a surface cell.
    fn refresh(&mut self, c: Cell) {
        let s = &self.structure;
        let shown = s.get(c).filter(|_| {
            SIDES
                .iter()
                .any(|d| s.get([c[0] + d[0], c[1] + d[1], c[2] + d[2]]).is_none())
        });
        match shown {
            Some(block) => {
                self.surface.insert(c, color_of(block));
            }
            None => {
                self.surface.remove(&c);
            }
        }
    }

    /// Cells with at least one open face, in position order, with the
    /// colour the tool draws them in.
    pub fn surface(&self) -> impl Iterator<Item = (Cell, [u8; 4])> + '_ {
        self.surface.iter().map(|(c, color)| (*c, *color))
    }
}

fn block_of(v: &Value) -> Result<Option<String>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if !s.is_empty() => Ok(Some(s.clone())),
        _ => Err("a block is a name or null (air)".into()),
    }
}

impl Document for StructureDoc {
    /// `{"cells": [[x, y, z, block or null], ...]}` or
    /// `{"fill": {"from": [x,y,z], "to": [x,y,z], "block": name or null}}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        // Edits apply in place (a copy of a large structure per click would
        // cost milliseconds); a refused cell rolls back the ones before it.
        let s = &mut self.structure;
        let mut undo: Vec<(Cell, Option<String>)> = Vec::new();
        let result = (|| -> Result<(), String> {
            if let Some(cells) = op.get("cells").and_then(Value::as_array) {
                for c in cells {
                    let a = c
                        .as_array()
                        .filter(|a| a.len() == 4)
                        .ok_or("cells are [x, y, z, block]")?;
                    let mut cell = [0; 3];
                    for (i, v) in a[..3].iter().enumerate() {
                        cell[i] = v
                            .as_i64()
                            .and_then(|v| i32::try_from(v).ok())
                            .ok_or("cell coordinates are integers")?;
                    }
                    let block = block_of(&a[3])?;
                    let old = s.set(cell, block.as_deref())?;
                    undo.push((cell, old));
                }
                Ok(())
            } else if let Some(fill) = op.get("fill") {
                let from = cell_arg(fill, "from")?;
                let to = cell_arg(fill, "to")?;
                let block = block_of(fill.get("block").unwrap_or(&Value::Null))?;
                undo.extend(s.fill(from, to, block.as_deref())?);
                Ok(())
            } else {
                Err("a structure op has 'cells' or 'fill'".into())
            }
        })();
        if let Err(e) = result {
            for (cell, old) in undo.into_iter().rev() {
                s.set(cell, old.as_deref())
                    .expect("restoring a previous block");
            }
            return Err(e);
        }
        for (c, _) in &undo {
            self.refresh(*c);
            for d in SIDES {
                self.refresh([c[0] + d[0], c[1] + d[1], c[2] + d[2]]);
            }
        }
        let undo: Vec<Value> = undo
            .into_iter()
            .rev()
            .map(|(c, old)| json!([c[0], c[1], c[2], old]))
            .collect();
        Ok(json!({"cells": undo}))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.structure.to_json().into_bytes())
    }

    fn summary(&self) -> Value {
        json!({"name": self.structure.name, "cells": self.structure.len(),
               "bounds": self.structure.bounds(), "palette": self.structure.palette()})
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// See the module docs. `blocks` are the block names the panel offers
/// (the open structure's palette is always offered too).
#[derive(Clone, Debug, Default)]
pub struct VoxelPlugin {
    pub blocks: Vec<String>,
}

impl VoxelPlugin {
    pub fn with_blocks<S: Into<String>>(blocks: impl IntoIterator<Item = S>) -> Self {
        Self {
            blocks: blocks.into_iter().map(Into::into).collect(),
        }
    }
}

fn current_block(editor: &Editor, args: &Value, blocks: &[String]) -> Result<String, String> {
    if let Some(b) = args.get("block").and_then(Value::as_str) {
        return Ok(b.to_owned());
    }
    if let Some(b) = setting(editor, TOOL, "block").and_then(Value::as_str) {
        return Ok(b.to_owned());
    }
    blocks
        .first()
        .cloned()
        .ok_or_else(|| "no block: pass 'block' or tool.set one".into())
}

fn cells_arg(args: &Value) -> Result<Vec<Cell>, String> {
    if let Some(c) = args.get("cell") {
        return Ok(vec![
            serde_json::from_value(c.clone()).map_err(|_| "'cell' must be [x, y, z]")?,
        ]);
    }
    serde_json::from_value(args.get("cells").cloned().unwrap_or(Value::Null))
        .map_err(|_| "'cells' must be a list of [x, y, z]".into())
}

/// The structure the tool edits.
fn active(editor: &Editor) -> Option<&Structure> {
    editor
        .active_as::<StructureDoc>()
        .map(|(_, d)| &d.structure)
}

/// The first solid cell along a ray and the cell before it.
pub fn raycast(s: &Structure, origin: [f32; 3], dir: [f32; 3], max: f32) -> Option<(Cell, Cell)> {
    let mut cell = [0i32; 3];
    let mut step = [0i32; 3];
    let mut t_max = [f32::INFINITY; 3];
    let mut t_delta = [f32::INFINITY; 3];
    for i in 0..3 {
        cell[i] = origin[i].floor() as i32;
        if dir[i] > 0.0 {
            step[i] = 1;
            t_max[i] = ((cell[i] + 1) as f32 - origin[i]) / dir[i];
            t_delta[i] = 1.0 / dir[i];
        } else if dir[i] < 0.0 {
            step[i] = -1;
            t_max[i] = (cell[i] as f32 - origin[i]) / dir[i];
            t_delta[i] = -1.0 / dir[i];
        }
    }
    let mut prev = cell;
    for _ in 0..16384 {
        if s.get(cell).is_some() {
            return Some((cell, prev));
        }
        let axis = if t_max[0] <= t_max[1] && t_max[0] <= t_max[2] {
            0
        } else if t_max[1] <= t_max[2] {
            1
        } else {
            2
        };
        if t_max[axis] > max {
            return None;
        }
        prev = cell;
        cell[axis] += step[axis];
        t_max[axis] += t_delta[axis];
    }
    None
}

/// What a pointer ray points at: the solid cell (if any) and the empty
/// cell a new block would go into.
fn target(
    s: Option<&Structure>,
    mode: ViewMode,
    ray: ([f32; 3], [f32; 3]),
    ground: Option<[f32; 3]>,
) -> Option<(Option<Cell>, Cell)> {
    if let Some(s) = s
        && let Some((hit, before)) = raycast(s, ray.0, ray.1, 4096.0)
    {
        return Some((Some(hit), before));
    }
    let g = ground?;
    let cell = match mode {
        ViewMode::ThreeD => [g[0].floor() as i32, 0, g[2].floor() as i32],
        ViewMode::TwoD => [g[0].floor() as i32, g[1].floor() as i32, 0],
    };
    Some((None, cell))
}

fn gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let s = active(editor);
    let first = target(s, input.mode, *input.rays.first()?, *input.ground.first()?)?;
    if !input.dragged {
        return if input.shift {
            let hit = first.0?;
            Some(ActionRequest::new("voxel.remove", json!({"cells": [hit]})))
        } else {
            Some(ActionRequest::new(
                "voxel.place",
                json!({"cells": [first.1]}),
            ))
        };
    }
    let last = target(s, input.mode, *input.rays.last()?, *input.ground.last()?)?;
    if input.control {
        let (a, b) = (first.0.unwrap_or(first.1), last.0.unwrap_or(last.1));
        Some(ActionRequest::new(
            "voxel.fill",
            json!({"from": a, "to": b, "air": true}),
        ))
    } else {
        Some(ActionRequest::new(
            "voxel.fill",
            json!({"from": first.1, "to": last.1}),
        ))
    }
}

fn cell_box(c: Cell) -> ([f32; 3], [f32; 3]) {
    let min = [c[0] as f32, c[1] as f32, c[2] as f32];
    (min, [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0])
}

fn paint(
    editor: &Editor,
    view: &crate::view::ViewCamera,
    input: Option<&ToolInput>,
) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let doc = editor.active_as::<StructureDoc>().map(|(_, d)| d);
    let s = doc.map(|d| &d.structure);
    if let Some(doc) = doc {
        out.reserve(doc.surface.len() + 12);
        for (c, color) in doc.surface() {
            let (min, max) = cell_box(c);
            out.push(ViewPaint::Solid { min, max, color });
        }
    }
    if let Some(input) = input
        && let (Some(r0), Some(g0)) = (input.rays.first(), input.ground.first())
        && let Some(first) = target(s, input.mode, *r0, *g0)
    {
        let last = match (input.rays.last(), input.ground.last()) {
            (Some(r), Some(g)) => target(s, input.mode, *r, *g).unwrap_or(first),
            _ => first,
        };
        let (a, b) = if input.dragged {
            (first.1, last.1)
        } else {
            (first.1, first.1)
        };
        let min = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
        let max = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
        let (lo, _) = cell_box(min);
        let (_, hi) = cell_box(max);
        wire_box(view, lo, hi, HOT, &mut out);
    }
    out
}

impl EditorPlugin for VoxelPlugin {
    fn name(&self) -> &str {
        "voxel"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_document(DocumentKind::new(KIND, SUFFIX, |_, bytes| {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(StructureDoc::new(Structure::from_json(text)?)) as Box<dyn Document>)
        }))?;
        let cells_schema = json!({"type": "array", "items": {"type": "array", "items": {"type": "integer"}, "minItems": 3, "maxItems": 3}});
        let cell_schema =
            json!({"type": "array", "items": {"type": "integer"}, "minItems": 3, "maxItems": 3});
        editor.register_action(
            ActionInfo::new(
                "voxel.create",
                "Creates an empty voxel structure file (path ends in .structure.json) and opens it as the active document.",
                json!({"type": "object", "properties": {"path": {"type": "string"}, "name": {"type": "string"}}, "required": ["path"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let path = crate::docs::clean_path(doc_path(args).ok_or("'path' is required")?)?;
                if !path.ends_with(SUFFIX) {
                    return Err(format!("a structure file name ends in {SUFFIX}"));
                }
                let file = editor.assets_root().join(&path);
                if file.exists() {
                    return Err(format!("'{path}' exists"));
                }
                let name = args.get("name").and_then(Value::as_str).unwrap_or_else(|| {
                    path.rsplit('/').next().unwrap_or("").trim_end_matches(SUFFIX)
                });
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&file, Structure::new(name).to_json()).map_err(|e| e.to_string())?;
                editor.perform(ActionRequest::new("doc.open", json!({"path": path})))
            },
        )?;
        let blocks = self.blocks.clone();
        editor.register_action(
            ActionInfo::new(
                "voxel.place",
                "Sets cells (or one cell) of a voxel structure to a block (default: the voxel.place tool's block); undoable.",
                json!({"type": "object", "properties": {"path": {"type": "string"}, "cells": cells_schema, "cell": cell_schema, "block": {"type": "string"}}, "additionalProperties": false}),
                false,
            ),
            move |editor, args| {
                let block = current_block(editor, args, &blocks)?;
                let cells: Vec<Value> = cells_arg(args)?
                    .into_iter()
                    .map(|c| json!([c[0], c[1], c[2], block]))
                    .collect();
                editor.edit_document(doc_path(args), &json!({"cells": cells}))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "voxel.remove",
                "Clears cells (or one cell) of a voxel structure to air; undoable.",
                json!({"type": "object", "properties": {"path": {"type": "string"}, "cells": cells_schema, "cell": cell_schema}, "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let cells: Vec<Value> = cells_arg(args)?
                    .into_iter()
                    .map(|c| json!([c[0], c[1], c[2], null]))
                    .collect();
                editor.edit_document(doc_path(args), &json!({"cells": cells}))
            },
        )?;
        let blocks = self.blocks.clone();
        editor.register_action(
            ActionInfo::new(
                "voxel.fill",
                "Fills the box between two cells (inclusive) with a block, or with air when air is true; undoable.",
                json!({"type": "object", "properties": {"path": {"type": "string"}, "from": cell_schema, "to": cell_schema, "block": {"type": "string"}, "air": {"type": "boolean"}}, "required": ["from", "to"], "additionalProperties": false}),
                false,
            ),
            move |editor, args| {
                let block = if args.get("air").and_then(Value::as_bool) == Some(true) {
                    Value::Null
                } else {
                    Value::String(current_block(editor, args, &blocks)?)
                };
                let op = json!({"fill": {"from": cell_arg(args, "from")?, "to": cell_arg(args, "to")?, "block": block}});
                editor.edit_document(doc_path(args), &op)
            },
        )?;
        editor.add_tool(ViewportTool::new(TOOL, "Voxel", gesture).with_paint(paint));
        let offered = self.blocks.clone();
        editor.add_panel(Panel::new("Voxels", move |editor| {
            let mut items = vec![PanelItem::heading("Voxel structure")];
            let Some((path, doc)) = editor.active_as::<StructureDoc>() else {
                items.push(PanelItem::text("Open a .structure.json (doc.open) or"));
                items.push(PanelItem::text("make one with voxel.create."));
                return items;
            };
            let s = &doc.structure;
            items.push(PanelItem::text(format!("{path}  ({} cells)", s.len())));
            if let Some((lo, hi)) = s.bounds() {
                items.push(PanelItem::text(format!("bounds {lo:?} to {hi:?}")));
            }
            let mut names: Vec<String> = offered.clone();
            for b in s.palette() {
                if !names.iter().any(|n| n == b) {
                    names.push(b.to_owned());
                }
            }
            let current = current_block(editor, &Value::Null, &offered).ok();
            items.push(PanelItem::text("Block"));
            for chunk in names.chunks(3) {
                items.push(PanelItem::Row(
                    chunk
                        .iter()
                        .map(|n| {
                            PanelItem::toggle(
                                n.clone(),
                                current.as_deref() == Some(n.as_str()),
                                ActionRequest::new(
                                    "tool.set",
                                    json!({"tool": TOOL, "settings": {"block": n}}),
                                ),
                            )
                        })
                        .collect(),
                ));
            }
            items.push(PanelItem::toggle(
                "Use the voxel tool",
                editor.state().tool.as_deref() == Some(TOOL),
                ActionRequest::new("tool.select", json!({"tool": TOOL})),
            ));
            items.push(PanelItem::text("Click places, Shift+click removes,"));
            items.push(PanelItem::text("drag fills a box, Ctrl+drag clears one."));
            items
        }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_hit_the_first_block_and_report_the_cell_before_it() {
        let mut s = Structure::new("t");
        s.set([0, 0, 0], Some("stone")).unwrap();
        let (hit, before) = raycast(&s, [0.5, 5.5, 0.5], [0.0, -1.0, 0.0], 100.0).unwrap();
        assert_eq!((hit, before), ([0, 0, 0], [0, 1, 0]));
        assert!(raycast(&s, [3.5, 5.5, 0.5], [0.0, -1.0, 0.0], 100.0).is_none());
    }
}
