//! An open tile map: its edits, how it is read, and questions about it.
use crate::docs::Document;
use quasar_tilemap::{
    AssetRoot, FLIP_X, FLIP_Y, GID_MASK, LayerContent, Map, Object, TRANSPOSE, TileEdit,
};
use serde_json::{Value, json};
use std::any::Any;
use std::path::{Path, PathBuf};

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
pub(super) fn stored_bounds(map: &Map, layer: u32) -> Option<[i32; 4]> {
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
pub(super) fn apply_set(root: &mut Value, entry: &Value) -> Result<Value, String> {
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

pub(super) fn first_tile_layer(map: &Map) -> Option<u32> {
    map.layers
        .iter()
        .find(|l| matches!(l.content, LayerContent::Tiles { .. }))
        .map(|l| l.id)
}

/// The tile layer with the most tiles, which is what most painting is for.
pub(super) fn main_tile_layer(map: &Map) -> Option<u32> {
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

pub(super) fn first_object_layer(map: &Map) -> Option<u32> {
    map.layers
        .iter()
        .find(|l| matches!(l.content, LayerContent::Objects { .. }))
        .map(|l| l.id)
}

/// Whether a map has a tile there, or gets one when it is painted.
pub(super) fn has_tile(map: &Map, [x, y]: [i32; 2]) -> bool {
    let in_size = |v: i32, size: u32| u32::try_from(v).is_ok_and(|v| v < size);
    map.infinite || (in_size(x, map.width) && in_size(y, map.height))
}

/// What a tile is: its tileset, local ID, properties and animation.
pub(super) fn tile_info(map: &Map, raw: u32) -> Value {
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

pub(super) fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty() && s != "false" && s != "0",
        _ => false,
    }
}

/// Whether a tile collides: its tile (or layer) has a true `property`.
pub(super) fn tile_collides(map: &Map, raw: u32, property: &str) -> bool {
    let Ok(Some((set, local))) = map.resolve(raw) else {
        return false;
    };
    map.tilesets[set]
        .tiles
        .get(&local)
        .is_some_and(|i| truthy(quasar_tilemap::property(&i.properties, property)))
}

pub(super) fn is_trigger(o: &Object) -> bool {
    o.class.eq_ignore_ascii_case("trigger")
        || truthy(quasar_tilemap::property(&o.properties, "trigger"))
}

/// Reads a map from `bytes`; external tilesets and images are found next
/// to `path`.
pub(super) fn load(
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
