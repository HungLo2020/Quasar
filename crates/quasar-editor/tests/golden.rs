//! E3 gate: golden screenshots of the workbench, set up only through
//! editor actions (`--include-ignored` on a Vulkan device). Bless new
//! goldens with `QUASAR_BLESS=1`.
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_scene::Scene;
use quasar_test::image::{GoldenImage, RgbaImage, Tolerance};
use serde_json::json;
use std::sync::Arc;

const TOLERANCE: Tolerance = Tolerance {
    channel: 24,
    max_differing: 0.01,
};

fn editor() -> Editor {
    let mut s = DataSchema::default();
    s.components.insert(
        "Transform".into(),
        json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
    );
    s.components.insert("Spin".into(), json!({"speed": 1.0}));
    s.components.insert(
        "Pickup".into(),
        json!({"points": 10, "color": [1.0, 0.85, 0.1]}),
    );
    let mut e = Editor::new(
        Scene::new("level"),
        Arc::new(s),
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixture/assets"),
    )
    .unwrap();
    e.set_screenshot_hook(Some(quasar_editor::gui::offscreen_hook(Default::default())));
    let script = r#"
{"action": "node.create", "args": {"id": "spinner", "components": {"Transform": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}, "Spin": {"speed": 1.5}}}}
{"action": "node.create", "args": {"id": "coin", "parent": "spinner", "components": {"Transform": {"translation": [2, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}, "Pickup": {"points": 25, "color": [1, 0.85, 0.1]}}}}
{"action": "node.create", "args": {"id": "lamp", "components": {"Transform": {"translation": [-3, 2, 1], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}}}}
{"action": "select", "args": {"ids": ["coin"]}}
"#;
    for r in ActionRequest::parse_lines(script).unwrap() {
        e.perform(r).unwrap();
    }
    e
}

fn check(e: &mut Editor, name: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("{name}.png"));
    e.perform(ActionRequest::new(
        "screenshot",
        json!({"path": path, "width": 1280, "height": 800}),
    ))
    .unwrap();
    let image = RgbaImage::load_png(&path).unwrap();
    let golden = GoldenImage::new(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"),
        name,
        TOLERANCE,
    );
    let diff = golden.check(&image).unwrap();
    assert!(diff.passes(TOLERANCE), "{name}: {diff}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn workbench_goldens() {
    let mut e = editor();
    // 3D, move gizmo on the selected child.
    check(&mut e, "workbench_3d_move");
    // 2D, rotate gizmo, zoomed in, Console and History swapped for one stack.
    for line in [
        r#"{"action": "view.mode", "args": {"mode": "two_d"}}"#,
        r#"{"action": "gizmo.set", "args": {"mode": "rotate"}}"#,
        r#"{"action": "camera.zoom", "args": {"factor": 0.5}}"#,
        r#"{"action": "node.hide", "args": {"ids": ["lamp"], "hidden": true}}"#,
        r#"{"action": "layout.set", "args": {"layout": {"root": {"split": {"axis": "horizontal", "ratio": 0.75, "first": {"tabs": {"panels": ["Viewport"], "active": 0}}, "second": {"tabs": {"panels": ["Inspector", "Scene", "History"], "active": 0}}}}}}}"#,
    ] {
        e.perform(ActionRequest::from_value(serde_json::from_str(line).unwrap()).unwrap())
            .unwrap();
    }
    check(&mut e, "workbench_2d_rotate");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn code_panel_golden() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixture/code");
    let mut e = editor();
    e.set_project_root(Some(root.into()));
    quasar_editor::code::install(&mut e).unwrap();
    for line in [
        r#"{"action": "code.open", "args": {"path": "src/player.rs", "line": 7, "col": 9}}"#,
        r#"{"action": "layout.set", "args": {"layout": {"root": {"split": {"axis": "horizontal", "ratio": 0.8, "first": {"tabs": {"panels": ["Viewport", "Code"], "active": 1}}, "second": {"tabs": {"panels": ["Inspector"], "active": 0}}}}}}}"#,
    ] {
        e.perform(ActionRequest::from_value(serde_json::from_str(line).unwrap()).unwrap())
            .unwrap();
    }
    check(&mut e, "code_panel");
}
