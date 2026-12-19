//! Tile map painting (feature `tilemap`): `quasar-tilemap` maps, saved as
//! Tiled JSON (`.tmj`) or Quasar's canonical format (`.tilemap.json`).
//!
//! Actions (undoable, on the active document unless `path` is given):
//! `tilemap.paint {cells: [[x, y], ...], gid?, layer?}`,
//! `tilemap.erase {cells, layer?}` and `tilemap.fill {from: [x, y], to: [x, y],
//! gid?, layer?}`. `gid` and `layer` default to the tool's settings
//! (`tool.set {"tool": "tilemap.paint", "settings": {"gid": 3, "layer": 1}}`),
//! then to tile 1 on the first tile layer.
//!
//! The `tilemap.paint` tool paints along a stroke, erases with Shift, and
//! fills the rectangle between the first and last cell with Ctrl. One tile
//! is one world unit; tile rows go down the screen in 2D (world -Y) and
//! along +Z in 3D.
use super::{cell_line, color_of, doc_path, setting, wire_rect};
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
use crate::state::ViewMode;
use crate::view::{HOT, ViewCamera, ViewPaint};
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_tilemap::{LayerContent, Map, TileEdit};
use serde_json::{Value, json};
use std::any::Any;

pub const KIND: &str = "tilemap";
pub const TOOL: &str = "tilemap.paint";
/// Cells one fill may set.
pub const MAX_FILL: i64 = 1 << 20;
const MAX_DRAWN: usize = 8000;

/// An open tile map.
#[derive(Clone, Debug, PartialEq)]
pub struct TileMapDoc {
    pub map: Map,
    /// Saved as Tiled JSON (the file was a `.tmj`/`.json` Tiled map).
    pub tiled: bool,
}

/// The raw GID of a cell (0 when empty or outside every chunk).
pub fn gid_at(map: &Map, layer: u32, x: i32, y: i32) -> u32 {
    let Some(LayerContent::Tiles { chunks }) = map.layer(layer).map(|l| &l.content) else {
        return 0;
    };
    for c in chunks {
        let (dx, dy) = (i64::from(x) - i64::from(c.x), i64::from(y) - i64::from(c.y));
        if dx >= 0 && dy >= 0 && dx < i64::from(c.width) && dy < i64::from(c.height) {
            return c
                .cells
                .get((dy * i64::from(c.width) + dx) as usize)
                .copied()
                .unwrap_or(0);
        }
    }
    0
}

impl Document for TileMapDoc {
    /// `{"cells": [[layer, x, y, gid], ...]}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let cells = op
            .get("cells")
            .and_then(Value::as_array)
            .ok_or("a tilemap op has 'cells'")?;
        let mut edits = Vec::with_capacity(cells.len());
        let mut undo = Vec::with_capacity(cells.len());
        for c in cells {
            let [layer, x, y, gid]: [i64; 4] =
                serde_json::from_value(c.clone()).map_err(|_| "cells are [layer, x, y, gid]")?;
            let (layer, gid) = (
                u32::try_from(layer).map_err(|_| "bad layer")?,
                u32::try_from(gid).map_err(|_| "bad gid")?,
            );
            let (x, y) = (
                i32::try_from(x).map_err(|_| "bad x")?,
                i32::try_from(y).map_err(|_| "bad y")?,
            );
            undo.push(json!([layer, x, y, gid_at(&self.map, layer, x, y)]));
            edits.push(TileEdit { layer, x, y, gid });
        }
        self.map.set_tiles(&edits).map_err(|e| e.to_string())?;
        undo.reverse();
        Ok(json!({"cells": undo}))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        if self.tiled {
            quasar_tilemap::to_tiled_json(&self.map).map_err(|e| e.to_string())
        } else {
            self.map.canonical_json().map_err(|e| e.to_string())
        }
    }

    fn summary(&self) -> Value {
        let layers: Vec<Value> = self
            .map
            .layers
            .iter()
            .map(|l| json!({"id": l.id, "name": l.name, "tiles": matches!(l.content, LayerContent::Tiles { .. })}))
            .collect();
        json!({"width": self.map.width, "height": self.map.height, "infinite": self.map.infinite, "layers": layers})
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn active(editor: &Editor) -> Option<&TileMapDoc> {
    editor.active_as::<TileMapDoc>().map(|(_, d)| d)
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a TileMapDoc, String> {
    match doc_path(args) {
        Some(p) => editor
            .documents()
            .get_as::<TileMapDoc>(&crate::docs::clean_path(p)?),
        None => active(editor),
    }
    .ok_or_else(|| "open a tile map first (doc.open)".into())
}

fn first_tile_layer(map: &Map) -> Option<u32> {
    map.layers
        .iter()
        .find(|l| matches!(l.content, LayerContent::Tiles { .. }))
        .map(|l| l.id)
}

fn layer_of(editor: &Editor, doc: &TileMapDoc, args: &Value) -> Result<u32, String> {
    args.get("layer")
        .or_else(|| setting(editor, TOOL, "layer"))
        .and_then(Value::as_u64)
        .map(|l| l as u32)
        .or_else(|| first_tile_layer(&doc.map))
        .ok_or_else(|| "the map has no tile layer".into())
}

fn gid_of(editor: &Editor, args: &Value) -> u32 {
    args.get("gid")
        .or_else(|| setting(editor, TOOL, "gid"))
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32
}

fn xy_list(args: &Value) -> Result<Vec<[i32; 2]>, String> {
    serde_json::from_value(args.get("cells").cloned().unwrap_or(Value::Null))
        .map_err(|_| "'cells' must be a list of [x, y]".into())
}

fn xy(args: &Value, key: &str) -> Result<[i32; 2], String> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|_| format!("'{key}' must be [x, y]"))
}

fn set_cells(
    editor: &mut Editor,
    args: &Value,
    cells: Vec<[i32; 2]>,
    gid: u32,
) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let layer = layer_of(editor, doc, args)?;
    let cells: Vec<Value> = cells
        .into_iter()
        .map(|[x, y]| json!([layer, x, y, gid]))
        .collect();
    let n = cells.len();
    editor.edit_document(doc_path(args), &json!({"cells": cells}))?;
    Ok(json!({"layer": layer, "cells": n}))
}

/// The tile under a ground point.
pub fn tile_of(mode: ViewMode, g: [f32; 3]) -> [i32; 2] {
    match mode {
        ViewMode::TwoD => [g[0].floor() as i32, (-g[1]).floor() as i32],
        ViewMode::ThreeD => [g[0].floor() as i32, g[2].floor() as i32],
    }
}

/// A tile's corners in the view's plane coordinates.
fn tile_rect(mode: ViewMode, t: [i32; 2], to: [i32; 2]) -> ([f32; 2], [f32; 2]) {
    let (x0, x1) = (t[0].min(to[0]) as f32, (t[0].max(to[0]) + 1) as f32);
    let (y0, y1) = (t[1].min(to[1]) as f32, (t[1].max(to[1]) + 1) as f32);
    match mode {
        ViewMode::TwoD => ([x0, -y0], [x1, -y1]),
        ViewMode::ThreeD => ([x0, y0], [x1, y1]),
    }
}

fn stroke(input: &ToolInput) -> Vec<[i32; 2]> {
    let tiles: Vec<[i32; 2]> = input
        .ground
        .iter()
        .flatten()
        .map(|g| tile_of(input.mode, *g))
        .collect();
    let mut out: Vec<[i32; 2]> = Vec::new();
    for (i, t) in tiles.iter().enumerate() {
        let seg = if i == 0 {
            vec![*t]
        } else {
            cell_line(tiles[i - 1], *t)
        };
        for c in seg {
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

fn gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    active(editor)?;
    if input.control && input.dragged {
        let a = tile_of(input.mode, (*input.ground.first()?)?);
        let b = tile_of(input.mode, (*input.ground.last()?)?);
        let gid = if input.shift {
            json!(0)
        } else {
            json!(gid_of(editor, &Value::Null))
        };
        return Some(ActionRequest::new(
            "tilemap.fill",
            json!({"from": a, "to": b, "gid": gid}),
        ));
    }
    let cells = stroke(input);
    if cells.is_empty() {
        return None;
    }
    let name = if input.shift {
        "tilemap.erase"
    } else {
        "tilemap.paint"
    };
    Some(ActionRequest::new(name, json!({"cells": cells})))
}

fn paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let Some(doc) = active(editor) else {
        return out;
    };
    let map = &doc.map;
    if !map.infinite && map.width > 0 && map.height > 0 {
        let (a, b) = tile_rect(
            view.mode,
            [0, 0],
            [map.width as i32 - 1, map.height as i32 - 1],
        );
        wire_rect(view, a, b, [200, 205, 215, 255], &mut out);
    }
    if let Ok(layer) = layer_of(editor, doc, &Value::Null)
        && let Some(LayerContent::Tiles { chunks }) = map.layer(layer).map(|l| &l.content)
    {
        let mut drawn = 0;
        'chunks: for c in chunks {
            for (i, &gid) in c.cells.iter().enumerate() {
                if gid == 0 {
                    continue;
                }
                if drawn >= MAX_DRAWN {
                    break 'chunks;
                }
                let t = [
                    c.x + (i as u32 % c.width) as i32,
                    c.y + (i as u32 / c.width) as i32,
                ];
                let (a, b) = tile_rect(view.mode, t, t);
                let inset = 0.08;
                let (a, b) = (
                    [
                        a[0] + inset,
                        a[1] + if b[1] > a[1] { inset } else { -inset },
                    ],
                    [
                        b[0] - inset,
                        b[1] + if b[1] > a[1] { -inset } else { inset },
                    ],
                );
                wire_rect(
                    view,
                    a,
                    b,
                    color_of(&(gid & 0x1fff_ffff).to_string()),
                    &mut out,
                );
                drawn += 1;
            }
        }
    }
    if let Some(input) = input {
        let cells = if input.control && input.dragged {
            match (
                input.ground.first().copied().flatten(),
                input.ground.last().copied().flatten(),
            ) {
                (Some(a), Some(b)) => {
                    let (a, b) =
                        tile_rect(view.mode, tile_of(input.mode, a), tile_of(input.mode, b));
                    wire_rect(view, a, b, HOT, &mut out);
                    Vec::new()
                }
                _ => Vec::new(),
            }
        } else {
            stroke(input)
        };
        for t in cells.into_iter().take(MAX_DRAWN) {
            let (a, b) = tile_rect(view.mode, t, t);
            wire_rect(view, a, b, HOT, &mut out);
        }
    }
    out
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct TilemapPlugin;

fn load(path: &std::path::Path, tiled: bool) -> Result<Box<dyn Document>, String> {
    let (map, _) = quasar_tilemap::load(path).map_err(|e| e.to_string())?;
    Ok(Box::new(TileMapDoc { map, tiled }))
}

impl EditorPlugin for TilemapPlugin {
    fn name(&self) -> &str {
        "tilemap"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_document(DocumentKind::new(KIND, ".tmj", |path, _| load(path, true)))?;
        editor.register_document(DocumentKind::new(
            "tilemap-quasar",
            ".tilemap.json",
            |path, _| load(path, false),
        ))?;
        let xy_s =
            json!({"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2});
        let cells_s = json!({"type": "array", "items": xy_s});
        let path = json!({"type": "string"});
        editor.register_action(
            ActionInfo::new(
                "tilemap.paint",
                "Sets tiles to a GID (default: the paint tool's gid) on a layer (default: the tool's layer); undoable.",
                json!({"type": "object", "properties": {"path": path, "cells": cells_s, "gid": {"type": "integer"}, "layer": {"type": "integer"}}, "required": ["cells"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let gid = gid_of(editor, args);
                set_cells(editor, args, xy_list(args)?, gid)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "tilemap.erase",
                "Clears tiles on a layer (default: the paint tool's layer); undoable.",
                json!({"type": "object", "properties": {"path": path, "cells": cells_s, "layer": {"type": "integer"}}, "required": ["cells"], "additionalProperties": false}),
                false,
            ),
            |editor, args| set_cells(editor, args, xy_list(args)?, 0),
        )?;
        editor.register_action(
            ActionInfo::new(
                "tilemap.fill",
                "Sets every tile in the rectangle between two tiles (inclusive) to a GID (0 clears); undoable.",
                json!({"type": "object", "properties": {"path": path, "from": xy_s, "to": xy_s, "gid": {"type": "integer"}, "layer": {"type": "integer"}}, "required": ["from", "to"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let (a, b) = (xy(args, "from")?, xy(args, "to")?);
                let (w, h) = ((a[0] - b[0]).abs() as i64 + 1, (a[1] - b[1]).abs() as i64 + 1);
                if w * h > MAX_FILL {
                    return Err(format!("fill of {} tiles is over {MAX_FILL}", w * h));
                }
                let mut cells = Vec::new();
                for y in a[1].min(b[1])..=a[1].max(b[1]) {
                    for x in a[0].min(b[0])..=a[0].max(b[0]) {
                        cells.push([x, y]);
                    }
                }
                let gid = gid_of(editor, args);
                set_cells(editor, args, cells, gid)
            },
        )?;
        editor.add_tool(ViewportTool::new(TOOL, "Tiles", gesture).with_paint(paint));
        editor.add_panel(Panel::new("Tiles", |editor| {
            let mut items = vec![PanelItem::heading("Tile map")];
            let Some((path, doc)) = editor.active_as::<TileMapDoc>() else {
                items.push(PanelItem::text("Open a .tmj or .tilemap.json (doc.open)."));
                return items;
            };
            let map = &doc.map;
            items.push(PanelItem::text(format!(
                "{path}  ({} x {})",
                map.width, map.height
            )));
            let layer = layer_of(editor, doc, &Value::Null).ok();
            items.push(PanelItem::text("Layer"));
            for l in &map.layers {
                if matches!(l.content, LayerContent::Tiles { .. }) {
                    items.push(PanelItem::toggle(
                        format!("{} ({})", l.name, l.id),
                        layer == Some(l.id),
                        ActionRequest::new(
                            "tool.set",
                            json!({"tool": TOOL, "settings": {"layer": l.id}}),
                        ),
                    ));
                }
            }
            let gid = gid_of(editor, &Value::Null);
            items.push(PanelItem::text(format!("Tile (GID {gid})")));
            if let Some(set) = map.tilesets.first() {
                let gids: Vec<u32> =
                    (set.first_gid..set.first_gid + set.tile_count.min(36)).collect();
                for chunk in gids.chunks(6) {
                    items.push(PanelItem::Row(
                        chunk
                            .iter()
                            .map(|&g| {
                                PanelItem::toggle(
                                    g.to_string(),
                                    g == gid,
                                    ActionRequest::new(
                                        "tool.set",
                                        json!({"tool": TOOL, "settings": {"gid": g}}),
                                    ),
                                )
                            })
                            .collect(),
                    ));
                }
            }
            items.push(PanelItem::toggle(
                "Use the tile brush",
                editor.state().tool.as_deref() == Some(TOOL),
                ActionRequest::new("tool.select", json!({"tool": TOOL})),
            ));
            items.push(PanelItem::text("Drag paints, Shift erases,"));
            items.push(PanelItem::text("Ctrl+drag fills a rectangle."));
            items
        }));
        Ok(())
    }
}
