//! Domain tools: editor plugins for Quasar's own content kinds.
//!
//! | Feature | Plugin | Edits |
//! |---|---|---|
//! | `tilemap` | `tilemap::TilemapPlugin` | `quasar-tilemap` maps (`.tmj`, `.tilemap.json`): paint, erase, rectangle fill |
//! | `tools` | `sprites::SpritesPlugin` | sprite sheets (`.sprites.json`): the size of a frame, clips and their events |
//! | `sound` | `sounds::SoundsPlugin` | listening to sound files while editing |
//! | `tools` | `particles::ParticlesPlugin` | particle effects (`.particles.json`): what they look like and how they move |
//! | `tools` | `materials::MaterialsPlugin` | materials that many things share (`.material.json`): color, metal, roughness, bumps, glow |
//! | `gui` | `shaders::ShadersPlugin` | shaders for materials (`.wgsl`): new ones from examples, and what is wrong with one |
//! | `gui` | `graphs::GraphsPlugin` | material graphs (`.shader.json`): shaders for materials made of blocks and wires |
//! | `tools` | `clips::ClipsPlugin` | watching the animations of models while editing |
//! | `content` | `content::ContentPlugin` | the game's own tables (`quasar_systems::content`): lists and changes them, places kinds |
//! | `voxel` | `voxel::VoxelPlugin` | block worlds (`VoxelWorld`) and `quasar-voxel-world` structures (`.structure.json`): place, remove, fill, sculpt, copy, stamp |
//! | `terrain` | `terrain::TerrainPlugin` | landscapes (`Terrain`) and what grows on them (`Foliage`): sculpt, paint, cut holes, sow, clear |
//! | `navigation` | `navigation::NavigationPlugin` | nothing: it shows where an `Agent` can walk and its ways, and writes navigation meshes |
//! | `behaviour-trees` | `trees::TreesPlugin` | behaviour trees (`.tree.json`): their nodes, and what everyone is doing in the running game |
//! | `cook` | `cooking::CookingPlugin` | nothing: it prepares the assets for the finished game, and shows what became of them |
//! | `animation` | `timeline::TimelinePlugin` | clips that change any field over time (`.clips.json`): tracks, keys, curves and markers, shown in the viewport |
//!
//! Each is an ordinary [`crate::EditorPlugin`]: named actions with schemas,
//! a document kind (so edits are undoable with the scene's history), a
//! viewport tool and a panel. [`install`] adds every enabled one; project
//! editors get them automatically.
use crate::Editor;
use crate::view::{Rgba, ViewCamera, ViewPaint};
use serde_json::Value;

#[cfg(feature = "tools")]
pub mod clips;
#[cfg(feature = "content")]
pub mod content;
#[cfg(feature = "cook")]
pub mod cooking;
#[cfg(any(feature = "tools", feature = "animation"))]
pub(crate) mod fields;
#[cfg(feature = "gui")]
pub mod graphs;
#[cfg(feature = "tools")]
pub mod materials;
#[cfg(feature = "navigation")]
pub mod navigation;
#[cfg(any(feature = "voxel", feature = "terrain", feature = "navigation"))]
#[cfg_attr(
    not(any(feature = "voxel", feature = "terrain")),
    expect(dead_code, reason = "it is about files that only those change")
)]
pub(crate) mod nodes;
#[cfg(feature = "tools")]
pub mod particles;
#[cfg(any(feature = "voxel", feature = "terrain", feature = "navigation"))]
pub(crate) mod play;
#[cfg(feature = "gui")]
pub mod shaders;
#[cfg(feature = "sound")]
pub mod sounds;
#[cfg(feature = "tools")]
pub mod sprites;
#[cfg(feature = "terrain")]
pub mod terrain;
#[cfg(feature = "tilemap")]
pub mod tilemap;
#[cfg(feature = "animation")]
pub mod timeline;
#[cfg(feature = "behaviour-trees")]
pub mod trees;
#[cfg(feature = "voxel")]
pub mod voxel;

/// How the game is built, for tools that need to know what it adds: an
/// extension of a project's [`Editor`].
#[cfg(feature = "tools")]
#[derive(Clone)]
pub struct GameApp(pub crate::play::AppFactory);

/// Adds every domain plugin this build has.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    let _ = &editor;
    #[cfg(feature = "tools")]
    editor.add_plugin(sprites::SpritesPlugin)?;
    #[cfg(feature = "tools")]
    editor.add_plugin(particles::ParticlesPlugin)?;
    #[cfg(feature = "tools")]
    editor.add_plugin(clips::ClipsPlugin)?;
    #[cfg(feature = "tools")]
    if editor.schema().known("Material") {
        editor.add_plugin(materials::MaterialsPlugin)?;
        #[cfg(feature = "gui")]
        editor.add_plugin(shaders::ShadersPlugin)?;
        #[cfg(feature = "gui")]
        editor.add_plugin(graphs::GraphsPlugin)?;
    }
    #[cfg(feature = "sound")]
    editor.add_plugin(sounds::SoundsPlugin)?;
    #[cfg(feature = "tilemap")]
    editor.add_plugin(tilemap::TilemapPlugin)?;
    #[cfg(feature = "content")]
    if editor.extension::<GameApp>().is_some() {
        editor.add_plugin(content::ContentPlugin)?;
    }
    #[cfg(feature = "voxel")]
    editor.add_plugin(voxel::VoxelPlugin::default())?;
    #[cfg(feature = "terrain")]
    editor.add_plugin(terrain::TerrainPlugin)?;
    #[cfg(feature = "navigation")]
    if editor.extension::<GameApp>().is_some() && editor.schema().known("Agent") {
        editor.add_plugin(navigation::NavigationPlugin)?;
    }
    #[cfg(feature = "behaviour-trees")]
    if editor.schema().known("BehaviourTree") {
        editor.add_plugin(trees::TreesPlugin)?;
    }
    #[cfg(feature = "animation")]
    editor.add_plugin(timeline::TimelinePlugin)?;
    #[cfg(feature = "cook")]
    editor.add_plugin(cooking::CookingPlugin)?;
    Ok(())
}

/// A stable colour for a name.
pub fn color_of(name: &str) -> Rgba {
    let mut h: u32 = 2166136261;
    for b in name.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    let hue = (h % 360) as f32;
    let (s, v) = (0.55, 0.95);
    let c = v * s;
    let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match (hue / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |f: f32| ((f + m) * 255.0) as u8;
    [to(r), to(g), to(b), 255]
}

/// The 12 edges of a box.
pub fn wire_box(
    view: &ViewCamera,
    min: [f32; 3],
    max: [f32; 3],
    color: Rgba,
    out: &mut Vec<ViewPaint>,
) {
    let c = |i: usize| {
        [
            if i & 1 == 0 { min[0] } else { max[0] },
            if i & 2 == 0 { min[1] } else { max[1] },
            if i & 4 == 0 { min[2] } else { max[2] },
        ]
    };
    for (a, b) in [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ] {
        if let Some((a, b)) = view.project_segment(c(a), c(b)) {
            out.push(ViewPaint::Line {
                a,
                b,
                width: 1.0,
                color,
            });
        }
    }
}

/// A flat rectangle outline in the plane the view looks at (z = 0 in 2D,
/// y = 0 in 3D), from `a` to `b` in plane coordinates.
pub fn wire_rect(
    view: &ViewCamera,
    a: [f32; 2],
    b: [f32; 2],
    color: Rgba,
    out: &mut Vec<ViewPaint>,
) {
    let p = |x: f32, y: f32| match view.mode {
        crate::state::ViewMode::TwoD => [x, y, 0.0],
        crate::state::ViewMode::ThreeD => [x, 0.0, y],
    };
    let corners = [p(a[0], a[1]), p(b[0], a[1]), p(b[0], b[1]), p(a[0], b[1])];
    for i in 0..4 {
        if let Some((s, e)) = view.project_segment(corners[i], corners[(i + 1) % 4]) {
            out.push(ViewPaint::Line {
                a: s,
                b: e,
                width: 1.0,
                color,
            });
        }
    }
}

/// Integer cells on the line from `a` to `b` (inclusive, no gaps).
pub fn cell_line(a: [i32; 2], b: [i32; 2]) -> Vec<[i32; 2]> {
    let (dx, dy) = ((b[0] - a[0]).abs(), -(b[1] - a[1]).abs());
    let (sx, sy) = ((b[0] - a[0]).signum(), (b[1] - a[1]).signum());
    let (mut x, mut y, mut err) = (a[0], a[1], dx + dy);
    let mut out = vec![[x, y]];
    while [x, y] != b && out.len() < 1 << 16 {
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
        out.push([x, y]);
    }
    out
}

/// A field of a tool's settings (`tool.set`), for plugin actions.
pub fn setting<'a>(editor: &'a Editor, tool: &str, key: &str) -> Option<&'a Value> {
    editor.tool_settings(tool).get(key)
}

/// `args[key]` as `[f32; 3]`.
pub fn vec3_arg(args: &Value, key: &str) -> Result<[f32; 3], String> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|_| format!("'{key}' must be [x, y, z]"))
}

/// `args[key]` as `[i32; 3]`.
pub fn cell_arg(args: &Value, key: &str) -> Result<[i32; 3], String> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|_| format!("'{key}' must be [x, y, z] integers"))
}

/// The document an action names (`path`) or the active one.
pub fn doc_path(args: &Value) -> Option<&str> {
    args.get("path").and_then(Value::as_str)
}

/// The document an action is about; `hint` says what to open if there is
/// none.
#[cfg(any(feature = "tools", feature = "tilemap"))]
fn doc_for<'a, D: crate::docs::Document>(
    editor: &'a Editor,
    args: &Value,
    hint: &str,
) -> Result<&'a D, String> {
    match doc_path(args) {
        Some(p) => (editor.documents()).get_as(&crate::docs::clean_path(p)?),
        None => editor.active_as().map(|(_, d)| d),
    }
    .ok_or_else(|| hint.into())
}

/// `args[key]` as a whole number, if it is given.
#[cfg(any(feature = "tools", feature = "tilemap"))]
fn whole(args: &Value, key: &str) -> Result<Option<u32>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => (v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a whole number")),
    }
}

/// The schema of an action with the properties `common` and `own`.
#[cfg(any(feature = "tools", feature = "animation"))]
fn schema(mut common: Value, own: Value, required: &[&str]) -> Value {
    if let (Some(all), Value::Object(own)) = (common.as_object_mut(), own) {
        all.extend(own);
    }
    serde_json::json!({"type": "object", "properties": common, "required": required, "additionalProperties": false})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_lines_have_no_gaps() {
        let l = cell_line([0, 0], [3, 1]);
        assert_eq!(l.first(), Some(&[0, 0]));
        assert_eq!(l.last(), Some(&[3, 1]));
        for w in l.windows(2) {
            assert!((w[0][0] - w[1][0]).abs() <= 1 && (w[0][1] - w[1][1]).abs() <= 1);
        }
        assert_eq!(cell_line([2, 2], [2, 2]), vec![[2, 2]]);
    }
}
