//! The game's on-screen UI in the viewport while editing: it is drawn, its
//! parts are picked with the mouse, moved and sized, and what a drag does
//! is an ordinary edit of `UiPlace`. Needs `--include-ignored` on a Vulkan
//! device (lavapipe works). `QUASAR_UI_SHOTS=dir` writes the pictures.
use quasar_editor::gui::{ViewportContent, WorkbenchView};
use quasar_editor::scene_view::GameViewport;
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, Editor};
use quasar_frame::{Gpu, Image, OffscreenTarget};
use quasar_reflect::TypeRegistry;
use quasar_render_graph::standard::StandardRenderPlugin;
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
    let make: quasar_editor::play::AppFactory = Arc::new(|| {
        let mut app = App::new();
        app.add_plugins(StandardRenderPlugin::default());
        app
    });
    let registry = make()
        .world_mut()
        .remove_resource::<TypeRegistry>()
        .unwrap();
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
    let editor = Editor::new(scene, Arc::new(registry), ".").unwrap();
    let gpu = Gpu::headless().unwrap();
    let mut view = WorkbenchView::new(&gpu, None).unwrap();
    let factory = GameViewport::factory(make, ".".into(), None);
    view.set_content(&gpu, &ViewportContent::renderer(factory))
        .unwrap();
    let mut w = Window {
        gpu,
        view,
        bench: Workbench::default(),
        editor,
    };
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
