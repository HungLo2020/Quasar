//! The Tiles panel.
use super::doc::{tile_collides, tile_info, truthy};
use super::{
    MODES, Place, TOOL, TileMapDoc, flag, free_name, gid_of, layer_of, mode_of, selection_of,
    shown_or, stamp_of, tile_source, tool_set,
};
use crate::plugin::PanelItem;
use crate::tools::setting;
use crate::{ActionRequest, Editor};
use quasar_tilemap::{GID_MASK, LayerContent};
use quasar_ui::property::PropertyValue;
use serde_json::{Value, json};

/// Palette tiles per page.
pub const PALETTE_PAGE: u32 = 48;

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
pub(super) fn marking(editor: &Editor) -> Option<&str> {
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
pub(super) fn layers(editor: &Editor, doc: &TileMapDoc, items: &mut Vec<PanelItem>) {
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

pub(super) fn panel(editor: &Editor) -> Vec<PanelItem> {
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
