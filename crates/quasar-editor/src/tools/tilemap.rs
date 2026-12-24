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
mod actions;
mod doc;
mod paint;
mod panel;

pub use actions::MAX_FILL;
pub use doc::{TileMapDoc, gid_at};
pub use paint::tile_source;
pub use panel::PALETTE_PAGE;

use crate::docs::DocumentKind;
use crate::plugin::{EditorPlugin, Panel, PanelItem, ViewportTool};
use crate::state::ViewMode;
use crate::tools::{setting, whole};
use crate::xform::Xform;
use crate::{ActionRequest, Editor};
use actions::{layer_index, register};
use doc::{first_tile_layer, load};
use paint::{animation, gesture, paint};
use panel::{marking, panel};
use quasar_tilemap::{FLIP_X, FLIP_Y, GID_MASK, Map, TRANSPOSE};
use serde_json::{Value, json};

pub const KIND: &str = "tilemap";
pub const TOOL: &str = "tilemap.paint";
pub const PANEL: &str = "Tiles";
/// Tile modes of the brush.
pub const MODES: [&str; 6] = ["paint", "erase", "rect", "flood", "pick", "select"];

fn active(editor: &Editor) -> Option<&TileMapDoc> {
    editor.active_as::<TileMapDoc>().map(|(_, d)| d)
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a TileMapDoc, String> {
    super::doc_for(editor, args, "open a tile map first (doc.open)")
}

/// The layer in `args`, or the brush's, or the first with tiles.
fn layer_of(editor: &Editor, doc: &TileMapDoc, args: &Value) -> Result<u32, String> {
    if let Some(layer) = whole(args, "layer")? {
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

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct TilemapPlugin;

fn tool_set(settings: Value) -> ActionRequest {
    ActionRequest::new("tool.set", json!({"tool": TOOL, "settings": settings}))
}

/// `layer`, or `layer2` when the map has one.
fn free_name(map: &Map, base: &str) -> String {
    let taken = |name: &String| map.layers.iter().any(|l| l.name == *name);
    std::iter::once(base.to_owned())
        .chain((2..).map(|i| format!("{base}{i}")))
        .find(|name| !taken(name))
        .unwrap_or_default()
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
                .useful_when(|editor| {
                    let mut nodes = editor.scene().nodes.iter();
                    active(editor).is_some() || nodes.any(|n| n.components.contains_key("TileMap"))
                })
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
