//! The Assets panel shows what models and prefabs look like,
//! drawn by the game's renderer. Needs a Vulkan device (lavapipe works) and
//! `--include-ignored`.
use quasar_editor::Editor;
use quasar_editor::gui::{ViewportContent, WorkbenchView};
use quasar_editor::scene_view::GameViewport;
use quasar_editor::workbench::Workbench;
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_reflect::TypeRegistry;
use quasar_render_standard::StandardRenderPlugin;
use quasar_runtime::App;
use quasar_scene::{Node, Scene};
use quasar_ui::{MonospaceMeasure, Rect};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

const SIZE: (u32, u32) = (1280, 800);

struct Window {
    gpu: Gpu,
    view: WorkbenchView,
    bench: Workbench,
    editor: Editor,
    factory: quasar_editor::scene_view::RendererFactory,
}

impl Window {
    fn open(assets: &Path) -> Self {
        let root = quasar_components::AssetRoot::folder(assets);
        let make: quasar_editor::play::AppFactory = Arc::new(move || {
            let mut app = App::new();
            app.insert_resource(root.clone());
            app.add_plugins(StandardRenderPlugin::default());
            app
        });
        let mut app = make();
        let registry = app.world_mut().remove_resource::<TypeRegistry>().unwrap();
        let editor = Editor::new(Scene::new("level"), Arc::new(registry), assets).unwrap();
        let gpu = Gpu::headless().unwrap();
        let mut view = WorkbenchView::new(&gpu, None).unwrap();
        let factory = GameViewport::factory(make, assets.into(), None);
        view.set_content(&gpu, &ViewportContent::renderer(factory.clone()))
            .unwrap();
        Self {
            gpu,
            view,
            bench: Workbench::default(),
            editor,
            factory,
        }
    }

    /// The window after enough frames for everything to be drawn.
    fn settled(&mut self) -> Vec<u8> {
        let screen = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
        let target = OffscreenTarget::new(&self.gpu, SIZE.0, SIZE.1).unwrap();
        let mut pixels = Vec::new();
        for _ in 0..60 {
            self.bench
                .prepare(&self.editor, screen, 1.0, &MonospaceMeasure);
            let report = target.render(&self.gpu, |gpu, t| {
                self.view.commands(gpu, t, &self.bench, &self.editor)
            });
            pixels = report.unwrap().rgba;
        }
        target.release(&self.gpu).unwrap();
        pixels
    }

    /// How many of the pixels of the tile of `asset` pass `test`.
    fn count(&self, pixels: &[u8], asset: &str, test: impl Fn([u8; 3]) -> bool) -> usize {
        let tile = self.bench.part(&format!("asset:{asset}")).unwrap();
        let (left, top) = (tile.x as usize + 4, tile.y as usize + 4);
        (top..top + 64)
            .flat_map(|y| (left..left + 76).map(move |x| (y * SIZE.0 as usize + x) * 4))
            .filter(|i| test([pixels[*i], pixels[i + 1], pixels[i + 2]]))
            .count()
    }
}

fn prefab(folder: &Path, name: &str, mesh: serde_json::Value) {
    let mut scene = Scene::new(name);
    let far = json!({"translation": [40, 7, -3], "scale": [30, 30, 30]});
    scene.nodes.push(Node {
        id: "part".into(),
        components: [("Transform".into(), far), ("Mesh".into(), mesh)].into(),
        ..Node::default()
    });
    let file = folder.join(format!("{name}.scene.json"));
    std::fs::write(file, scene.to_text()).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn assets_look_like_themselves() {
    let folder = tempfile::tempdir().unwrap();
    let barrel = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/nightwatch/assets/survival-kit/barrel.glb");
    std::fs::copy(barrel, folder.path().join("barrel.glb")).unwrap();
    std::fs::write(folder.path().join("broken.glb"), "no model").unwrap();
    prefab(
        folder.path(),
        "gem",
        json!({"shape": "cube", "color": [0, 1, 0, 1]}),
    );
    let mut window = Window::open(folder.path());
    let pixels = window.settled();
    let green = |[r, g, b]: [u8; 3]| g > 90 && r < g / 2 && b < g / 2;
    let badge = |c: [u8; 3]| c == [80, 88, 104];
    let gem = window.count(&pixels, "gem.scene.json", green);
    // Far off and large, and still it fills the picture.
    assert!(gem > 1200, "{gem} green pixels");
    assert_eq!(window.count(&pixels, "barrel.glb", badge), 0);
    // One that can't be drawn keeps the name of its kind.
    assert!(window.count(&pixels, "broken.glb", badge) > 2000);
    // The pictures are not part of the scene.
    assert!(window.editor.scene().nodes.is_empty());

    // Another color: another picture, once the files are read again.
    prefab(
        folder.path(),
        "gem",
        json!({"shape": "cube", "color": [1, 0, 0, 1]}),
    );
    window.bench.refresh_assets();
    window.view.forget_thumbnails();
    let pixels = window.settled();
    assert_eq!(window.count(&pixels, "gem.scene.json", green), 0);

    // The panel in a window of its own shows them too.
    window.bench.float_panel(&mut window.editor, "Assets", None);
    let id = window.bench.float_windows()[0].id;
    let mut view = WorkbenchView::new(&window.gpu, None).unwrap();
    view.set_pictures(Some(window.factory.clone()));
    let (width, height) = (480, 600);
    let target = OffscreenTarget::new(&window.gpu, width, height).unwrap();
    let area = Rect::new(0.0, 0.0, width as f32, height as f32);
    let mut pixels = Vec::new();
    for _ in 0..60 {
        let (bench, editor) = (&mut window.bench, &mut window.editor);
        let input = quasar_ui::UiInput::default();
        bench.update_float(editor, id, &input, area, 1.0, &MonospaceMeasure, 0.0, None);
        let report = target.render(&window.gpu, |gpu, t| {
            view.commands_for(gpu, t, bench, editor, Some(id))
        });
        pixels = report.unwrap().rgba;
    }
    assert!(!view.draws_pictures());
    let red = |c: &&[u8]| c[0] > 90 && c[1] < c[0] / 2 && c[2] < c[0] / 2;
    let red = pixels.chunks(4).filter(red).count();
    assert!(red > 1200, "{red} red pixels");
    target.release(&window.gpu).unwrap();
    view.release(&window.gpu).unwrap();
    window.view.release(&window.gpu).unwrap();
}
