//! Editor gate (E6): `assets/maps/outpost.json` is made only by the
//! editor's brush-map plugin actions, from the script in
//! `tests/editor/outpost.actions`, and loads, traces and links its cells
//! like the compound. (`compound.json` itself is written from code; see
//! `tests/map.rs`.)
//!
//! Run with `QUASAR_BLESS=1` after changing the script to rewrite the
//! committed map.
use nightwatch::brush::{BrushMap, contents};
use nightwatch::brush_tool::{BrushMapDoc, BrushPlugin};
use quasar_editor::{ActionRequest, Editor, OpenSchema};
use quasar_math::Vec3;
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const EYE: f32 = 1.6;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn build_outpost() -> String {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = Editor::new(Scene::new("tools"), Arc::new(OpenSchema), dir.path()).unwrap();
    editor.add_plugin(BrushPlugin).unwrap();
    let script = std::fs::read_to_string(root().join("tests/editor/outpost.actions")).unwrap();
    for (n, line) in script
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let request = ActionRequest::from_value(serde_json::from_str(line).unwrap()).unwrap();
        assert!(
            ["brush.", "doc.", "tool.", "undo", "redo"]
                .iter()
                .any(|p| request.action.starts_with(p)),
            "line {}: {} is not an editor action for documents",
            n + 1,
            request.action
        );
        editor
            .perform(request)
            .unwrap_or_else(|e| panic!("line {}: {e}", n + 1));
    }
    std::fs::read_to_string(dir.path().join("maps/outpost.json")).unwrap()
}

#[test]
fn the_outpost_is_made_by_editor_actions_and_plays_like_the_compound() {
    let made = build_outpost();
    let committed = root().join("assets/maps/outpost.json");
    if std::env::var_os("QUASAR_BLESS").is_some() {
        std::fs::write(&committed, &made).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&committed).unwrap(),
        made,
        "assets/maps/outpost.json differs from what the editor script makes (QUASAR_BLESS=1 rewrites it)"
    );
    let map = BrushMap::from_json(&made).unwrap();
    // Floor, four walls, a divider in three parts and a crate (the second
    // crate was undone); two rooms and a door.
    assert_eq!(map.file().brushes.len(), 9);
    assert_eq!(map.cell_count(), 2);
    let id = |n| map.cell_id(n).unwrap();
    assert_eq!(map.cell_at(Vec3::new(-3.0, EYE, 0.0)), Some(id("west")));
    assert_eq!(map.cell_at(Vec3::new(3.0, EYE, 0.0)), Some(id("east")));
    let door = map.ray(
        Vec3::new(-3.0, EYE, 0.0),
        Vec3::new(3.0, EYE, 0.0),
        contents::MASK_SHOT,
    );
    assert!(!door.hit(), "through the door");
    let wall = map.ray(
        Vec3::new(-3.0, EYE, 3.0),
        Vec3::new(3.0, EYE, 3.0),
        contents::MASK_SHOT,
    );
    assert_eq!(wall.plane.unwrap().normal, -Vec3::X);
    assert!((wall.end.x + 0.125).abs() < 0.2, "{}", wall.end.x);
    // The moved crate stands at x 3..4.
    let crate_ray = map.ray(
        Vec3::new(5.0, 0.5, 2.5),
        Vec3::new(1.0, 0.5, 2.5),
        contents::MASK_SHOT,
    );
    assert!((crate_ray.end.x - 4.0).abs() < 0.2, "{}", crate_ray.end.x);
}

fn act(e: &mut Editor, name: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(name, args))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn brush_maps_reject_edits_that_would_break_them() {
    let dir = tempfile::tempdir().unwrap();
    let src = root().join("assets/maps/compound.json");
    std::fs::copy(&src, dir.path().join("compound.json")).unwrap();
    let mut e = Editor::new(Scene::new("level"), Arc::new(OpenSchema), dir.path()).unwrap();
    e.add_plugin(BrushPlugin).unwrap();
    act(
        &mut e,
        "doc.open",
        json!({"path": "compound.json", "kind": "brush-map"}),
    );
    let n = |e: &Editor| {
        e.documents()
            .get_as::<BrushMapDoc>("compound.json")
            .unwrap()
            .file
            .brushes
            .len()
    };
    let start = n(&e);
    let r = act(
        &mut e,
        "brush.add",
        json!({"min": [30, 0, 30], "max": [32, 3, 31]}),
    );
    assert_eq!(r["index"], start);
    act(
        &mut e,
        "brush.move",
        json!({"index": start, "offset": [1, 0, 0]}),
    );
    let doc = e
        .documents()
        .get_as::<BrushMapDoc>("compound.json")
        .unwrap();
    assert_eq!(
        doc.bounds(start),
        Some(([31.0, 0.0, 30.0], [33.0, 3.0, 31.0]))
    );
    // Two cells with one name would break the map: refused, nothing changes.
    let first = serde_json::to_value(
        &e.documents()
            .get_as::<BrushMapDoc>("compound.json")
            .unwrap()
            .file
            .cells[0],
    )
    .unwrap();
    assert!(
        e.perform(ActionRequest::new(
            "brush.set",
            json!({"list": "cells", "index": 1, "value": first})
        ))
        .is_err()
    );
    assert!(
        e.perform(ActionRequest::new(
            "brush.set",
            json!({"list": "nope", "index": 0, "value": 1})
        ))
        .is_err()
    );
    assert_eq!(n(&e), start + 1);
    act(&mut e, "brush.delete", json!({"index": start}));
    assert_eq!(n(&e), start);
    act(&mut e, "undo", json!({}));
    act(&mut e, "undo", json!({}));
    act(&mut e, "undo", json!({}));
    assert_eq!(n(&e), start);
    // Saving the untouched map writes the same bytes back.
    act(&mut e, "redo", json!({}));
    act(&mut e, "undo", json!({}));
    act(&mut e, "doc.save", json!({"path": "compound.json"}));
    assert_eq!(
        std::fs::read(&src).unwrap(),
        std::fs::read(dir.path().join("compound.json")).unwrap()
    );
}
