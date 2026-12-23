//! What the viewport shows of a map, and what the pointer does there.
use super::actions::painted;
use super::doc::{has_tile, is_trigger, tile_collides, truthy};
use super::panel::marking;
use super::{
    Place, TOOL, TileMapDoc, active, collision_properties, flag, layer_of, mode_of, selection_of,
    shown_or, stamp_of, tile_of,
};
use crate::plugin::{ToolInput, preview_ms};
use crate::state::ViewMode;
use crate::tools::{cell_line, color_of, wire_rect};
use crate::view::{HOT, ImageFlip, Rgba, ViewCamera, ViewPaint};
use crate::{ActionRequest, Editor};
use quasar_tilemap::{FLIP_X, FLIP_Y, GID_MASK, LayerContent, Map, TRANSPOSE, Tileset};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Tiles the viewport draws at most (the visible part of the map).
const MAX_DRAWN: usize = 40_000;

const COLLISION: Rgba = [235, 70, 70, 70];
const OBJECT: Rgba = [90, 200, 255, 255];
const TRIGGER: Rgba = [255, 160, 60, 255];
const SELECTION: Rgba = [120, 200, 255, 60];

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

pub(super) fn gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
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

pub(super) fn paint(
    editor: &Editor,
    view: &ViewCamera,
    input: Option<&ToolInput>,
) -> Vec<ViewPaint> {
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

pub(super) fn animation(editor: &Editor) -> Option<u32> {
    let doc = active(editor)?;
    if editor.state().camera.mode != ViewMode::TwoD || !shown_or(editor, "animate", true) {
        return None;
    }
    shortest_frame(&doc.map)
}
