//! The game's on-screen UI in the viewport while editing: it is drawn, its
//! parts are picked with the mouse, moved and sized, and what a drag does
//! is an ordinary edit of `UiPlace`. The same for sprites in the 2D view. Needs `--include-ignored` on a Vulkan
//! device (lavapipe works). `QUASAR_UI_SHOTS=dir` writes the pictures.
use quasar_editor::gui::{ViewportContent, WorkbenchView};
use quasar_editor::scene_view::GameViewport;
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, Editor, ViewMode};
use quasar_frame::{Gpu, Image, OffscreenTarget};
use quasar_reflect::TypeRegistry;
use quasar_render_standard::StandardRenderPlugin;
use quasar_runtime::App;
use quasar_scene::Scene;
use quasar_ui::{MonospaceMeasure, Rect, UiInput, Vec2};
use serde_json::json;
use std::sync::Arc;

const SCREEN: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1600.0,
    height: 900.0,
};

struct Window {
    gpu: Gpu,
    view: WorkbenchView,
    bench: Workbench,
    editor: Editor,
}

impl Window {
    fn open(scene: Scene, assets: &std::path::Path) -> Self {
        let root = quasar_components::AssetRoot::folder(assets);
        let make: quasar_editor::play::AppFactory = Arc::new(move || {
            let mut app = App::new();
            app.insert_resource(root.clone());
            app.add_plugins(StandardRenderPlugin::default());
            #[cfg(feature = "terrain")]
            app.add_plugins(quasar_systems::terrain::TerrainPlugin);
            app
        });
        let registry = make()
            .world_mut()
            .remove_resource::<TypeRegistry>()
            .unwrap();
        let editor = Editor::new(scene, Arc::new(registry), assets).unwrap();
        let gpu = Gpu::headless().unwrap();
        let mut view = WorkbenchView::new(&gpu, None).unwrap();
        let factory = GameViewport::factory(make, assets.into(), None);
        view.set_content(&gpu, &ViewportContent::renderer(factory))
            .unwrap();
        Self {
            gpu,
            view,
            bench: Workbench::default(),
            editor,
        }
    }

    /// Where a point of the world is in the window.
    fn at(&self, x: f32, y: f32) -> [f32; 2] {
        let view = self.bench.view(&self.editor).unwrap();
        view.project([x, y, 0.0]).unwrap()
    }

    fn draw(&mut self, name: &str) -> Vec<u8> {
        self.bench
            .prepare(&self.editor, SCREEN, 1.0, &MonospaceMeasure);
        let (w, h) = (SCREEN.width as u32, SCREEN.height as u32);
        let target = OffscreenTarget::new(&self.gpu, w, h).unwrap();
        let report = target
            .render(&self.gpu, |gpu, t| {
                self.view.commands(gpu, t, &self.bench, &self.editor)
            })
            .unwrap();
        target.release(&self.gpu).unwrap();
        assert_eq!(self.view.scene_error(), None);
        if let Some(dir) = std::env::var_os("QUASAR_UI_SHOTS") {
            Image::new(w, h, report.rgba.clone())
                .unwrap()
                .write_png(std::path::Path::new(&dir).join(name))
                .unwrap();
        }
        report.rgba
    }

    /// The mouse at a point, its button down or not.
    fn mouse(&mut self, at: [f32; 2], pressed: bool, down: bool) {
        let input = UiInput {
            pointer: Some(Vec2::new(at[0], at[1])),
            primary_pressed: pressed,
            primary_down: down,
            primary_released: !down,
            ..UiInput::default()
        };
        self.bench.update(
            &mut self.editor,
            &input,
            SCREEN,
            1.0,
            &MonospaceMeasure,
            0.016,
        );
    }

    fn drag(&mut self, from: [f32; 2], to: [f32; 2], picture: &str) {
        self.mouse(from, false, false);
        self.mouse(from, true, true);
        self.mouse(to, false, true);
        self.draw(picture);
        self.mouse(to, false, false);
        self.draw(picture);
    }

    fn rect(&self, id: &str) -> Rect {
        let ui = self.bench.ui_view();
        ui.parts.iter().find(|p| p.id == id).unwrap().rect
    }

    fn place(&self, id: &str) -> serde_json::Value {
        self.editor.scene().node(id).unwrap().components["UiPlace"].clone()
    }
}

fn middle(r: Rect) -> [f32; 2] {
    [r.x + r.width / 2.0, r.y + r.height / 2.0]
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_game_ui_is_edited_by_hand_in_the_viewport() {
    let scene = Scene::from_text(
        &json!({"format": 1, "name": "level", "nodes": [
            {"id": "cube", "components": {"Transform": {}, "Mesh": {}}},
            {"id": "score", "components": {
                "UiLabel": {"text": "Score 1200", "size": 40.0},
                "UiPlace": {"anchor": "top_right", "offset": [-20.0, 20.0]}}},
            {"id": "menu", "components": {
                "UiPanel": {"align": "stretch", "padding": 40.0, "color": [0.0, 0.0, 1.0, 1.0]},
                "UiPlace": {"anchor": "bottom_left", "offset": [20.0, -20.0]}}},
            {"id": "play", "parent": "menu", "components": {
                "UiButton": {"text": "Play", "action": "play"}}},
            {"id": "quit", "parent": "menu", "components": {
                "UiButton": {"text": "Quit", "action": "quit"}}}
        ]})
        .to_string(),
    )
    .unwrap();
    let mut w = Window::open(scene, ".".as_ref());
    let rgba = w.draw("editor-ui.png");
    let scale = w.bench.ui_view().scale;
    let viewport = w.bench.view(&w.editor).unwrap().rect;
    assert!((scale - (viewport.width / 1280.0).min(viewport.height / 720.0)).abs() < 1e-3);
    let blue = |rgba: &[u8], at: [f32; 2]| {
        let i = ((at[1] as u32 * SCREEN.width as u32 + at[0] as u32) * 4) as usize;
        rgba[i] < 20 && rgba[i + 1] < 20 && rgba[i + 2] > 235
    };
    let menu = w.rect("menu");
    let edge = [menu.x + 6.0, menu.y + menu.height / 2.0];
    assert!(blue(&rgba, edge));

    // A click picks what is in front; one on nothing drops the selection.
    let play = middle(w.rect("play"));
    w.drag(play, play, "editor-ui-picked.png");
    assert_eq!(w.editor.state().selection, ["play"]);
    w.drag(edge, edge, "editor-ui-picked.png");
    assert_eq!(w.editor.state().selection, ["menu"]);

    // The selected menu moves from anywhere on it, and shows it on the way.
    let to = [play[0] + 100.0 * scale, play[1] - 50.0 * scale];
    w.mouse(play, true, true);
    w.mouse(to, false, true);
    w.draw("editor-ui-moving.png");
    let moved = w.rect("menu");
    assert!((moved.x - menu.x - 100.0 * scale).abs() < 1.5, "{moved:?}");
    assert_eq!(w.place("menu")["offset"], json!([20.0, -20.0]));
    w.mouse(to, false, false);
    w.draw("editor-ui-moving.png");
    assert_eq!(w.place("menu")["offset"], json!([120.0, -70.0]));
    assert!((w.rect("menu").x - moved.x).abs() < 1.5);
    // One step to undo.
    w.editor
        .perform(ActionRequest::new("undo", json!({})))
        .unwrap();
    assert_eq!(w.place("menu")["offset"], json!([20.0, -20.0]));
    w.draw("editor-ui.png");
    assert_eq!(w.rect("menu"), menu);

    // Its right edge makes it wider, and the buttons with it.
    let edge = [menu.x + menu.width, menu.y + menu.height / 2.0];
    let before = w.rect("quit").width;
    w.drag(edge, [edge[0] + 60.0, edge[1]], "editor-ui-wider.png");
    assert!((w.rect("menu").width - menu.width - 60.0).abs() < 2.0);
    assert!((w.rect("quit").width - before - 60.0).abs() < 2.0);
    assert!((w.rect("menu").x - menu.x).abs() < 1.5);

    // Hidden, it is out of the way.
    w.editor
        .perform(ActionRequest::new("view.ui", json!({"shown": false})))
        .unwrap();
    let rgba = w.draw("editor-ui-hidden.png");
    assert!(!blue(&rgba, [menu.x + 6.0, menu.y + menu.height / 2.0]));
    assert!(w.bench.ui_view().parts.is_empty());
    w.view.release(&w.gpu).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn sprites_are_edited_by_hand_in_the_2d_view() {
    let assets = tempfile::tempdir().unwrap();
    let lamp = json!({"format": 1, "name": "lamp", "nodes": [
        {"id": "post", "components": {"Transform": {}, "Sprite": {"size": [0.5, 2.0]}}},
        {"id": "glass", "parent": "post", "components": {
            "Transform": {"translation": [0.0, 1.5, 0.0]}, "Sprite": {}}}
    ]});
    std::fs::write(assets.path().join("lamp.scene.json"), lamp.to_string()).unwrap();
    let scene = json!({"format": 1, "name": "level", "nodes": [
        {"id": "camera", "components": {
            "Transform": {"translation": [0.0, 0.0, 10.0]},
            "Camera": {"projection": {"kind": "orthographic", "height": 8.0}}}},
        {"id": "sky", "components": {
            "Transform": {}, "Sprite": {"size": [6.0, 6.0], "layer": -1, "tint": [0.1, 0.2, 0.4, 1.0]}}},
        {"id": "crate", "components": {
            "Transform": {}, "Sprite": {"size": [2.0, 1.0], "tint": [0.6, 0.4, 0.1, 1.0]}}},
        {"id": "lamp", "instance": {"scene": "lamp.scene.json"}, "components": {
            "Transform": {"translation": [5.0, 0.0, 0.0]}}},
        {"id": "spawn", "components": {"Transform": {"translation": [-5.0, 0.0, 0.0]}}}
    ]});
    let scene = Scene::from_text(&scene.to_string()).unwrap();
    let mut w = Window::open(scene, assets.path());
    // It opens in 2D, because the scene's camera is.
    assert_eq!(w.editor.state().camera.mode, ViewMode::TwoD);
    w.draw("editor-2d.png");
    let get = |w: &Window, field: &str| w.editor.scene().get(field).cloned();

    // A click anywhere on the picture selects it, and again what is under it.
    let on = w.at(0.8, 0.3);
    w.drag(on, on, "editor-2d-picked.png");
    assert_eq!(w.editor.state().selection, ["crate"]);
    w.drag(on, on, "editor-2d-picked.png");
    assert_eq!(w.editor.state().selection, ["sky"]);
    // What is inside a prefab stands for the prefab.
    let glass = w.at(5.3, 1.8);
    w.drag(glass, glass, "editor-2d-prefab.png");
    assert_eq!(w.editor.state().selection, ["lamp"]);

    // One drag selects and moves, and is one step to undo.
    let to = w.at(1.8, 1.3);
    w.drag(on, to, "editor-2d-moving.png");
    assert_eq!(w.editor.state().selection, ["crate"]);
    let moved = get(&w, "crate:Transform.translation").unwrap();
    let near = |v: &serde_json::Value, to: f64| (v.as_f64().unwrap() - to).abs() < 0.02;
    assert!(near(&moved[0], 1.0) && near(&moved[1], 1.0), "{moved}");
    let undo = ActionRequest::new("undo", json!({}));
    w.editor.perform(undo).unwrap();
    w.draw("editor-2d.png");

    // Its right edge makes it wider and leaves the left one where it is.
    let (edge, to) = (w.at(1.0, 0.0), w.at(2.0, 0.0));
    w.drag(edge, to, "editor-2d-wider.png");
    let size = get(&w, "crate:Sprite.size").unwrap();
    assert!(near(&size[0], 3.0) && size[1] == 1.0, "{size}");
    let place = get(&w, "crate:Transform.translation").unwrap();
    assert!(near(&place[0], 0.5), "{place}");

    // Nothing there: the selection goes. A box takes what it touches, and
    // what only has a marker.
    let empty = w.at(-4.0, 2.0);
    w.drag(empty, empty, "editor-2d-none.png");
    assert!(w.editor.state().selection.is_empty());
    let from = w.at(-6.0, 1.0);
    let to = w.at(-0.2, -1.0);
    w.drag(from, to, "editor-2d-box.png");
    let mut taken = w.editor.state().selection.clone();
    taken.sort();
    assert_eq!(taken, ["crate", "sky", "spawn"]);
    w.view.release(&w.gpu).unwrap();
}

/// Every stroke shows at once in the scene, drawn by the game, before the
/// map is saved.
#[cfg(feature = "tilemap")]
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn tiles_show_in_the_scene_as_they_are_painted() {
    use quasar_editor::tools::tilemap::TilemapPlugin;
    let dir = tempfile::tempdir().unwrap();
    // Two tiles, red and green.
    let rgba = (0..16 * 8).flat_map(|i| match i % 16 < 8 {
        true => [255, 0, 0, 255],
        false => [0, 255, 0, 255],
    });
    Image::new(16, 8, rgba.collect())
        .unwrap()
        .write_png(dir.path().join("tiles.png"))
        .unwrap();
    let scene = json!({"format": 1, "name": "level", "nodes": [
        {"id": "ground", "components": {"Transform": {}, "TileMap": {}}}]});
    let scene = Scene::from_text(&scene.to_string()).unwrap();
    // As a game may name its asset folder.
    std::fs::create_dir(dir.path().join("game")).unwrap();
    let mut w = Window::open(scene, &dir.path().join("game/.."));
    w.editor.add_plugin(TilemapPlugin).unwrap();
    let mut act = |action: &str, args| {
        let done = w.editor.perform(ActionRequest::new(action, args));
        done.unwrap_or_else(|e| panic!("{action}: {e}"))
    };
    act("view.mode", json!({"mode": "two_d"}));
    act(
        "camera.set",
        json!({"camera": {"mode": "two_d", "height": 8.0}}),
    );
    let new = json!({"path": "level", "image": "tiles.png", "tile_width": 8, "tile_height": 8, "node": "ground"});
    act("tilemap.new", new);
    act("tilemap.edit", json!({"node": "ground"}));
    act("tilemap.paint", json!({"cells": [[0, 0]], "gid": 1}));
    act("tool.select", json!({"tool": null}));
    let color = |w: &mut Window| {
        let rgba = w.draw("editor-tiles.png");
        let at = w.at(0.5, -0.4);
        let i = (at[1] as usize * SCREEN.width as usize + at[0] as usize) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2]].map(|c| c > 128)
    };
    // The picture is read in the background.
    let start = std::time::Instant::now();
    while color(&mut w) != [true, false, false] {
        assert!(start.elapsed().as_secs() < 5, "the tile never shows");
    }
    for (gid, want) in [(2, [false, true, false]), (1, [true, false, false])] {
        let paint = json!({"cells": [[0, 0]], "gid": gid});
        let paint = ActionRequest::new("tilemap.paint", paint);
        w.editor.perform(paint).unwrap();
        assert_eq!(color(&mut w), want, "tile {gid}");
    }
    let undo = ActionRequest::new("undo", json!({}));
    w.editor.perform(undo).unwrap();
    assert_eq!(color(&mut w), [false, true, false]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn handles_of_what_is_on_a_bone_are_at_the_bone() {
    let assets = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../quasar-assets/tests/fixtures"
    );
    // Turned, so that a mix-up of the world and the model shows.
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let scene = json!({"format": 1, "name": "level", "nodes": [
        {"id": "bar", "components": {
            "Transform": {"translation": [3.0, 0.0, 0.0], "rotation": [0.0, half, 0.0, half]},
            "Mesh": {"shape": {"model": "skinned_bar.gltf"}}}},
        {"id": "hat", "parent": "bar", "components": {
            "Transform": {"translation": [0.5, 0.0, 0.0]},
            "OnBone": {"bone": "tip"}, "Mesh": {}}},
        {"id": "feather", "parent": "hat", "components": {
            "Transform": {"translation": [0.0, 1.0, 0.0]}}},
        {"id": "lost", "parent": "bar", "components": {
            "Transform": {}, "OnBone": {"bone": "tail"}}}
    ]});
    let scene = Scene::from_text(&scene.to_string()).unwrap();
    let mut window = Window::open(scene, std::path::Path::new(assets));
    for _ in 0..200 {
        window.draw("bones.png");
        window.mouse([0.0; 2], false, false);
        if !window.editor.bones().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let place = |w: &Window, id: &str| w.bench.world(&w.editor)[id].translation;
    let near = |a: [f32; 3], b: [f32; 3]| {
        let far = a.iter().zip(b).map(|(a, b)| (a - b).abs());
        assert!(far.fold(0.0, f32::max) < 2e-3, "{a:?} is not {b:?}");
    };
    near(place(&window, "hat"), [3.0, 1.0, -0.5]);
    near(place(&window, "feather"), [3.0, 2.0, -0.5]);
    near(place(&window, "lost"), [3.0, 0.0, 0.0]);
    // Another look finds the same place, also after an edit.
    let bones = window.editor.bones().clone();
    let action = quasar_editor::EditorAction::Translate {
        ids: Some(vec!["hat".into()]),
        delta: [1.0, 0.0, 0.0],
    };
    window.editor.act(action).unwrap();
    for _ in 0..3 {
        window.draw("bones.png");
        window.mouse([0.0; 2], false, false);
    }
    assert_eq!(*window.editor.bones(), bones);
    near(place(&window, "hat"), [4.0, 1.0, -0.5]);
    let own = window.editor.scene().get("hat:Transform.translation");
    let own: [f32; 3] = serde_json::from_value(own.unwrap().clone()).unwrap();
    near(own, [0.5, 0.0, 1.0]);
}

#[cfg(feature = "terrain")]
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn what_is_wrong_with_a_landscape_is_said_in_the_viewport() {
    let scene = json!({"format": 1, "name": "level", "nodes": [
        {"id": "land", "components": {"Transform": {}, "Terrain": {"generator": "moon"}}}
    ]});
    let scene = Scene::from_text(&scene.to_string()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut window = Window::open(scene, dir.path());
    (window.bench).prepare(&window.editor, SCREEN, 1.0, &MonospaceMeasure);
    let target = OffscreenTarget::new(&window.gpu, 1600, 900).unwrap();
    let (view, bench, editor) = (&mut window.view, &window.bench, &window.editor);
    target
        .render(&window.gpu, |gpu, t| view.commands(gpu, t, bench, editor))
        .unwrap();
    target.release(&window.gpu).unwrap();
    let wrong = window.view.scene_error().unwrap_or_default();
    assert_eq!(wrong, "land: no generator is called moon");
}
