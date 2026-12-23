//! Tile map editing (feature `tilemap`): `quasar-tilemap` maps, saved as
//! Tiled JSON (`.tmj`) or Quasar's canonical format (`.tilemap.json`).
//!
//! Every edit is an undoable action on the active document (or the one
//! `path` names), so the window, action scripts and agents edit maps the
//! same way:
//!
//! | Action | Does |
//! |---|---|
//! | `tilemap.paint {cells, gid?, layer?}` | sets tiles (the brush's stamp when it has one) |
//! | `tilemap.erase {cells, layer?}` | clears tiles |
//! | `tilemap.fill {from, to, gid?, layer?}` | sets a rectangle of tiles |
//! | `tilemap.flood {at, gid?, layer?}` | bucket fill: the connected area of one tile |
//! | `tilemap.pick {at, layer?}` | makes the tile under a cell the brush (not an edit) |
//! | `tilemap.select {from?, to?}` | selects a rectangle (no arguments clears it) |
//! | `tilemap.copy {}` / `tilemap.delete {}` | selection to brush stamp / clears the selection |
//! | `tilemap.layer {layer, visible?, opacity?, name?, offset?, parallax?, tint?}` | layer settings |
//! | `tilemap.layer.add {name, kind?, index?}` / `tilemap.layer.remove {layer}` / `tilemap.layer.move {layer, index}` | the layer list |
//! | `tilemap.object.add {layer, name, x, y, ...}` / `tilemap.object.set {layer, id, ...}` / `tilemap.object.remove {layer, id}` | objects (triggers, spawns...) |
//! | `tilemap.property {target, name, type?, value}` | custom properties of the map, a layer, a tile, a tileset or an object |
//! | `tilemap.new {path, image?, tile_width?, tile_height?, width?, height?}` | writes a new map |
//! | `tilemap.edit {node?}` | opens the map a node shows and takes up the brush |
//! | `tilemap.tileset.add {image, ...}` / `tilemap.tileset.remove {tileset}` | the pictures the tiles are from |
//! | `tilemap.info {at?, gid?}` | what is at a cell or what a tile is (read only) |
//!
//! `doc.edit` takes the document's two raw operations: `{"cells": [[layer,
//! x, y, gid], ...]}` and `{"set": [{"pointer", "value" | "insert" |
//! "remove"}, ...]}`, JSON Pointer edits of the canonical map that must
//! leave it valid.
//!
//! The brush lives in the tool's settings (`tool.set {"tool":
//! "tilemap.paint", "settings": {...}}`): `gid`, `layer`, `mode` (`paint`,
//! `erase`, `rect`, `flood`, `pick` or `select`), `flip_x`, `flip_y`,
//! `transpose`, `stamp` (`{"width", "height", "gids"}`), `selection`, and
//! the view toggles `collision` (tiles or layers whose
//! `collision_property` is true; default `solid`, `collides` or `collision`), `objects`, `animate`, `parallax` and `all_layers`.
//!
//! In paint mode a drag paints, Shift erases and Ctrl fills the rectangle
//! between the first and last cell. In 2D the brush paints where the node
//! with the map (its `TileMap`) has it, and the game's renderer shows it,
//! saved or not. A map no node shows is at the origin with tiles one unit
//! wide; tile rows go down the screen in 2D (world -Y) and along +Z in 3D,
//! and the 2D view draws the tileset images, every visible layer with its opacity, tint
//! and offset, animated tiles and, when `parallax` is on, each layer's
//! parallax scrolling against the camera.
use super::{cell_line, color_of, doc_path, setting, wire_rect};
use crate::EditCommand;
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool, preview_ms};
use crate::state::ViewMode;
use crate::view::{HOT, ImageFlip, Rgba, ViewCamera, ViewPaint};
use crate::xform::Xform;
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_tilemap::{
    AssetRoot, Autotile, FLIP_X, FLIP_Y, GID_MASK, LayerContent, MAX_CELLS, Map, Object, TRANSPOSE,
    TileEdit, Tileset,
};
use quasar_ui::property::PropertyValue;
use serde_json::{Map as JsonMap, Value, json};
use std::any::Any;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const KIND: &str = "tilemap";
pub const TOOL: &str = "tilemap.paint";
pub const PANEL: &str = "Tiles";
/// Cells one fill may set.
pub const MAX_FILL: i64 = 1 << 20;
/// Tiles the viewport draws at most (the visible part of the map).
const MAX_DRAWN: usize = 40_000;
/// Palette tiles per page.
pub const PALETTE_PAGE: u32 = 48;
/// Tile modes of the brush.
pub const MODES: [&str; 6] = ["paint", "erase", "rect", "flood", "pick", "select"];

const COLLISION: Rgba = [235, 70, 70, 70];
const OBJECT: Rgba = [90, 200, 255, 255];
const TRIGGER: Rgba = [255, 160, 60, 255];
const SELECTION: Rgba = [120, 200, 255, 60];

/// An open tile map.
#[derive(Clone, Debug, PartialEq)]
pub struct TileMapDoc {
    pub map: Map,
    /// Saved as Tiled JSON (the file was a `.tmj`/`.json` Tiled map).
    pub tiled: bool,
    /// Each tileset's image file, when it could be found.
    pub images: Vec<Option<PathBuf>>,
    /// Where tileset image paths start, and how far they may go.
    pub root: AssetRoot,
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

/// The cells a layer stores, as (min x, min y, max x, max y) inclusive.
fn stored_bounds(map: &Map, layer: u32) -> Option<[i32; 4]> {
    let Some(LayerContent::Tiles { chunks }) = map.layer(layer).map(|l| &l.content) else {
        return None;
    };
    let mut b: Option<[i32; 4]> = None;
    for c in chunks.iter().filter(|c| c.width > 0 && c.height > 0) {
        let r = [
            c.x,
            c.y,
            c.x + c.width as i32 - 1,
            c.y + c.height as i32 - 1,
        ];
        b = Some(match b {
            None => r,
            Some(o) => [
                o[0].min(r[0]),
                o[1].min(r[1]),
                o[2].max(r[2]),
                o[3].max(r[3]),
            ],
        });
    }
    b
}

/// Where the tileset images of `map` are on the disk.
fn tileset_images(map: &Map, root: &AssetRoot) -> Vec<Option<PathBuf>> {
    let sets = map.tilesets.iter();
    sets.map(|s| root.disk_path(&s.image)).collect()
}

/// Splits a JSON Pointer into its unescaped parts.
fn pointer_parts(pointer: &str) -> Result<Vec<String>, String> {
    if pointer.is_empty() {
        return Err("a pointer names the whole map; give a part of it".into());
    }
    let rest = pointer
        .strip_prefix('/')
        .ok_or_else(|| format!("'{pointer}' is not a JSON Pointer"))?;
    Ok(rest
        .split('/')
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect())
}

fn pointer_of(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| format!("/{}", p.replace('~', "~0").replace('/', "~1")))
        .collect()
}

fn parent_mut<'a>(root: &'a mut Value, parts: &[String]) -> Result<&'a mut Value, String> {
    let mut v = root;
    for p in &parts[..parts.len() - 1] {
        v = match v {
            Value::Object(o) => o.get_mut(p),
            Value::Array(a) => p.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
            _ => None,
        }
        .ok_or_else(|| format!("nothing at '{}'", pointer_of(&parts[..parts.len() - 1])))?;
    }
    Ok(v)
}

/// Applies one `set` entry to `root`; returns the entry that undoes it.
fn apply_set(root: &mut Value, entry: &Value) -> Result<Value, String> {
    let pointer = entry
        .get("pointer")
        .and_then(Value::as_str)
        .ok_or("each set entry has a 'pointer'")?;
    let parts = pointer_parts(pointer)?;
    let last = parts.last().expect("not empty").clone();
    let parent = parent_mut(root, &parts)?;
    if let Some(value) = entry.get("insert") {
        let Value::Array(a) = parent else {
            return Err(format!("'insert' needs an array at '{pointer}'"));
        };
        let i = if last == "-" {
            a.len()
        } else {
            last.parse::<usize>()
                .ok()
                .filter(|i| *i <= a.len())
                .ok_or_else(|| format!("bad index in '{pointer}'"))?
        };
        a.insert(i, value.clone());
        let mut at = parts.clone();
        *at.last_mut().expect("not empty") = i.to_string();
        return Ok(json!({"pointer": pointer_of(&at), "remove": true}));
    }
    if entry.get("remove").and_then(Value::as_bool) == Some(true) {
        return match parent {
            Value::Object(o) => {
                let old = o
                    .remove(&last)
                    .ok_or_else(|| format!("nothing at '{pointer}'"))?;
                Ok(json!({"pointer": pointer, "value": old}))
            }
            Value::Array(a) => {
                let i = last
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i < a.len())
                    .ok_or_else(|| format!("nothing at '{pointer}'"))?;
                let old = a.remove(i);
                Ok(json!({"pointer": pointer, "insert": old}))
            }
            _ => Err(format!("nothing at '{pointer}'")),
        };
    }
    let value = entry
        .get("value")
        .ok_or("a set entry has 'value', 'insert' or 'remove'")?
        .clone();
    match parent {
        Value::Object(o) => match o.insert(last, value) {
            Some(old) => Ok(json!({"pointer": pointer, "value": old})),
            None => Ok(json!({"pointer": pointer, "remove": true})),
        },
        Value::Array(a) => {
            let slot = last
                .parse::<usize>()
                .ok()
                .and_then(|i| a.get_mut(i))
                .ok_or_else(|| format!("nothing at '{pointer}'"))?;
            let old = std::mem::replace(slot, value);
            Ok(json!({"pointer": pointer, "value": old}))
        }
        _ => Err(format!("nothing at '{pointer}'")),
    }
}

impl TileMapDoc {
    /// A document for `map`, whose tileset images are relative to `root`.
    pub fn new(map: Map, tiled: bool, root: AssetRoot) -> Self {
        Self {
            images: tileset_images(&map, &root),
            map,
            tiled,
            root,
        }
    }

    fn apply_cells(&mut self, cells: &[Value]) -> Result<Value, String> {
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

    fn apply_set(&mut self, entries: &[Value]) -> Result<Value, String> {
        let mut value = serde_json::to_value(&self.map).map_err(|e| e.to_string())?;
        let mut undo = Vec::with_capacity(entries.len());
        for e in entries {
            undo.push(apply_set(&mut value, e)?);
        }
        let map: Map = serde_json::from_value(value).map_err(|e| e.to_string())?;
        map.validate().map_err(|e| e.to_string())?;
        let images = if map.tilesets != self.map.tilesets {
            tileset_images(&map, &self.root)
        } else {
            std::mem::take(&mut self.images)
        };
        self.map = map;
        self.images = images;
        undo.reverse();
        Ok(json!({"set": undo}))
    }
}

impl Document for TileMapDoc {
    /// `{"cells": [[layer, x, y, gid], ...]}` or `{"set": [entry, ...]}`
    /// (see the module docs).
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        if let Some(cells) = op.get("cells").and_then(Value::as_array) {
            return self.apply_cells(cells);
        }
        if let Some(entries) = op.get("set").and_then(Value::as_array) {
            return self.apply_set(entries);
        }
        Err("a tilemap op has 'cells' or 'set'".into())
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
            .map(|l| {
                json!({"id": l.id, "name": l.name, "visible": l.visible,
                       "kind": match l.content { LayerContent::Tiles { .. } => "tiles", LayerContent::Objects { .. } => "objects" }})
            })
            .collect();
        let tilesets: Vec<Value> = self
            .map
            .tilesets
            .iter()
            .map(|s| json!({"name": s.name, "first_gid": s.first_gid, "tiles": s.tile_count}))
            .collect();
        json!({"width": self.map.width, "height": self.map.height, "infinite": self.map.infinite,
               "tile_size": [self.map.tile_width, self.map.tile_height],
               "layers": layers, "tilesets": tilesets})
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

/// The tile layer with the most tiles, which is what most painting is for.
fn main_tile_layer(map: &Map) -> Option<u32> {
    let mut best: Option<(usize, u32)> = None;
    for layer in &map.layers {
        let LayerContent::Tiles { chunks } = &layer.content else {
            continue;
        };
        let cells = chunks.iter().flat_map(|c| &c.cells);
        let tiles = cells.filter(|gid| **gid != 0).count();
        if best.is_none_or(|(most, _)| tiles > most) {
            best = Some((tiles, layer.id));
        }
    }
    best.map(|(_, id)| id)
}

fn first_object_layer(map: &Map) -> Option<u32> {
    map.layers
        .iter()
        .find(|l| matches!(l.content, LayerContent::Objects { .. }))
        .map(|l| l.id)
}

/// The layer in `args`, or the brush's, or the first with tiles.
fn layer_of(editor: &Editor, doc: &TileMapDoc, args: &Value) -> Result<u32, String> {
    if let Some(layer) = number(args, "layer")? {
        layer_index(&doc.map, layer)?;
        return Ok(layer);
    }
    setting(editor, TOOL, "layer")
        .and_then(Value::as_u64)
        .and_then(|l| u32::try_from(l).ok())
        .filter(|l| doc.map.layer(*l).is_some())
        .or_else(|| first_tile_layer(&doc.map))
        .ok_or_else(|| "the map has no tile layer".into())
}

/// Whether a map has a tile there, or gets one when it is painted.
fn has_tile(map: &Map, [x, y]: [i32; 2]) -> bool {
    let in_size = |v: i32, size: u32| u32::try_from(v).is_ok_and(|v| v < size);
    map.infinite || (in_size(x, map.width) && in_size(y, map.height))
}

fn flag(editor: &Editor, key: &str) -> bool {
    setting(editor, TOOL, key).and_then(Value::as_bool) == Some(true)
}

/// A view toggle that is `default` until it is switched.
fn shown_or(editor: &Editor, key: &str, default: bool) -> bool {
    let set = setting(editor, TOOL, key).and_then(Value::as_bool);
    set.unwrap_or(default)
}

/// The brush's GID, with its flip flags.
fn gid_of(editor: &Editor, args: &Value) -> u32 {
    if let Some(g) = args.get("gid").and_then(Value::as_u64) {
        return g as u32;
    }
    let base = setting(editor, TOOL, "gid")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;
    let mut gid = base & GID_MASK;
    if flag(editor, "flip_x") {
        gid |= FLIP_X;
    }
    if flag(editor, "flip_y") {
        gid |= FLIP_Y;
    }
    if flag(editor, "transpose") {
        gid |= TRANSPOSE;
    }
    gid
}

fn mode_of(editor: &Editor) -> &str {
    setting(editor, TOOL, "mode")
        .and_then(Value::as_str)
        .filter(|m| MODES.contains(m))
        .unwrap_or("paint")
}

/// A multi-tile brush: `width` x `height` GIDs, row by row (0 leaves a
/// cell alone).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stamp {
    pub width: u32,
    pub height: u32,
    pub gids: Vec<u32>,
}

fn stamp_of(editor: &Editor) -> Option<Stamp> {
    let s: Stamp = serde_json::from_value(setting(editor, TOOL, "stamp")?.clone()).ok()?;
    (s.width > 0 && s.height > 0 && s.gids.len() == (s.width * s.height) as usize).then_some(s)
}

fn selection_of(editor: &Editor) -> Option<[i32; 4]> {
    serde_json::from_value(setting(editor, TOOL, "selection")?.clone()).ok()
}

fn xy_list(args: &Value) -> Result<Vec<[i32; 2]>, String> {
    serde_json::from_value(args.get("cells").cloned().unwrap_or(Value::Null))
        .map_err(|_| "'cells' must be a list of [x, y]".into())
}

fn xy(args: &Value, key: &str) -> Result<[i32; 2], String> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|_| format!("'{key}' must be [x, y]"))
}

fn rect_cells(a: [i32; 2], b: [i32; 2]) -> Result<Vec<[i32; 2]>, String> {
    let (w, h) = (
        (i64::from(a[0]) - i64::from(b[0])).abs() + 1,
        (i64::from(a[1]) - i64::from(b[1])).abs() + 1,
    );
    if w * h > MAX_FILL {
        return Err(format!("{} tiles is over {MAX_FILL}", w * h));
    }
    let mut cells = Vec::with_capacity((w * h) as usize);
    for y in a[1].min(b[1])..=a[1].max(b[1]) {
        for x in a[0].min(b[0])..=a[0].max(b[0]) {
            cells.push([x, y]);
        }
    }
    Ok(cells)
}

/// The rules by which the map's tiles pick their edges, if it has any.
fn rules_of(doc: &TileMapDoc) -> Result<Option<Autotile>, String> {
    if quasar_tilemap::property(&doc.map.properties, quasar_tilemap::RULES).is_none() {
        return Ok(None);
    }
    Autotile::of(&doc.map, &doc.root).map_err(|e| e.to_string())
}

/// The tile to paint with: of the terrain in `args`, or as [`gid_of`].
fn brush_gid(editor: &Editor, args: &Value) -> Result<u32, String> {
    if let Some(gid) = number(args, "gid")? {
        return Ok(gid);
    }
    let Some(name) = args.get("terrain").and_then(Value::as_str) else {
        return Ok(gid_of(editor, args));
    };
    let rules = rules_of(doc_for(editor, args)?)?;
    let rules = rules.ok_or("the map has no property 'autotile' that names its rules")?;
    rules.terrain(name).ok_or_else(|| {
        let all = rules.terrains().join(", ");
        format!("no terrain '{name}'; there are: {all}")
    })
}

/// Sets `(x, y, gid)` cells as one undoable edit.
fn set_gids(
    editor: &mut Editor,
    args: &Value,
    cells: Vec<(i32, i32, u32)>,
) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let layer = layer_of(editor, doc, args)?;
    let n = cells.len();
    if n == 0 {
        return Ok(json!({"layer": layer, "cells": 0}));
    }
    let edits = cells
        .into_iter()
        .map(|(x, y, gid)| TileEdit { layer, x, y, gid });
    let mut edits: Vec<TileEdit> = edits.collect();
    if let Some(rules) = rules_of(doc)? {
        edits = doc.map.joined(&rules, &edits);
    }
    let cells: Vec<Value> = edits
        .into_iter()
        .map(|e| json!([e.layer, e.x, e.y, e.gid]))
        .collect();
    editor.edit_document(doc_path(args), &json!({"cells": cells}))?;
    Ok(json!({"layer": layer, "cells": n}))
}

fn set_cells(
    editor: &mut Editor,
    args: &Value,
    cells: Vec<[i32; 2]>,
    gid: u32,
) -> Result<Value, String> {
    set_gids(
        editor,
        args,
        cells.into_iter().map(|[x, y]| (x, y, gid)).collect(),
    )
}

/// The cells a paint at `cells` sets: each cell, or what is in the map of
/// the stamp placed with its top-left corner there.
fn painted(
    editor: &Editor,
    args: &Value,
    cells: &[[i32; 2]],
) -> Result<Vec<(i32, i32, u32)>, String> {
    let stamp = if args.get("gid").is_none() && args.get("terrain").is_none() {
        stamp_of(editor)
    } else {
        None
    };
    let Some(stamp) = stamp else {
        let gid = brush_gid(editor, args)?;
        return Ok(cells.iter().map(|&[x, y]| (x, y, gid)).collect());
    };
    let map = &doc_for(editor, args)?.map;
    let mut out: Vec<(i32, i32, u32)> = Vec::new();
    let mut places: HashMap<(i32, i32), usize> = HashMap::new();
    for &[x, y] in cells {
        for (i, &g) in stamp.gids.iter().enumerate() {
            if g == 0 {
                continue;
            }
            let (dx, dy) = (
                (i as u32 % stamp.width) as i32,
                (i as u32 / stamp.width) as i32,
            );
            let (x, y) = (x.saturating_add(dx), y.saturating_add(dy));
            if !has_tile(map, [x, y]) {
                continue;
            }
            match places.entry((x, y)) {
                Entry::Occupied(at) => out[*at.get()].2 = g,
                Entry::Vacant(at) => {
                    at.insert(out.len());
                    out.push((x, y, g));
                }
            }
        }
    }
    Ok(out)
}

/// The connected cells (4-neighbour) holding the same GID (or terrain) as `at`, inside
/// the map (or, on an infinite map, the stored cells' bounds).
fn flood_cells(
    map: &Map,
    rules: Option<&Autotile>,
    layer: u32,
    at: [i32; 2],
) -> Result<Vec<[i32; 2]>, String> {
    let bounds = if map.infinite {
        stored_bounds(map, layer).unwrap_or([at[0], at[1], at[0], at[1]])
    } else {
        [0, 0, map.width as i32 - 1, map.height as i32 - 1]
    };
    let inside = |c: [i32; 2]| {
        c[0] >= bounds[0] && c[1] >= bounds[1] && c[0] <= bounds[2] && c[1] <= bounds[3]
    };
    if !inside(at) {
        return Err(format!("{at:?} is outside the map"));
    }
    let target = gid_at(map, layer, at[0], at[1]);
    let same = |gid| gid == target || rules.is_some_and(|r| r.alike(gid, target));
    let w = (bounds[2] - bounds[0] + 1) as usize;
    let h = (bounds[3] - bounds[1] + 1) as usize;
    if (w * h) as i64 > MAX_FILL * 4 {
        return Err("the area to search is too large".into());
    }
    let mut seen = vec![false; w * h];
    let index = |c: [i32; 2]| (c[1] - bounds[1]) as usize * w + (c[0] - bounds[0]) as usize;
    let mut stack = vec![at];
    seen[index(at)] = true;
    let mut out = Vec::new();
    while let Some(c) = stack.pop() {
        out.push(c);
        if out.len() as i64 > MAX_FILL {
            return Err(format!("the area is over {MAX_FILL} tiles"));
        }
        for d in [[1, 0], [-1, 0], [0, 1], [0, -1]] {
            let n = [c[0] + d[0], c[1] + d[1]];
            if inside(n) && !seen[index(n)] && same(gid_at(map, layer, n[0], n[1])) {
                seen[index(n)] = true;
                stack.push(n);
            }
        }
    }
    out.sort_by_key(|c| (c[1], c[0]));
    Ok(out)
}

/// What a tile is: its tileset, local ID, properties and animation.
fn tile_info(map: &Map, raw: u32) -> Value {
    match map.resolve(raw) {
        Ok(Some((set, local))) => {
            let ts = &map.tilesets[set];
            let info = ts.tiles.get(&local);
            json!({
                "gid": raw & GID_MASK,
                "flip_x": raw & FLIP_X != 0, "flip_y": raw & FLIP_Y != 0, "transpose": raw & TRANSPOSE != 0,
                "tileset": ts.name, "tileset_index": set, "local": local,
                "properties": info.map(|i| serde_json::to_value(&i.properties).unwrap_or_default()).unwrap_or(json!([])),
                "animation": info.map(|i| serde_json::to_value(&i.animation).unwrap_or_default()).unwrap_or(json!([])),
            })
        }
        Ok(None) => json!({"gid": 0}),
        Err(e) => json!({"gid": raw & GID_MASK, "error": e.to_string()}),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty() && s != "false" && s != "0",
        _ => false,
    }
}

/// Whether a tile collides: its tile (or layer) has a true `property`.
fn tile_collides(map: &Map, raw: u32, property: &str) -> bool {
    let Ok(Some((set, local))) = map.resolve(raw) else {
        return false;
    };
    map.tilesets[set]
        .tiles
        .get(&local)
        .is_some_and(|i| truthy(quasar_tilemap::property(&i.properties, property)))
}

/// The properties that mark a tile or layer as solid in the collision
/// overlay: the brush's `collision_property`, or the usual names.
fn collision_properties(editor: &Editor) -> Vec<String> {
    let set = setting(editor, TOOL, "collision_property").and_then(Value::as_str);
    match set.or(marking(editor)) {
        Some(p) => vec![p.to_owned()],
        None => ["solid", "collides", "collision"]
            .map(String::from)
            .to_vec(),
    }
}

fn is_trigger(o: &Object) -> bool {
    o.class.eq_ignore_ascii_case("trigger")
        || truthy(quasar_tilemap::property(&o.properties, "trigger"))
}

/// Where the map is in the 2D view: the place of the node that shows it, or
/// the origin with tiles of one unit. The 3D view has it on the ground.
#[derive(Clone, Debug)]
pub struct Place {
    /// The node that shows it.
    pub node: Option<String>,
    at: Xform,
    /// How wide and high a tile is there.
    tile: [f32; 2],
}

impl Place {
    /// Of the open map; the selected node counts first.
    pub fn of(editor: &Editor) -> Self {
        let nowhere = Self {
            node: None,
            at: Xform::IDENTITY,
            tile: [1.0, 1.0],
        };
        let Some((path, doc)) = editor.active_as::<TileMapDoc>() else {
            return nowhere;
        };
        let shows = |id: &&str| {
            let node = editor.scene().node(id);
            node.is_some_and(|n| map_of(n).is_some_and(|m| m == path))
        };
        let selected = editor.state().selection.iter().map(String::as_str);
        let all = editor.scene().nodes.iter().map(|n| n.id.as_str());
        let Some(id) = selected.chain(all).find(shows) else {
            return nowhere;
        };
        let size = editor.scene().node(id).and_then(|n| {
            let size = n.components.get("TileMap")?.get("tile_size")?.as_f64()?;
            Some(size as f32).filter(|s| *s > 0.0)
        });
        let size = size.unwrap_or(1.0);
        let shape = doc.map.tile_height as f32 / doc.map.tile_width.max(1) as f32;
        Self {
            node: Some(id.to_owned()),
            at: (crate::xform::world_transforms(editor.scene())
                .get(id)
                .copied())
            .unwrap_or(Xform::IDENTITY),
            tile: [size, size * shape],
        }
    }

    /// From tiles, with rows going up, to the world.
    fn out(&self, p: [f32; 2]) -> [f32; 2] {
        let p = [p[0] * self.tile[0], p[1] * self.tile[1], 0.0];
        let [x, y, _] = self.at.apply(p);
        [x, y]
    }

    fn back(&self, p: [f32; 3]) -> [f32; 2] {
        let [x, y, _] = self.at.inverse_point(p);
        [x / self.tile[0], y / self.tile[1]]
    }
}

/// The map a node shows.
fn map_of(node: &quasar_scene::Node) -> Option<String> {
    let map = node.components.get("TileMap")?.get("map")?.as_str()?;
    crate::docs::clean_path(map).ok()
}

/// The tile under a ground point.
pub fn tile_of(place: &Place, mode: ViewMode, g: [f32; 3]) -> [i32; 2] {
    match mode {
        ViewMode::TwoD => {
            let [x, y] = place.back(g);
            [x.floor() as i32, (-y).floor() as i32]
        }
        ViewMode::ThreeD => [g[0].floor() as i32, g[2].floor() as i32],
    }
}

/// A tile's corners in the view's plane coordinates.
fn tile_rect(place: &Place, mode: ViewMode, t: [i32; 2], to: [i32; 2]) -> ([f32; 2], [f32; 2]) {
    let (x0, x1) = (t[0].min(to[0]) as f32, (t[0].max(to[0]) + 1) as f32);
    let (y0, y1) = (t[1].min(to[1]) as f32, (t[1].max(to[1]) + 1) as f32);
    match mode {
        ViewMode::TwoD => (place.out([x0, -y0]), place.out([x1, -y1])),
        ViewMode::ThreeD => ([x0, y0], [x1, y1]),
    }
}

fn stroke(place: &Place, input: &ToolInput) -> Vec<[i32; 2]> {
    let tiles: Vec<[i32; 2]> = input
        .ground
        .iter()
        .flatten()
        .map(|g| tile_of(place, input.mode, *g))
        .collect();
    let mut out: Vec<[i32; 2]> = Vec::new();
    let mut seen = HashSet::new();
    for (i, t) in tiles.iter().enumerate() {
        let seg = if i == 0 {
            vec![*t]
        } else {
            cell_line(tiles[i - 1], *t)
        };
        for c in seg {
            if seen.insert(c) {
                out.push(c);
            }
        }
    }
    out
}

fn ends(place: &Place, input: &ToolInput) -> Option<([i32; 2], [i32; 2])> {
    let a = tile_of(place, input.mode, (*input.ground.first()?)?);
    let b = tile_of(place, input.mode, (*input.ground.last()?)?);
    Some((a, b))
}

fn gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let map = &active(editor)?.map;
    let place = Place::of(editor);
    let mode = match mode_of(editor) {
        "paint" if input.control && input.dragged => "rect",
        "paint" if input.shift => "erase",
        m => m,
    };
    match mode {
        "rect" => {
            let (mut a, mut b) = ends(&place, input)?;
            if !map.infinite {
                // What is in the map of it.
                for (i, size) in [map.width, map.height].into_iter().enumerate() {
                    let last = i32::try_from(size).unwrap_or(i32::MAX) - 1;
                    if a[i].max(b[i]) < 0 || a[i].min(b[i]) > last {
                        return None;
                    }
                    (a[i], b[i]) = (a[i].clamp(0, last), b[i].clamp(0, last));
                }
            }
            let mut args = json!({"from": a, "to": b});
            if input.shift {
                args["gid"] = json!(0);
            }
            Some(ActionRequest::new("tilemap.fill", args))
        }
        "flood" => {
            let (a, _) = ends(&place, input)?;
            let mut args = json!({"at": a});
            if input.shift {
                args["gid"] = json!(0);
            }
            Some(ActionRequest::new("tilemap.flood", args))
        }
        "pick" => {
            let (_, b) = ends(&place, input)?;
            Some(ActionRequest::new("tilemap.pick", json!({"at": b})))
        }
        "select" => {
            let (a, b) = ends(&place, input)?;
            if !input.dragged && selection_of(editor).is_some() {
                return Some(ActionRequest::new("tilemap.select", json!({})));
            }
            Some(ActionRequest::new(
                "tilemap.select",
                json!({"from": a, "to": b}),
            ))
        }
        m => {
            let mut cells = stroke(&place, input);
            if m == "erase" || stamp_of(editor).is_none() {
                cells.retain(|c| has_tile(map, *c));
            }
            if cells.is_empty() {
                return None;
            }
            let name = if m == "erase" {
                "tilemap.erase"
            } else {
                "tilemap.paint"
            };
            Some(ActionRequest::new(name, json!({"cells": cells})))
        }
    }
}

/// The source rectangle of a tile in its tileset image.
pub fn tile_source(set: &Tileset, local: u32) -> [f32; 4] {
    let columns = set.columns.max(1);
    let (col, row) = (local % columns, local / columns);
    [
        (set.margin + col * (set.tile_width + set.spacing)) as f32,
        (set.margin + row * (set.tile_height + set.spacing)) as f32,
        set.tile_width as f32,
        set.tile_height as f32,
    ]
}

/// The local tile an animated tile shows at `ms`.
fn animated(set: &Tileset, local: u32, ms: u64) -> u32 {
    let Some(info) = set.tiles.get(&local) else {
        return local;
    };
    let total: u64 = info
        .animation
        .iter()
        .map(|f| u64::from(f.duration_ms))
        .sum();
    if total == 0 {
        return local;
    }
    let mut t = ms % total;
    for f in &info.animation {
        if t < u64::from(f.duration_ms) {
            return f.tile_id;
        }
        t -= u64::from(f.duration_ms);
    }
    local
}

/// The shortest animation frame among a map's tiles, if any tile moves.
fn shortest_frame(map: &Map) -> Option<u32> {
    map.tilesets
        .iter()
        .flat_map(|s| s.tiles.values())
        .flat_map(|i| i.animation.iter().map(|f| f.duration_ms))
        .filter(|d| *d > 0)
        .min()
}

/// The visible part of the 2D view in tile coordinates (inclusive), for
/// a layer shifted by `shift` tiles.
fn visible_tiles(place: &Place, view: &ViewCamera, shift: [f32; 2]) -> Option<[i32; 4]> {
    let r = view.rect;
    let a = place.back(crate::view::ground_point(view, [r.x, r.y])?);
    let b = place.back(crate::view::ground_point(
        view,
        [r.x + r.width, r.y + r.height],
    )?);
    let (x0, x1) = (a[0].min(b[0]) - shift[0], a[0].max(b[0]) - shift[0]);
    let (y0, y1) = ((-a[1]).min(-b[1]) + shift[1], (-a[1]).max(-b[1]) + shift[1]);
    Some([
        x0.floor() as i32 - 1,
        y0.floor() as i32 - 1,
        x1.ceil() as i32 + 1,
        y1.ceil() as i32 + 1,
    ])
}

/// Where a layer is drawn, in tiles: its offset and, with the
/// parallax preview, its scroll against the camera.
fn layer_shift(
    place: &Place,
    map: &Map,
    layer: &quasar_tilemap::Layer,
    view: &ViewCamera,
    parallax: bool,
) -> [f32; 2] {
    let tw = map.tile_width.max(1) as f32;
    let th = map.tile_height.max(1) as f32;
    let mut s = [layer.offset[0] / tw, -layer.offset[1] / th];
    if parallax {
        s[0] += view.target[0] * (1.0 - layer.parallax[0]) / place.tile[0];
        s[1] += view.target[1] * (1.0 - layer.parallax[1]) / place.tile[1];
    }
    s
}

fn tint_of(layer: &quasar_tilemap::Layer) -> Rgba {
    let a = (f32::from(layer.tint[3]) * layer.opacity.clamp(0.0, 1.0)) as u8;
    [layer.tint[0], layer.tint[1], layer.tint[2], a]
}

/// Draws the visible tile layers with their tileset images (2D), and what
/// is solid. The game draws the tiles of a map that a node shows.
fn paint_layers(editor: &Editor, doc: &TileMapDoc, view: &ViewCamera, out: &mut Vec<ViewPaint>) {
    let map = &doc.map;
    let place = Place::of(editor);
    let drawn_by_game = place.node.is_some();
    let active_layer = layer_of(editor, doc, &Value::Null).ok();
    let all = shown_or(editor, "all_layers", true);
    let parallax = flag(editor, "parallax");
    let animate = shown_or(editor, "animate", true);
    let collision = shown_or(editor, "collision", marking(editor).is_some())
        .then(|| collision_properties(editor));
    let ms = preview_ms();
    let mut drawn = 0usize;
    let mut marks: Vec<ViewPaint> = Vec::new();
    for layer in &map.layers {
        let LayerContent::Tiles { chunks } = &layer.content else {
            continue;
        };
        let is_active = Some(layer.id) == active_layer;
        if !layer.visible || (!all && !is_active) {
            continue;
        }
        let shift = layer_shift(&place, map, layer, view, parallax);
        let Some(vis) = visible_tiles(&place, view, shift) else {
            continue;
        };
        let layer_collides = collision.as_deref().is_some_and(|names| {
            names
                .iter()
                .any(|p| truthy(quasar_tilemap::property(&layer.properties, p)))
        });
        let tint = tint_of(layer);
        for c in chunks {
            let (cx1, cy1) = (c.x + c.width as i32 - 1, c.y + c.height as i32 - 1);
            let (x0, y0) = (c.x.max(vis[0]), c.y.max(vis[1]));
            let (x1, y1) = (cx1.min(vis[2]), cy1.min(vis[3]));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let raw = c.cells[((y - c.y) as u32 * c.width + (x - c.x) as u32) as usize];
                    if raw == 0 {
                        continue;
                    }
                    if drawn >= MAX_DRAWN {
                        out.extend(marks);
                        return;
                    }
                    drawn += 1;
                    let px = |p: [f32; 2]| {
                        let [x, y] = place.out([p[0] + shift[0], p[1] + shift[1]]);
                        view.project([x, y, 0.0])
                    };
                    let Ok(Some((set, local))) = map.resolve(raw) else {
                        continue;
                    };
                    let ts = &map.tilesets[set];
                    // Tiles larger than the grid hang up and right from
                    // the cell's bottom-left corner, as in Tiled.
                    let w = ts.tile_width as f32 / map.tile_width.max(1) as f32;
                    let h = ts.tile_height as f32 / map.tile_height.max(1) as f32;
                    let bottom = -(y as f32 + 1.0);
                    let (Some(min), Some(max)) =
                        (px([x as f32, bottom + h]), px([x as f32 + w, bottom]))
                    else {
                        continue;
                    };
                    let shown = if animate {
                        animated(ts, local, ms)
                    } else {
                        local
                    };
                    match doc.images.get(set).and_then(Option::as_ref) {
                        _ if drawn_by_game => {}
                        Some(file) => out.push(ViewPaint::Image {
                            file: file.clone(),
                            source: tile_source(ts, shown),
                            min,
                            max,
                            tint,
                            flip: ImageFlip {
                                x: raw & FLIP_X != 0,
                                y: raw & FLIP_Y != 0,
                                transpose: raw & TRANSPOSE != 0,
                            },
                        }),
                        None => {
                            let mut color = color_of(&(raw & GID_MASK).to_string());
                            color[3] = tint[3];
                            out.push(ViewPaint::Rect { min, max, color });
                        }
                    }
                    if let Some(names) = collision.as_deref()
                        && (layer_collides || names.iter().any(|p| tile_collides(map, raw, p)))
                    {
                        marks.push(ViewPaint::Rect {
                            min,
                            max,
                            color: COLLISION,
                        });
                    }
                }
            }
        }
    }
    out.extend(marks);
}

/// Draws object layers: rectangles, points and names; triggers in orange.
fn paint_objects(editor: &Editor, doc: &TileMapDoc, view: &ViewCamera, out: &mut Vec<ViewPaint>) {
    let map = &doc.map;
    let place = Place::of(editor);
    let parallax = flag(editor, "parallax");
    let (tw, th) = (map.tile_width.max(1) as f64, map.tile_height.max(1) as f64);
    for layer in &map.layers {
        let LayerContent::Objects { objects } = &layer.content else {
            continue;
        };
        if !layer.visible {
            continue;
        }
        let shift = match view.mode {
            ViewMode::TwoD => layer_shift(&place, map, layer, view, parallax),
            ViewMode::ThreeD => [0.0, 0.0],
        };
        for o in objects.iter().filter(|o| o.visible) {
            let color = if is_trigger(o) { TRIGGER } else { OBJECT };
            let (x0, y0) = ((o.x / tw) as f32, (o.y / th) as f32);
            let (x1, y1) = (
                ((o.x + o.width) / tw) as f32,
                ((o.y + o.height) / th) as f32,
            );
            let plane = |x: f32, y: f32| match view.mode {
                ViewMode::TwoD => {
                    let [x, y] = place.out([x + shift[0], -y + shift[1]]);
                    [x, y, 0.0]
                }
                ViewMode::ThreeD => [x, 0.0, y],
            };
            let label = if o.name.is_empty() { &o.class } else { &o.name };
            if o.point || (o.width <= 0.0 && o.height <= 0.0) {
                if let Some(at) = view.project(plane(x0, y0)) {
                    out.push(ViewPaint::Marker {
                        at,
                        size: 7.0,
                        color,
                    });
                    if !label.is_empty() {
                        out.push(ViewPaint::Text {
                            at: [at[0] + 6.0, at[1] - 4.0],
                            text: label.clone(),
                            color,
                        });
                    }
                }
                continue;
            }
            let corners = [plane(x0, y0), plane(x1, y0), plane(x1, y1), plane(x0, y1)];
            if view.mode == ViewMode::TwoD
                && let (Some(a), Some(b)) = (view.project(corners[0]), view.project(corners[2]))
            {
                let mut fill = color;
                fill[3] = 40;
                out.push(ViewPaint::Rect {
                    min: [a[0].min(b[0]), a[1].min(b[1])],
                    max: [a[0].max(b[0]), a[1].max(b[1])],
                    color: fill,
                });
            }
            for i in 0..4 {
                if let Some((a, b)) = view.project_segment(corners[i], corners[(i + 1) % 4]) {
                    out.push(ViewPaint::Line {
                        a,
                        b,
                        width: 1.5,
                        color,
                    });
                }
            }
            if !label.is_empty()
                && let Some(at) = view.project(corners[0])
            {
                out.push(ViewPaint::Text {
                    at: [at[0] + 3.0, at[1] + 3.0],
                    text: label.clone(),
                    color,
                });
            }
        }
    }
}

/// Outlines of the active layer's tiles (3D, where images aren't drawn).
fn paint_outlines(editor: &Editor, doc: &TileMapDoc, view: &ViewCamera, out: &mut Vec<ViewPaint>) {
    let place = Place::of(editor);
    let Ok(layer) = layer_of(editor, doc, &Value::Null) else {
        return;
    };
    let Some(LayerContent::Tiles { chunks }) = doc.map.layer(layer).map(|l| &l.content) else {
        return;
    };
    let mut drawn = 0;
    for c in chunks {
        for (i, &gid) in c.cells.iter().enumerate() {
            if gid == 0 {
                continue;
            }
            if drawn >= 8000 {
                return;
            }
            let t = [
                c.x + (i as u32 % c.width) as i32,
                c.y + (i as u32 / c.width) as i32,
            ];
            let (a, b) = tile_rect(&place, view.mode, t, t);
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
            wire_rect(view, a, b, color_of(&(gid & GID_MASK).to_string()), out);
            drawn += 1;
        }
    }
}

/// The tiles a stroke is about to set.
fn paint_ghosts(
    doc: &TileMapDoc,
    place: &Place,
    view: &ViewCamera,
    tiles: &[(i32, i32, u32)],
    out: &mut Vec<ViewPaint>,
) {
    for (x, y, raw) in tiles.iter().take(8000) {
        let Ok(Some((set, local))) = doc.map.resolve(*raw) else {
            continue;
        };
        let (a, b) = tile_rect(place, view.mode, [*x, *y], [*x, *y]);
        let corner = |p: [f32; 2]| view.project([p[0], p[1], 0.0]);
        if let (Some(min), Some(max), Some(Some(file))) =
            (corner(a), corner(b), doc.images.get(set))
        {
            out.push(ViewPaint::Image {
                file: file.clone(),
                source: tile_source(&doc.map.tilesets[set], local),
                min,
                max,
                tint: [255, 255, 255, 220],
                flip: ImageFlip {
                    x: raw & FLIP_X != 0,
                    y: raw & FLIP_Y != 0,
                    transpose: raw & TRANSPOSE != 0,
                },
            });
        }
    }
}

fn paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let Some(doc) = active(editor) else {
        return out;
    };
    let map = &doc.map;
    let place = Place::of(editor);
    // A map of another scene, which is only still open.
    if place.node.is_none() && editor.state().tool.as_deref() != Some(TOOL) {
        return out;
    }
    match view.mode {
        ViewMode::TwoD => paint_layers(editor, doc, view, &mut out),
        ViewMode::ThreeD => paint_outlines(editor, doc, view, &mut out),
    }
    if shown_or(editor, "objects", true) {
        paint_objects(editor, doc, view, &mut out);
    }
    if !map.infinite && map.width > 0 && map.height > 0 {
        let (a, b) = tile_rect(
            &place,
            view.mode,
            [0, 0],
            [map.width as i32 - 1, map.height as i32 - 1],
        );
        wire_rect(view, a, b, [200, 205, 215, 255], &mut out);
    }
    if let Some(s) = selection_of(editor) {
        let (a, b) = tile_rect(&place, view.mode, [s[0], s[1]], [s[2], s[3]]);
        if view.mode == ViewMode::TwoD
            && let (Some(p), Some(q)) = (
                view.project([a[0], a[1], 0.0]),
                view.project([b[0], b[1], 0.0]),
            )
        {
            out.push(ViewPaint::Rect {
                min: [p[0].min(q[0]), p[1].min(q[1])],
                max: [p[0].max(q[0]), p[1].max(q[1])],
                color: SELECTION,
            });
        }
        wire_rect(view, a, b, [120, 200, 255, 255], &mut out);
    }
    let Some(input) = input else {
        return out;
    };
    let mode = match mode_of(editor) {
        "paint" if input.control && input.dragged => "rect",
        m => m,
    };
    match mode {
        "rect" | "select" => {
            if let Some((a, b)) = ends(&place, input) {
                let (a, b) = tile_rect(&place, view.mode, a, b);
                wire_rect(view, a, b, HOT, &mut out);
            }
        }
        "flood" | "pick" => {
            if let Some((_, b)) = ends(&place, input) {
                let (a, b) = tile_rect(&place, view.mode, b, b);
                wire_rect(view, a, b, HOT, &mut out);
            }
        }
        _ => {
            let cells = stroke(&place, input);
            let shown: Vec<[i32; 2]> = if mode == "paint" && !input.shift {
                let tiles = painted(editor, &Value::Null, &cells).unwrap_or_default();
                if view.mode == ViewMode::TwoD {
                    paint_ghosts(doc, &place, view, &tiles, &mut out);
                }
                tiles.into_iter().map(|(x, y, _)| [x, y]).collect()
            } else {
                cells
            };
            let shown = shown.into_iter().filter(|t| has_tile(map, *t));
            for t in shown.take(8000) {
                let (a, b) = tile_rect(&place, view.mode, t, t);
                wire_rect(view, a, b, HOT, &mut out);
            }
        }
    }
    out
}

fn animation(editor: &Editor) -> Option<u32> {
    let doc = active(editor)?;
    if editor.state().camera.mode != ViewMode::TwoD || !shown_or(editor, "animate", true) {
        return None;
    }
    shortest_frame(&doc.map)
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct TilemapPlugin;

/// Reads a map from `bytes`; external tilesets and images are found next
/// to `path`.
fn load(
    assets: &Path,
    path: &Path,
    bytes: &[u8],
    tiled: bool,
) -> Result<Box<dyn Document>, String> {
    let root = folder_of(assets, path)?;
    let map = quasar_tilemap::parse(bytes, &root).map_err(|e| e.to_string())?;
    Ok(Box::new(TileMapDoc::new(map, tiled, root)))
}

/// Where the paths in the map at `path` start: in its folder, and they may
/// go as far as the asset folder.
fn folder_of(assets: &Path, path: &Path) -> Result<AssetRoot, String> {
    let dir = path.parent().ok_or("a map file is in a folder")?;
    AssetRoot::within(assets, dir)
        .or_else(|_| AssetRoot::new(dir))
        .map_err(|e| e.to_string())
}

fn layer_index(map: &Map, layer: u32) -> Result<usize, String> {
    map.layers
        .iter()
        .position(|l| l.id == layer)
        .ok_or_else(|| format!("no layer {layer}"))
}

fn object_layer_arg(doc: &TileMapDoc, args: &Value) -> Result<(usize, u32), String> {
    let id = number(args, "layer")?
        .or_else(|| first_object_layer(&doc.map))
        .ok_or("the map has no object layer (tilemap.layer.add kind=objects)")?;
    let i = layer_index(&doc.map, id)?;
    match doc.map.layers[i].content {
        LayerContent::Objects { .. } => Ok((i, id)),
        LayerContent::Tiles { .. } => Err(format!("layer {id} is a tile layer")),
    }
}

fn objects_of(doc: &TileMapDoc, li: usize) -> &[Object] {
    match &doc.map.layers[li].content {
        LayerContent::Objects { objects } => objects,
        LayerContent::Tiles { .. } => &[],
    }
}

/// Runs a `set` operation on the map.
fn set_op(editor: &mut Editor, args: &Value, entries: Vec<Value>) -> Result<Value, String> {
    if entries.is_empty() {
        return Ok(Value::Null);
    }
    editor.edit_document(doc_path(args), &json!({"set": entries}))
}

/// The JSON Pointer of a property target's `properties` list.
fn properties_pointer(map: &Map, target: &str) -> Result<String, String> {
    let mut parts = target.split(':');
    let kind = parts.next().unwrap_or_default();
    let num = |p: Option<&str>| -> Result<u32, String> {
        p.and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("bad property target '{target}'"))
    };
    match kind {
        "map" => Ok("/properties".into()),
        "layer" => Ok(format!(
            "/layers/{}/properties",
            layer_index(map, num(parts.next())?)?
        )),
        "tileset" => {
            let i = num(parts.next())? as usize;
            if i >= map.tilesets.len() {
                return Err(format!("no tileset {i}"));
            }
            Ok(format!("/tilesets/{i}/properties"))
        }
        "tile" => {
            let gid = num(parts.next())?;
            let (set, local) = map
                .resolve(gid)
                .map_err(|e| e.to_string())?
                .ok_or("tile 0 is empty")?;
            Ok(format!("/tilesets/{set}/tiles/{local}/properties"))
        }
        "object" => {
            let li = layer_index(map, num(parts.next())?)?;
            let id = num(parts.next())?;
            let LayerContent::Objects { objects } = &map.layers[li].content else {
                return Err("not an object layer".into());
            };
            let oi = objects
                .iter()
                .position(|o| o.id == id)
                .ok_or_else(|| format!("no object {id}"))?;
            Ok(format!("/layers/{li}/content/objects/{oi}/properties"))
        }
        _ => Err(format!(
            "property targets are map, layer:<id>, tileset:<index>, tile:<gid> or object:<layer>:<id>, not '{target}'"
        )),
    }
}

fn kind_of_value(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_i64() || n.is_u64() => "int",
        Value::Number(_) => "float",
        _ => "string",
    }
}

fn property_action(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let target = args.get("target").and_then(Value::as_str).unwrap_or("map");
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or("give the property's 'name'")?;
    let value = args.get("value").cloned().unwrap_or(Value::Null);
    let pointer = properties_pointer(&doc.map, target)?;
    let mut probe = serde_json::to_value(&doc.map).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    // A tile without an entry in its tileset's `tiles` gets one.
    if target.starts_with("tile:") {
        let tiles = pointer.trim_end_matches("/properties");
        if probe.pointer(tiles).is_none() {
            entries.push(json!({"pointer": tiles, "value": {}}));
            apply_set(&mut probe, entries.last().expect("pushed"))?;
        }
    }
    let list = probe
        .pointer(&pointer)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let at = list
        .iter()
        .position(|p| p.get("name").and_then(Value::as_str) == Some(name));
    if probe.pointer(&pointer).is_none() {
        entries.push(json!({"pointer": pointer, "value": []}));
    }
    match (at, value.is_null()) {
        (Some(i), true) => {
            entries.push(json!({"pointer": format!("{pointer}/{i}"), "remove": true}))
        }
        (None, true) => return Ok(json!({"removed": false})),
        (Some(i), false) => {
            entries.push(json!({"pointer": format!("{pointer}/{i}/value"), "value": value}));
            if let Some(k) = args.get("type") {
                entries.push(json!({"pointer": format!("{pointer}/{i}/type"), "value": k}));
            }
        }
        (None, false) => {
            let kind = args
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_else(|| kind_of_value(&value));
            entries.push(json!({"pointer": format!("{pointer}/-"),
                "insert": {"name": name, "type": kind, "value": value}}));
        }
    }
    set_op(editor, args, entries)
}

fn layer_action(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let id = number(args, "layer")?.ok_or("give the 'layer' id")?;
    let i = layer_index(&doc.map, id)?;
    let mut entries = Vec::new();
    for key in ["visible", "opacity", "name", "offset", "parallax", "tint"] {
        if let Some(v) = args.get(key) {
            entries.push(json!({"pointer": format!("/layers/{i}/{key}"), "value": v}));
        }
    }
    set_op(editor, args, entries)?;
    Ok(json!({"layer": id}))
}

/// `file` as a map in the folder `from` names it, both in the asset folder.
fn path_from(from: &str, file: &str) -> String {
    let parts = |p: &str| -> Vec<String> {
        let parts = p.split('/').filter(|p| !p.is_empty());
        parts.map(str::to_owned).collect()
    };
    let (from, file) = (parts(from), parts(file));
    let same = from.iter().zip(&file).take_while(|(a, b)| a == b).count();
    let up = from[same..].iter().map(|_| "..".to_owned());
    up.chain(file[same..].iter().cloned())
        .collect::<Vec<_>>()
        .join("/")
}

fn number(args: &Value, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => (v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a whole number")),
    }
}

/// The picture an action names, if it names one.
fn image_arg(args: &Value) -> Result<Option<String>, String> {
    let image = args.get("image").and_then(Value::as_str);
    let image = image.filter(|i| !i.trim().is_empty());
    image.map(crate::docs::clean_path).transpose()
}

/// A tileset of all tiles in the picture `image`, for a map in `folder`.
fn tileset_of(
    assets: &Path,
    folder: &str,
    image: &str,
    first_gid: u32,
    [tile_width, tile_height]: [u32; 2],
    args: &Value,
) -> Result<Tileset, String> {
    let (width, height) = crate::assets::picture_size(&assets.join(image))
        .ok_or_else(|| format!("{image}: not a picture"))?;
    let margin = number(args, "margin")?.unwrap_or(0);
    let spacing = number(args, "spacing")?.unwrap_or(0);
    let along = |size: u32, tile: u32| {
        (size + spacing).saturating_sub(2 * margin) / (tile + spacing).max(1)
    };
    let (columns, rows) = (along(width, tile_width), along(height, tile_height));
    if columns * rows == 0 {
        return Err(format!(
            "{image} has {width} by {height} pixels, too few for a tile of {tile_width} by {tile_height}"
        ));
    }
    let name = image.rsplit('/').next().unwrap_or(image);
    let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let set = json!({
        "first_gid": first_gid, "name": name, "image": path_from(folder, image),
        "image_width": width, "image_height": height,
        "tile_width": tile_width, "tile_height": tile_height,
        "columns": columns, "tile_count": columns * rows,
        "margin": margin, "spacing": spacing,
    });
    let mut set: Tileset = serde_json::from_value(set).map_err(|e| e.to_string())?;
    known_tiles(assets, image, &mut set);
    Ok(set)
}

/// What another map says of the tiles of the same picture, such as which are
/// solid, so that every level doesn't have to.
fn known_tiles(assets: &Path, image: &str, set: &mut Tileset) {
    let all = crate::assets::AssetBrowser::new(assets);
    let maps = all.entries().iter().map(|e| e.path.as_str());
    let sets = maps.filter(|p| p.ends_with(".tilemap.json")).flat_map(|p| {
        let text = std::fs::read(assets.join(p)).unwrap_or_default();
        let map: Option<Map> = serde_json::from_slice(&text).ok();
        let here = path_from(folder(p), image);
        let sets = map.map(|m| m.tilesets).unwrap_or_default();
        sets.into_iter().filter(move |s| s.image == here)
    });
    let cut = |s: &Tileset| {
        let tile = (s.tile_width, s.tile_height, s.margin, s.spacing);
        (tile, s.columns, s.tile_count)
    };
    let own = cut(set);
    if let Some(known) = sets.filter(|s| cut(s) == own).max_by_key(|s| s.tiles.len()) {
        set.tiles = known.tiles;
        set.properties = known.properties;
    }
}

/// The folder of a file in the asset folder.
fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn new_map(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = doc_path(args).ok_or("give the 'path' of the new map")?;
    let mut path = crate::docs::clean_path(path)?;
    if !path.ends_with(".json") && !path.ends_with(".tmj") {
        path += ".tilemap.json";
    }
    if editor.documents().kind_of(&path).is_none() {
        return Err("a tile map's file ends with .tilemap.json or .tmj".into());
    }
    let node = args.get("node").and_then(Value::as_str);
    if let Some(node) = node
        && !(editor.scene().node(node)).is_some_and(|n| n.components.contains_key("TileMap"))
    {
        return Err(format!("{node} has no TileMap"));
    }
    let assets = editor.assets_root().to_owned();
    let file = assets.join(&path);
    if file.exists() {
        return Err(format!("{path} is there already"));
    }
    let image = image_arg(args)?;
    let guess = match &image {
        Some(image) => crate::assets::guess_tile(&assets.join(image)),
        None => [16, 16],
    };
    let tile = [
        number(args, "tile_width")?.unwrap_or(guess[0]),
        number(args, "tile_height")?.unwrap_or(guess[1]),
    ];
    let sets = match &image {
        Some(image) => vec![tileset_of(&assets, folder(&path), image, 1, tile, args)?],
        None => Vec::new(),
    };
    let size = [number(args, "width")?, number(args, "height")?];
    let map = json!({
        "quasar_version": quasar_tilemap::VERSION,
        "tile_width": tile[0], "tile_height": tile[1],
        "width": size[0].unwrap_or(0), "height": size[1].unwrap_or(0),
        "infinite": size.contains(&None),
        "tilesets": sets,
        "layers": [{"id": 1, "name": "ground", "content": tile_layer(size)}],
    });
    let map: Map = serde_json::from_value(map).map_err(|e| e.to_string())?;
    map.validate().map_err(|e| e.to_string())?;
    let text = match path.ends_with(".tmj") {
        true => quasar_tilemap::to_tiled_json(&map),
        false => map.canonical_json(),
    };
    crate::docs::save(&file, &text.map_err(|e| e.to_string())?)?;
    if let Some(node) = node {
        let set = |field: &str, value: Value| EditCommand::SetField {
            address: format!("{node}:TileMap.{field}"),
            value,
        };
        let mut commands = vec![set("map", json!(path))];
        if editor.pictures().pixels_per_unit.is_some() {
            let size = editor.pictures().size(tile[0], tile[1])[0];
            commands.push(set("tile_size", json!(size)));
        }
        editor.edit(commands)?;
    }
    Ok(json!({ "path": path }))
}

/// An empty tile layer; one without a size grows as tiles are set.
fn tile_layer(size: [Option<u32>; 2]) -> Value {
    match size {
        // One that is too large to be all there grows as well.
        [Some(w), Some(h)] if (1..=MAX_CELLS as u64).contains(&(u64::from(w) * u64::from(h))) => {
            json!({"kind": "tiles", "chunks": [
                {"x": 0, "y": 0, "width": w, "height": h, "cells": vec![0; (w * h) as usize]}
            ]})
        }
        _ => json!({"kind": "tiles", "chunks": []}),
    }
}

fn tileset_add(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let map = &doc_for(editor, args)?.map;
    let image = image_arg(args)?.ok_or("give the 'image' the tiles are in")?;
    let path = match doc_path(args) {
        Some(p) => crate::docs::clean_path(p)?,
        None => editor.state().document.clone().unwrap_or_default(),
    };
    let first = (map.tilesets.iter())
        .map(|s| s.first_gid + s.tile_count)
        .max()
        .unwrap_or(1);
    // The first one says how large the tiles are; all have the same size.
    let own = [map.tile_width, map.tile_height];
    let tile = [
        number(args, "tile_width")?.unwrap_or(own[0]),
        number(args, "tile_height")?.unwrap_or(own[1]),
    ];
    if tile != own && !map.tilesets.is_empty() {
        let [w, h] = own;
        return Err(format!("the tiles of this map have {w} by {h} pixels"));
    }
    let set = tileset_of(
        editor.assets_root(),
        folder(&path),
        &image,
        first,
        tile,
        args,
    )?;
    let index = map.tilesets.len();
    let mut entries = vec![
        json!({"pointer": "/tile_width", "value": tile[0]}),
        json!({"pointer": "/tile_height", "value": tile[1]}),
    ];
    if tile == own {
        entries.clear();
    }
    let count = set.tile_count;
    entries.push(json!({"pointer": "/tilesets/-", "insert": set}));
    set_op(editor, args, entries)?;
    let brush = json!({"gid": first, "stamp": null, "palette_set": index, "palette_page": 0});
    editor.set_tool_settings(TOOL, brush)?;
    Ok(json!({"tileset": index, "first_gid": first, "tiles": count}))
}

fn tileset_remove(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let map = &doc_for(editor, args)?.map;
    let index = number(args, "tileset")?.ok_or("give the 'tileset' (0 is the first)")?;
    let set = (map.tilesets.get(index as usize)).ok_or_else(|| format!("no tileset {index}"))?;
    let gids = set.first_gid..set.first_gid + set.tile_count;
    let used = (map.layers.iter())
        .map(|l| match &l.content {
            LayerContent::Tiles { chunks } => (chunks.iter())
                .flat_map(|c| &c.cells)
                .filter(|raw| gids.contains(&(**raw & GID_MASK)))
                .count(),
            LayerContent::Objects { .. } => 0,
        })
        .sum::<usize>();
    if used > 0 {
        return Err(format!("{used} tiles of the map are from '{}'", set.name));
    }
    let entry = json!({"pointer": format!("/tilesets/{index}"), "remove": true});
    set_op(editor, args, vec![entry])
}

/// Opens the map of a node and takes up the brush.
fn edit_map(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = match doc_path(args) {
        Some(path) => path.to_owned(),
        None => {
            let node = args.get("node").and_then(Value::as_str);
            let id = (node.or(editor.state().primary())).ok_or("select a node with a TileMap")?;
            let node = editor.scene().node(id);
            node.and_then(map_of)
                .ok_or_else(|| format!("{id} shows no tile map"))?
        }
    };
    let before = editor.active_as::<TileMapDoc>().map(|(p, _)| p.to_string());
    editor.perform(ActionRequest::new("doc.open", json!({ "path": path })))?;
    let Some((now, doc)) = editor.active_as::<TileMapDoc>() else {
        return Err(format!("{path} is not a tile map"));
    };
    // Going on with the same map keeps the layer that was chosen.
    let other = before.as_deref() != Some(now) || setting(editor, TOOL, "layer").is_none();
    let layer = main_tile_layer(&doc.map).filter(|_| other);
    editor.perform(ActionRequest::new("tool.select", json!({ "tool": TOOL })))?;
    if let Some(layer) = layer {
        editor.set_tool_settings(TOOL, json!({ "layer": layer }))?;
    }
    Ok(json!({ "path": path }))
}

fn layer_add(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or("give the layer a 'name'")?;
    let id = doc.map.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
    let content = match args.get("kind").and_then(Value::as_str).unwrap_or("tiles") {
        "tiles" => {
            let size = [doc.map.width, doc.map.height];
            tile_layer(size.map(|s| (!doc.map.infinite).then_some(s)))
        }
        "objects" => json!({"kind": "objects", "objects": []}),
        k => return Err(format!("layer kinds are tiles or objects, not '{k}'")),
    };
    let index = args
        .get("index")
        .and_then(Value::as_u64)
        .map(|i| (i as usize).min(doc.map.layers.len()))
        .unwrap_or(doc.map.layers.len());
    set_op(
        editor,
        args,
        vec![json!({"pointer": format!("/layers/{index}"),
            "insert": {"id": id, "name": name, "content": content}})],
    )?;
    Ok(json!({"layer": id}))
}

fn layer_remove(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let id = number(args, "layer")?.ok_or("give the 'layer' id")?;
    let i = layer_index(&doc.map, id)?;
    set_op(
        editor,
        args,
        vec![json!({"pointer": format!("/layers/{i}"), "remove": true})],
    )
}

fn layer_move(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let id = number(args, "layer")?.ok_or("give the 'layer' id")?;
    let i = layer_index(&doc.map, id)?;
    let to = args
        .get("index")
        .and_then(Value::as_u64)
        .ok_or("give the new 'index'")? as usize;
    let to = to.min(doc.map.layers.len() - 1);
    if to == i {
        return Ok(Value::Null);
    }
    let layer = serde_json::to_value(&doc.map.layers[i]).map_err(|e| e.to_string())?;
    set_op(
        editor,
        args,
        vec![
            json!({"pointer": format!("/layers/{i}"), "remove": true}),
            json!({"pointer": format!("/layers/{to}"), "insert": layer}),
        ],
    )
}

const OBJECT_FIELDS: [&str; 8] = [
    "name", "class", "x", "y", "width", "height", "point", "visible",
];

fn object_add(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let (li, layer) = object_layer_arg(doc, args)?;
    let id = doc
        .map
        .layers
        .iter()
        .flat_map(|l| match &l.content {
            LayerContent::Objects { objects } => objects.iter().map(|o| o.id).max(),
            LayerContent::Tiles { .. } => None,
        })
        .max()
        .unwrap_or(0)
        + 1;
    let mut object = JsonMap::new();
    object.insert("id".into(), json!(id));
    object.insert("name".into(), json!(""));
    object.insert("x".into(), json!(0.0));
    object.insert("y".into(), json!(0.0));
    for key in OBJECT_FIELDS {
        if let Some(v) = args.get(key) {
            object.insert(key.into(), v.clone());
        }
    }
    if let Some(p) = args.get("properties") {
        object.insert("properties".into(), p.clone());
    }
    let n = objects_of(doc, li).len();
    set_op(
        editor,
        args,
        vec![json!({"pointer": format!("/layers/{li}/content/objects/{n}"), "insert": object})],
    )?;
    Ok(json!({"layer": layer, "id": id}))
}

fn object_index(doc: &TileMapDoc, li: usize, args: &Value) -> Result<usize, String> {
    let id = number(args, "id")?.ok_or("give the object's 'id'")?;
    objects_of(doc, li)
        .iter()
        .position(|o| o.id == id)
        .ok_or_else(|| format!("no object {id}"))
}

fn object_set(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let (li, _) = object_layer_arg(doc, args)?;
    let oi = object_index(doc, li, args)?;
    let entries = OBJECT_FIELDS
        .iter()
        .chain(&["properties"])
        .filter_map(|k| {
            args.get(*k).map(|v| {
                json!({"pointer": format!("/layers/{li}/content/objects/{oi}/{k}"), "value": v})
            })
        })
        .collect();
    set_op(editor, args, entries)
}

fn object_remove(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let (li, _) = object_layer_arg(doc, args)?;
    let oi = object_index(doc, li, args)?;
    set_op(
        editor,
        args,
        vec![json!({"pointer": format!("/layers/{li}/content/objects/{oi}"), "remove": true})],
    )
}

fn info_action(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let map = &doc.map;
    if let Some(g) = args.get("gid").and_then(Value::as_u64) {
        return Ok(tile_info(map, g as u32));
    }
    let Ok(at) = xy(args, "at") else {
        let mut v = doc.summary();
        v["brush"] = json!({"gid": gid_of(editor, &Value::Null), "mode": mode_of(editor),
            "layer": layer_of(editor, doc, &Value::Null).ok(), "stamp": stamp_of(editor),
            "selection": selection_of(editor)});
        return Ok(v);
    };
    let (tw, th) = (map.tile_width.max(1) as f64, map.tile_height.max(1) as f64);
    let mut tiles = Vec::new();
    let mut objects = Vec::new();
    for l in &map.layers {
        match &l.content {
            LayerContent::Tiles { .. } => {
                let raw = gid_at(map, l.id, at[0], at[1]);
                let mut t = tile_info(map, raw);
                t["layer"] = json!(l.id);
                tiles.push(t);
            }
            LayerContent::Objects { objects: list } => {
                let (cx0, cy0) = (f64::from(at[0]) * tw, f64::from(at[1]) * th);
                for o in list {
                    let hit = o.x < cx0 + tw
                        && o.x + o.width.max(0.0) >= cx0
                        && o.y < cy0 + th
                        && o.y + o.height.max(0.0) >= cy0;
                    if hit {
                        objects.push(json!({"layer": l.id, "id": o.id, "name": o.name,
                            "class": o.class, "trigger": is_trigger(o)}));
                    }
                }
            }
        }
    }
    Ok(json!({"at": at, "tiles": tiles, "objects": objects}))
}

fn register(editor: &mut Editor) -> Result<(), String> {
    let xy_s = json!({"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2});
    let cells_s = json!({"type": "array", "items": xy_s});
    let path = json!({"type": "string"});
    let int = json!({"type": "integer"});
    let num = json!({"type": "number"});
    let pair = json!({"type": "array", "items": num, "minItems": 2, "maxItems": 2});
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required, "additionalProperties": false});
    editor.register_action(
        ActionInfo::new(
            "tilemap.paint",
            "Sets tiles to the brush (a GID with flip flags, or its multi-tile stamp; gid overrides, and terrain names one in the map's autotile rules) on a layer (default: the brush's layer); undoable.",
            obj(json!({"path": path, "cells": cells_s, "gid": int, "terrain": {"type": "string"}, "layer": int}), &["cells"]),
            false,
        ),
        |editor, args| {
            let cells = xy_list(args)?;
            let cells = painted(editor, args, &cells)?;
            set_gids(editor, args, cells)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.erase",
            "Clears tiles on a layer (default: the brush's layer); undoable.",
            obj(
                json!({"path": path, "cells": cells_s, "layer": int}),
                &["cells"],
            ),
            false,
        ),
        |editor, args| set_cells(editor, args, xy_list(args)?, 0),
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.fill",
            "Sets every tile in the rectangle between two tiles (inclusive) to a GID (default: the brush; 0 clears); undoable.",
            obj(json!({"path": path, "from": xy_s, "to": xy_s, "gid": int, "terrain": {"type": "string"}, "layer": int}), &["from", "to"]),
            false,
        ),
        |editor, args| {
            let cells = rect_cells(xy(args, "from")?, xy(args, "to")?)?;
            let gid = brush_gid(editor, args)?;
            set_cells(editor, args, cells, gid)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.flood",
            "Bucket fill: sets the connected area of tiles equal to the one at 'at' (inside the map) to a GID (default: the brush; 0 clears); undoable.",
            obj(json!({"path": path, "at": xy_s, "gid": int, "terrain": {"type": "string"}, "layer": int}), &["at"]),
            false,
        ),
        |editor, args| {
            let doc = doc_for(editor, args)?;
            let layer = layer_of(editor, doc, args)?;
            let at = xy(args, "at")?;
            let gid = brush_gid(editor, args)?;
            if gid_at(&doc.map, layer, at[0], at[1]) == gid {
                return Ok(json!({"layer": layer, "cells": 0}));
            }
            let rules = rules_of(doc)?;
            let cells = flood_cells(&doc.map, rules.as_ref(), layer, at)?;
            set_cells(editor, args, cells, gid)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.pick",
            "Eyedropper: makes the tile at 'at' (with its flips) the brush, on the brush's layer or 'layer'.",
            obj(json!({"path": path, "at": xy_s, "layer": int}), &["at"]),
            false,
        ),
        |editor, args| {
            let doc = doc_for(editor, args)?;
            let layer = layer_of(editor, doc, args)?;
            let at = xy(args, "at")?;
            let raw = gid_at(&doc.map, layer, at[0], at[1]);
            if raw == 0 {
                return Err(format!("no tile at {at:?} on layer {layer}"));
            }
            editor.set_tool_settings(
                TOOL,
                json!({"gid": raw & GID_MASK, "flip_x": raw & FLIP_X != 0,
                       "flip_y": raw & FLIP_Y != 0, "transpose": raw & TRANSPOSE != 0,
                       "stamp": null}),
            )?;
            Ok(json!({"gid": raw & GID_MASK, "layer": layer}))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.select",
            "Selects the rectangle of tiles between two tiles (inclusive); with no arguments, clears the selection.",
            obj(json!({"from": xy_s, "to": xy_s}), &[]),
            false,
        ),
        |editor, args| {
            let sel = match (xy(args, "from"), xy(args, "to")) {
                (Ok(a), Ok(b)) => json!([a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]),
                (Ok(a), Err(_)) => json!([a[0], a[1], a[0], a[1]]),
                _ => Value::Null,
            };
            editor.set_tool_settings(TOOL, json!({"selection": sel}))?;
            Ok(sel)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.copy",
            "Makes the selected tiles of the brush's layer the brush's stamp (paint then places the whole pattern).",
            obj(json!({"path": path, "layer": int}), &[]),
            false,
        ),
        |editor, args| {
            let doc = doc_for(editor, args)?;
            let layer = layer_of(editor, doc, args)?;
            let s = selection_of(editor).ok_or("select tiles first (tilemap.select)")?;
            let (w, h) = ((s[2] - s[0] + 1) as u32, (s[3] - s[1] + 1) as u32);
            if i64::from(w) * i64::from(h) > 65_536 {
                return Err("a stamp holds at most 65536 tiles".into());
            }
            let mut gids = Vec::with_capacity((w * h) as usize);
            for y in s[1]..=s[3] {
                for x in s[0]..=s[2] {
                    gids.push(gid_at(&doc.map, layer, x, y));
                }
            }
            let stamp = Stamp { width: w, height: h, gids };
            editor.set_tool_settings(TOOL, json!({"stamp": stamp, "mode": "paint"}))?;
            Ok(json!({"width": w, "height": h}))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.delete",
            "Clears the selected tiles on the brush's layer; undoable.",
            obj(json!({"path": path, "layer": int}), &[]),
            false,
        ),
        |editor, args| {
            let s = selection_of(editor).ok_or("select tiles first (tilemap.select)")?;
            let cells = rect_cells([s[0], s[1]], [s[2], s[3]])?;
            set_cells(editor, args, cells, 0)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.layer",
            "Changes a layer's settings: visible, opacity (0-1), name, offset [x, y] in pixels, parallax [x, y] factors, tint [r, g, b, a]; undoable.",
            obj(
                json!({"path": path, "layer": int, "visible": {"type": "boolean"}, "opacity": num,
                       "name": {"type": "string"}, "offset": pair, "parallax": pair,
                       "tint": {"type": "array", "items": int, "minItems": 4, "maxItems": 4}}),
                &["layer"],
            ),
            false,
        ),
        layer_action,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.layer.add",
            "Adds an empty tile or object layer (at 'index', default on top); returns its id; undoable.",
            obj(json!({"path": path, "name": {"type": "string"}, "kind": {"enum": ["tiles", "objects"]}, "index": int}), &["name"]),
            false,
        ),
        layer_add,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.layer.remove",
            "Removes a layer and everything on it; undoable.",
            obj(json!({"path": path, "layer": int}), &["layer"]),
            false,
        ),
        layer_remove,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.layer.move",
            "Moves a layer to 'index' in the draw order (0 is drawn first); undoable.",
            obj(
                json!({"path": path, "layer": int, "index": int}),
                &["layer", "index"],
            ),
            false,
        ),
        layer_move,
    )?;
    let picture = json!({"type": "string", "format": "picture", "title": "Picture", "description": "a picture in the asset folder"});
    editor.register_action(
        ActionInfo::new(
            "tilemap.new",
            "Writes a new tile map with one empty layer, and the tiles of a picture if one is given. It grows as you paint, unless it gets a width and height in tiles.",
            obj(
                json!({"path": {"type": "string", "description": "its file, such as level.tilemap.json"},
                    "image": picture,
                    "node": {"type": "string", "description": "a node whose TileMap then shows it"},
                    "tile_width": {"type": "integer", "description": "in pixels; a guess if left out"},
                    "tile_height": {"type": "integer", "description": "in pixels; a guess if left out"},
                    "width": {"type": "integer", "description": "in tiles; grows as you paint if left out"},
                    "height": {"type": "integer", "description": "in tiles; grows as you paint if left out"},
                    "margin": {"type": "integer", "description": "pixels around all tiles of the picture"},
                    "spacing": {"type": "integer", "description": "pixels between tiles of the picture"}}),
                &["path"],
            ),
            false,
        ),
        new_map,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.edit",
            "Opens the tile map a node shows (the selected one unless given) and takes up the tile brush.",
            obj(json!({"node": {"type": "string"}, "path": path}), &[]),
            false,
        ),
        edit_map,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.tileset.add",
            "Adds the tiles of a picture to the map; undoable. All tilesets of a map have tiles of the same size.",
            obj(
                json!({"path": path, "image": picture,
                    "tile_width": {"type": "integer", "description": "in pixels; the map's if left out"},
                    "tile_height": {"type": "integer", "description": "in pixels; the map's if left out"},
                    "margin": {"type": "integer", "description": "pixels around all tiles"},
                    "spacing": {"type": "integer", "description": "pixels between tiles"}}),
                &["image"],
            ),
            false,
        ),
        tileset_add,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.tileset.remove",
            "Removes a tileset (0 is the first) that no tile of the map is from; undoable.",
            obj(json!({"path": path, "tileset": int}), &["tileset"]),
            false,
        ),
        tileset_remove,
    )?;
    let new_object = json!({"path": path, "layer": int, "name": {"type": "string"},
        "class": {"type": "string"}, "x": num, "y": num, "width": num, "height": num,
        "point": {"type": "boolean"}, "visible": {"type": "boolean"}, "properties": {"type": "array"}});
    editor.register_action(
        ActionInfo::new(
            "tilemap.object.add",
            "Adds an object (x, y, width, height in pixels; class 'trigger' marks a trigger) to an object layer (default: the first); returns its id; undoable.",
            obj(new_object.clone(), &[]),
            false,
        ),
        object_add,
    )?;
    let mut known_object = new_object;
    known_object["id"] = int.clone();
    editor.register_action(
        ActionInfo::new(
            "tilemap.object.set",
            "Changes an object's name, class, position, size, point or visible flag, or all its properties; undoable.",
            obj(known_object, &["id"]),
            false,
        ),
        object_set,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.object.remove",
            "Removes an object; undoable.",
            obj(json!({"path": path, "layer": int, "id": int}), &["id"]),
            false,
        ),
        object_remove,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.property",
            "Sets a custom property (null value removes it) on target map, layer:<id>, tileset:<index>, tile:<gid> or object:<layer>:<id>; type defaults from the value; undoable.",
            obj(
                json!({"path": path, "target": {"type": "string"}, "name": {"type": "string"},
                       "type": {"type": "string"}, "value": {}}),
                &["name"],
            ),
            false,
        ),
        property_action,
    )?;
    editor.register_action(
        ActionInfo::new(
            "tilemap.info",
            "Describes the map and brush, the tiles and objects at cell 'at', or tile 'gid' (tileset, properties, animation).",
            obj(json!({"path": path, "at": xy_s, "gid": int}), &[]),
            true,
        ),
        info_action,
    )?;
    Ok(())
}

fn tool_set(settings: Value) -> ActionRequest {
    ActionRequest::new("tool.set", json!({"tool": TOOL, "settings": settings}))
}

/// What a click on a tile of the palette does: chooses it for the brush, or
/// switches a property of it.
const MARKS: [(&str, &str); 4] = [
    ("brush", "Paint with"),
    (SOLID, "Solid"),
    (quasar_tilemap::PLATFORM, "Platform"),
    (quasar_tilemap::CLIMB, "Ladder"),
];

/// The property of tiles and layers that stops what moves.
const SOLID: &str = "solid";

/// The property that clicks on the palette switch, if they do.
fn marking(editor: &Editor) -> Option<&str> {
    let mark = setting(editor, TOOL, "palette_mark").and_then(Value::as_str);
    mark.filter(|m| *m != "brush")
}

/// The palette: one tileset's tiles as pictures, a page at a time.
fn palette(editor: &Editor, doc: &TileMapDoc, items: &mut Vec<PanelItem>) {
    let map = &doc.map;
    if map.tilesets.is_empty() {
        items.push(PanelItem::text("No tiles yet: add a picture of them."));
        return;
    }
    let gid = gid_of(editor, &Value::Null) & GID_MASK;
    let current = map.resolve(gid).ok().flatten().map(|(s, _)| s).unwrap_or(0);
    let set_index = setting(editor, TOOL, "palette_set")
        .and_then(Value::as_u64)
        .map(|s| s as usize)
        .filter(|s| *s < map.tilesets.len())
        .unwrap_or(current);
    if map.tilesets.len() > 1 {
        items.push(PanelItem::Row(
            map.tilesets
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    PanelItem::toggle(
                        s.name.clone(),
                        i == set_index,
                        tool_set(json!({"palette_set": i, "palette_page": 0})),
                    )
                })
                .collect(),
        ));
    }
    let mark = marking(editor);
    items.push(PanelItem::Row(
        MARKS
            .iter()
            .map(|(key, label)| {
                let on = *key == mark.unwrap_or("brush");
                let set = json!({ "palette_mark": key, "collision": null });
                PanelItem::toggle(*label, on, tool_set(set))
            })
            .collect(),
    ));
    // Always one line, so that the tiles stay where they are.
    let stands = |list: &[quasar_tilemap::Property]| {
        let has = |name| truthy(quasar_tilemap::property(list, name));
        has(SOLID) || has(quasar_tilemap::PLATFORM)
    };
    let solid = (map.tilesets.iter().flat_map(|s| s.tiles.values())).any(|t| stands(&t.properties))
        || map.layers.iter().any(|l| stands(&l.properties));
    let node = Place::of(editor)
        .node
        .and_then(|id| editor.scene().node(&id));
    let collides = node.is_some_and(|n| n.components.contains_key("Collider"));
    items.push(PanelItem::text(
        match MARKS.iter().find(|(key, _)| Some(*key) == mark) {
            Some((_, label)) => format!("Click the tiles that are {}.", label.to_lowercase()),
            None if collides && !solid => "Nothing is solid yet: see Solid.".to_owned(),
            None => "Click a tile, then paint in the scene.".to_owned(),
        },
    ));
    let set = &map.tilesets[set_index];
    let pages = set.tile_count.div_ceil(PALETTE_PAGE).max(1);
    let page = setting(editor, TOOL, "palette_page")
        .and_then(Value::as_u64)
        .map(|p| p as u32)
        .unwrap_or_else(|| {
            if current == set_index && gid >= set.first_gid {
                (gid - set.first_gid) / PALETTE_PAGE
            } else {
                0
            }
        })
        .min(pages - 1);
    if pages > 1 {
        items.push(PanelItem::Row(vec![
            PanelItem::button(
                "< Prev",
                tool_set(json!({"palette_set": set_index, "palette_page": page.saturating_sub(1)})),
            ),
            PanelItem::text(format!("Page {} of {pages}", page + 1)),
            PanelItem::button(
                "Next >",
                tool_set(
                    json!({"palette_set": set_index, "palette_page": (page + 1).min(pages - 1)}),
                ),
            ),
        ]));
    }
    let first = page * PALETTE_PAGE;
    let last = (first + PALETTE_PAGE).min(set.tile_count);
    let image = doc.images.get(set_index).and_then(Option::as_ref);
    let shape = set.tile_height as f32 / set.tile_width.max(1) as f32;
    let tiles = (first..last)
        .map(|local| {
            let g = set.first_gid + local;
            let (on, request) = match mark {
                Some(mark) => {
                    let on = tile_collides(map, g, mark);
                    let value = if on { Value::Null } else { json!(true) };
                    let args = json!({"target": format!("tile:{g}"), "name": mark, "value": value});
                    (on, ActionRequest::new("tilemap.property", args))
                }
                None => {
                    let on = g == gid && stamp_of(editor).is_none();
                    (on, tool_set(json!({"gid": g, "stamp": null})))
                }
            };
            match image {
                Some(file) => PanelItem::image_button(
                    file.clone(),
                    tile_source(set, local),
                    [32.0, 32.0 * shape],
                    g.to_string(),
                    on,
                    request,
                ),
                None => PanelItem::toggle(g.to_string(), on, request),
            }
        })
        .collect();
    items.push(PanelItem::Grid {
        min_width: 38.0,
        items: tiles,
    });
}

/// The layers, the topmost first, and the settings of the one that is
/// painted on.
fn layers(editor: &Editor, doc: &TileMapDoc, items: &mut Vec<PanelItem>) {
    let map = &doc.map;
    let act = |action: &str, args: Value| ActionRequest::new(action, args);
    let on = layer_of(editor, doc, &Value::Null).ok();
    items.push(PanelItem::heading("Layers"));
    for l in map.layers.iter().rev() {
        let name = match &l.content {
            LayerContent::Tiles { .. } => l.name.clone(),
            LayerContent::Objects { objects } => format!("{} ({} objects)", l.name, objects.len()),
        };
        items.push(PanelItem::Row(vec![
            PanelItem::toggle(name, on == Some(l.id), tool_set(json!({"layer": l.id}))),
            PanelItem::toggle(
                if l.visible { "Shown" } else { "Hidden" },
                l.visible,
                act(
                    "tilemap.layer",
                    json!({"layer": l.id, "visible": !l.visible}),
                ),
            ),
        ]));
    }
    items.push(PanelItem::Row(vec![
        PanelItem::button(
            "+ Tile layer",
            act(
                "tilemap.layer.add",
                json!({"name": free_name(map, "layer")}),
            ),
        ),
        PanelItem::button(
            "+ Object layer",
            act(
                "tilemap.layer.add",
                json!({"name": free_name(map, "objects"), "kind": "objects"}),
            ),
        ),
    ]));
    let Some((i, l)) = map
        .layers
        .iter()
        .enumerate()
        .find(|(_, l)| on == Some(l.id))
    else {
        return;
    };
    let number = |value: f32| PropertyValue::Number {
        value: (f64::from(value) * 1000.0).round() / 1000.0,
        speed: 0.01,
        integer: false,
    };
    let two = |value: [f32; 2]| PropertyValue::Numbers {
        values: value.map(f64::from).to_vec(),
        speed: 0.05,
        color: false,
    };
    for (key, label, value) in [
        ("name", "Layer name", PropertyValue::Text(l.name.clone())),
        ("opacity", "Opacity", number(l.opacity)),
        ("parallax", "Parallax", two(l.parallax)),
        ("offset", "Offset (pixels)", two(l.offset)),
    ] {
        let request = act("tilemap.layer", json!({"layer": l.id}));
        items.push(PanelItem::field(label, value, request, key));
    }
    let solid = truthy(quasar_tilemap::property(&l.properties, SOLID));
    let value = if solid { Value::Null } else { json!(true) };
    let mark = json!({"target": format!("layer:{}", l.id), "name": SOLID, "value": value});
    let last = map.layers.len() - 1;
    let to = |index: usize| act("tilemap.layer.move", json!({"layer": l.id, "index": index}));
    items.push(PanelItem::toggle(
        "All of it is solid",
        solid,
        act("tilemap.property", mark),
    ));
    items.push(PanelItem::Row(vec![
        PanelItem::button("Up", to((i + 1).min(last))),
        PanelItem::button("Down", to(i.saturating_sub(1))),
        PanelItem::button(
            "Remove",
            act("tilemap.layer.remove", json!({"layer": l.id})),
        ),
    ]));
}

/// `layer`, or `layer2` when the map has one.
fn free_name(map: &Map, base: &str) -> String {
    let taken = |name: &String| map.layers.iter().any(|l| l.name == *name);
    std::iter::once(base.to_owned())
        .chain((2..).map(|i| format!("{base}{i}")))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let act = |action: &str, args: Value| ActionRequest::new(action, args);
    let Some((path, doc)) = editor.active_as::<TileMapDoc>() else {
        return vec![
            PanelItem::heading("Tile maps"),
            PanelItem::text("Double-click a tile map in Assets to paint it here,"),
            PanelItem::text("or make one:"),
            PanelItem::ask(
                "New tile map…",
                act(
                    "tilemap.new",
                    json!({"path": "level.tilemap.json", "node": null}),
                ),
            ),
        ];
    };
    let map = &doc.map;
    let docs = editor.documents();
    let size = match map.infinite {
        true => "grows as you paint".to_owned(),
        false => format!("{} x {} tiles", map.width, map.height),
    };
    let mut items = vec![PanelItem::heading(format!(
        "{path}{}  ({size})",
        if docs.is_dirty(path) { " *" } else { "" }
    ))];
    let shown = Place::of(editor).node;
    let brush = editor.state().tool.as_deref() == Some(TOOL);
    let mut row = vec![
        PanelItem::toggle(
            if brush { "Painting" } else { "Paint" },
            brush,
            act(
                "tool.select",
                json!({"tool": if brush { Value::Null } else { json!(TOOL) }}),
            ),
        ),
        PanelItem::button("Save", act("doc.save", json!({ "path": path }))),
    ];
    if shown.is_none() {
        row.push(PanelItem::button(
            "Add to scene",
            act("asset.instance", json!({ "path": path })),
        ));
    }
    items.push(PanelItem::Row(row));

    let mut left = Vec::new();
    let mode = mode_of(editor);
    let label = |m: &str| match m {
        "paint" => "Brush",
        "erase" => "Erase",
        "rect" => "Rectangle",
        "flood" => "Fill",
        "pick" => "Pick",
        _ => "Select",
    };
    for row in MODES.chunks(3) {
        left.push(PanelItem::Row(
            row.iter()
                .map(|m| PanelItem::toggle(label(m), *m == mode, tool_set(json!({"mode": m}))))
                .collect(),
        ));
    }
    left.push(PanelItem::Row(
        [
            ("flip_x", "Flip X"),
            ("flip_y", "Flip Y"),
            ("transpose", "Rotate"),
        ]
        .iter()
        .map(|(k, l)| {
            let on = flag(editor, k);
            PanelItem::toggle(*l, on, tool_set(json!({ *k: !on })))
        })
        .collect(),
    ));
    if let Some(s) = stamp_of(editor) {
        left.push(PanelItem::Row(vec![
            PanelItem::text(format!("Stamp {} x {}", s.width, s.height)),
            PanelItem::button("Clear stamp", tool_set(json!({"stamp": null}))),
        ]));
    }
    if let Some(s) = selection_of(editor) {
        left.push(PanelItem::text(format!(
            "Selected {} x {} at ({}, {})",
            s[2] - s[0] + 1,
            s[3] - s[1] + 1,
            s[0],
            s[1]
        )));
        left.push(PanelItem::Row(vec![
            PanelItem::button("Copy", act("tilemap.copy", json!({}))),
            PanelItem::button("Delete", act("tilemap.delete", json!({}))),
            PanelItem::button("Deselect", act("tilemap.select", json!({}))),
        ]));
    }
    left.push(PanelItem::heading("Show while painting"));
    let view_toggle = |key: &str, label: &str, default_on: bool| {
        let on = shown_or(editor, key, default_on);
        PanelItem::toggle(label, on, tool_set(json!({ key: !on })))
    };
    left.push(PanelItem::Row(vec![
        view_toggle("collision", "What is solid", marking(editor).is_some()),
        view_toggle("objects", "Objects", true),
    ]));
    // The game draws the tiles of a map that is in the scene.
    if shown.is_none() {
        left.push(PanelItem::Row(vec![
            view_toggle("all_layers", "All layers", true),
            view_toggle("animate", "Animate", true),
            view_toggle("parallax", "Parallax", false),
        ]));
    }

    let mut right = vec![PanelItem::heading("Tiles")];
    palette(editor, doc, &mut right);
    let gid = gid_of(editor, &Value::Null) & GID_MASK;
    let info = tile_info(map, gid);
    let properties = info["properties"].as_array().into_iter().flatten();
    let mut about: Vec<String> = properties
        .map(|p| {
            let name = p["name"].as_str().unwrap_or_default();
            match &p["value"] {
                Value::Bool(true) => name.to_owned(),
                value => format!("{name} = {value}"),
            }
        })
        .collect();
    if let Some(frames) = info["animation"].as_array().filter(|a| !a.is_empty()) {
        about.push(format!("{} frames", frames.len()));
    }
    if !about.is_empty() {
        right.push(PanelItem::text(format!("Tile {gid}: {}", about.join(", "))));
    }
    right.push(PanelItem::ask(
        "+ Tiles from a picture…",
        act("tilemap.tileset.add", json!({ "path": null })),
    ));
    right.push(PanelItem::text(
        "Drag paints, Shift erases, Ctrl+drag fills a rectangle.",
    ));
    let mut middle = Vec::new();
    layers(editor, doc, &mut middle);
    items.push(PanelItem::Grid {
        min_width: 280.0,
        items: [left, middle, right].map(PanelItem::Column).into(),
    });
    items
}

impl EditorPlugin for TilemapPlugin {
    fn name(&self) -> &str {
        "tilemap"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        for (kind, suffix, tiled) in [
            (KIND, ".tmj", true),
            ("tilemap-quasar", ".tilemap.json", false),
        ] {
            let assets = editor.assets_root().to_owned();
            let kind = DocumentKind::new(kind, suffix, move |path, bytes| {
                load(&assets, path, bytes, tiled)
            });
            editor.register_document(kind.with_panel(PANEL).live())?;
        }
        register(editor)?;
        editor.add_tool(
            ViewportTool::new(TOOL, "Tiles", gesture)
                .for_component("TileMap")
                .with_paint(paint)
                .with_animation(animation),
        );
        editor.add_panel(Panel::new(PANEL, panel));
        editor.add_inspector("TileMap", |_, id, value| {
            match value["map"].as_str().unwrap_or_default() {
                "" => {
                    let args = json!({"path": "level.tilemap.json", "node": id});
                    vec![PanelItem::ask(
                        "New tile map…",
                        ActionRequest::new("tilemap.new", args),
                    )]
                }
                _ => vec![PanelItem::button(
                    "Edit tiles",
                    ActionRequest::new("tilemap.edit", json!({ "node": id })),
                )],
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_entries_undo() {
        let mut v = json!({"a": [1, 2, 3], "b": {"c": 1}});
        let original = v.clone();
        let mut undo = Vec::new();
        for e in [
            json!({"pointer": "/a/1", "value": 9}),
            json!({"pointer": "/a/-", "insert": 4}),
            json!({"pointer": "/a/0", "remove": true}),
            json!({"pointer": "/b/d", "value": true}),
            json!({"pointer": "/b/c", "remove": true}),
        ] {
            undo.push(apply_set(&mut v, &e).unwrap());
        }
        assert_eq!(v, json!({"a": [9, 3, 4], "b": {"d": true}}));
        for e in undo.iter().rev() {
            apply_set(&mut v, e).unwrap();
        }
        assert_eq!(v, original);
        assert!(apply_set(&mut v, &json!({"pointer": "/x/y", "value": 1})).is_err());
    }
}
