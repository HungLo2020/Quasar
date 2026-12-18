//! The windowed editor's view: schematic picking, and an offscreen frame
//! (`--include-ignored` on a Vulkan device).
use quasar_editor::gui::{EditorView, layout_markers, pick, positions};
use quasar_editor::{EditCommand, EditSession, EditorShell, OpenSchema, ShellPart};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_render_2d::Rect;
use quasar_scene::{NoAssets, Scene};
use quasar_ui::{BitmapTextMeasure, Theme, UiInput};
use serde_json::json;

fn session() -> EditSession {
    let mut s = EditSession::new(Scene::new("map"), OpenSchema, NoAssets).unwrap();
    let t = |x: f64, z: f64| json!({"translation": [x, 0.0, z], "yaw": 0.0});
    s.apply_all([
        EditCommand::AddNode {
            id: "base".into(),
            parent: None,
            name: String::new(),
        },
        EditCommand::SetComponent {
            id: "base".into(),
            component: "Transform".into(),
            value: t(10.0, 0.0),
        },
        EditCommand::AddNode {
            id: "tower".into(),
            parent: Some("base".into()),
            name: String::new(),
        },
        EditCommand::SetComponent {
            id: "tower".into(),
            component: "Transform".into(),
            value: t(0.0, -20.0),
        },
    ])
    .unwrap();
    s
}

#[test]
fn markers_use_world_positions_and_pick_the_nearest_node() {
    let s = session();
    let p = positions(s.scene());
    assert_eq!(
        p,
        [
            ("base".into(), [10.0, 0.0]),
            ("tower".into(), [10.0, -20.0])
        ]
    );
    let viewport = Rect::new(100.0, 50.0, 400.0, 400.0);
    let markers = layout_markers(s.scene(), viewport);
    // Tower is north (smaller z, smaller y) of the base.
    assert!(markers[1].1[1] < markers[0].1[1]);
    for (id, at) in &markers {
        assert!(at[0] > 100.0 && at[0] < 500.0 && at[1] > 50.0 && at[1] < 450.0);
        assert_eq!(
            pick(s.scene(), viewport, [at[0] + 3.0, at[1] - 2.0]).as_deref(),
            Some(id.as_str())
        );
    }
    assert_eq!(pick(s.scene(), viewport, [101.0, 51.0]), None);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_editor_draws_its_panels_and_the_selected_marker() {
    let mut s = session();
    let mut shell = EditorShell::new(Theme::modern());
    shell.select(Some("tower"));
    let (w, h) = (1280u32, 800u32);
    shell.update(
        &mut s,
        &UiInput::default(),
        quasar_ui::Rect::new(0.0, 0.0, w as f32, h as f32),
        1.0,
        &BitmapTextMeasure,
        0.0,
    );
    let v = shell.rect(&ShellPart::Viewport).unwrap();
    let viewport = Rect::new(v.x, v.y, v.width, v.height);
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, w, h).unwrap();
    let mut view = EditorView::new(&gpu).unwrap();
    let rgba = target
        .render(&gpu, |gpu, t| view.commands(gpu, t, &shell, &s))
        .unwrap()
        .rgba;
    let pixel = |x: f32, y: f32| {
        let i = ((y as u32 * w + x as u32) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let markers = layout_markers(s.scene(), viewport);
    assert_eq!(
        pixel(markers[1].1[0], markers[1].1[1]),
        [255, 200, 80],
        "selected"
    );
    assert_eq!(
        pixel(markers[0].1[0], markers[0].1[1]),
        [120, 200, 255],
        "other"
    );
    // The inspector shows the selected node's fields.
    assert!(
        shell
            .rect(&ShellPart::Field("tower:Transform.translation.2".into()))
            .is_some()
    );
    drop(view);
    target.release(&gpu).unwrap();
    gpu.wait().unwrap();
}
