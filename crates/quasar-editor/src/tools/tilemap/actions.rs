//! The `tilemap.*` actions.
use super::doc::{
    apply_set, first_object_layer, has_tile, is_trigger, main_tile_layer, stored_bounds, tile_info,
};
use super::{
    Stamp, TOOL, TileMapDoc, doc_for, gid_at, gid_of, layer_of, map_of, mode_of, selection_of,
    stamp_of,
};
use crate::docs::Document;
use crate::tools::{doc_path, setting, whole};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_tilemap::{
    Autotile, FLIP_X, FLIP_Y, GID_MASK, LayerContent, MAX_CELLS, Map, Object, TRANSPOSE, TileEdit,
    Tileset,
};
use serde_json::{Map as JsonMap, Value, json};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

/// Cells one fill may set.
pub const MAX_FILL: i64 = 1 << 20;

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
    if let Some(gid) = whole(args, "gid")? {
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
pub(super) fn painted(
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

pub(super) fn layer_index(map: &Map, layer: u32) -> Result<usize, String> {
    map.layers
        .iter()
        .position(|l| l.id == layer)
        .ok_or_else(|| format!("no layer {layer}"))
}

fn object_layer_arg(doc: &TileMapDoc, args: &Value) -> Result<(usize, u32), String> {
    let id = whole(args, "layer")?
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
    let id = whole(args, "layer")?.ok_or("give the 'layer' id")?;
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
    let margin = whole(args, "margin")?.unwrap_or(0);
    let spacing = whole(args, "spacing")?.unwrap_or(0);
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
        whole(args, "tile_width")?.unwrap_or(guess[0]),
        whole(args, "tile_height")?.unwrap_or(guess[1]),
    ];
    let sets = match &image {
        Some(image) => vec![tileset_of(&assets, folder(&path), image, 1, tile, args)?],
        None => Vec::new(),
    };
    let size = [whole(args, "width")?, whole(args, "height")?];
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
        whole(args, "tile_width")?.unwrap_or(own[0]),
        whole(args, "tile_height")?.unwrap_or(own[1]),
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
    let index = whole(args, "tileset")?.ok_or("give the 'tileset' (0 is the first)")?;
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
    let id = whole(args, "layer")?.ok_or("give the 'layer' id")?;
    let i = layer_index(&doc.map, id)?;
    set_op(
        editor,
        args,
        vec![json!({"pointer": format!("/layers/{i}"), "remove": true})],
    )
}

fn layer_move(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let id = whole(args, "layer")?.ok_or("give the 'layer' id")?;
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
    let id = whole(args, "id")?.ok_or("give the object's 'id'")?;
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

pub(super) fn register(editor: &mut Editor) -> Result<(), String> {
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
