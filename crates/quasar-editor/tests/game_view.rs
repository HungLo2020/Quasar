//! The viewport drawn by the game's own renderer (`scene_view`): the
//! game's plugin supplies a `RenderSetup` and an `Extract` system; the
//! editor instantiates the edited scene, writes world transforms (gizmo
//! previews included), extracts, composes into the viewport target and
//! composites it under the overlay. GPU tests need `--include-ignored` on
//! a Vulkan device (lavapipe works).
use quasar_components::{ComponentsPlugin, GlobalTransform};
use quasar_ecs::prelude::*;
use quasar_editor::gui::{ViewportContent, WorkbenchView};
use quasar_editor::scene_view::GameViewport;
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, Editor};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_reflect::TypeRegistry;
use quasar_render_graph::runtime::{Extracted, RenderGraphPlugin, RenderSetup};
use quasar_render_graph::{CameraOverride, Composer, RawPass};
use quasar_runtime::{App, Extract, Plugin};
use quasar_scene::Scene;
use quasar_ui::MonospaceMeasure;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, Mutex};

/// The colour a node paints the whole frame (the test game's renderer).
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Paint {
    color: [u8; 4],
}

/// What the test game's `Extract` saw: (scene id, world x, colour).
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen(Vec<(String, f32, [u8; 4])>);

/// What the renderer saw: whether the snapshot had the editor camera.
type Log = Arc<Mutex<Vec<(Seen, Option<CameraOverride>)>>>;

#[derive(Clone)]
struct TestGame {
    log: Log,
}

impl Plugin for TestGame {
    fn build(&self, app: &mut App) {
        app.add_plugins((ComponentsPlugin, RenderGraphPlugin));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Paint>();
        app.add_systems(
            Extract,
            |mut out: ResMut<Extracted>,
             q: Query<(&quasar_scene::ecs::SceneId, &GlobalTransform, &Paint)>| {
                let mut seen: Vec<_> = q
                    .iter()
                    .map(|(id, g, p)| (id.0.clone(), g.translation().x, p.color))
                    .collect();
                seen.sort_by(|a, b| a.0.cmp(&b.0));
                out.insert(Seen(seen));
            },
        );
        let log = self.log.clone();
        app.insert_resource(RenderSetup::new(move |_gpu| {
            let log = log.clone();
            let mut composer = Composer::new();
            composer.add(
                0,
                RawPass::new("paint", move |ctx| {
                    let seen = ctx.snapshot.get::<Seen>().cloned().unwrap_or_default();
                    let camera = CameraOverride::of(ctx.snapshot);
                    // The last painted node's colour fills the frame.
                    let color = seen.0.last().map(|s| s.2);
                    log.lock().unwrap().push((seen, camera));
                    let Some(c) = color else {
                        return Ok(Vec::new());
                    };
                    Ok(vec![clear(ctx.gpu, &ctx.target.color, c)])
                }),
            );
            Ok(composer)
        }));
    }
}

fn clear(gpu: &Gpu, view: &vulkanic_gal::TextureView, c: [u8; 4]) -> vulkanic_gal::CommandBuffer {
    use vulkanic_gal as gal;
    let mut encoder = gpu
        .device
        .create_command_encoder(&gal::CommandEncoderDescriptor { label: None });
    {
        let f = |v: u8| f64::from(v) / 255.0;
        let _ = encoder.begin_render_pass(&gal::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(gal::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: gal::Operations {
                    load: gal::LoadOp::Clear(gal::Color {
                        r: f(c[0]),
                        g: f(c[1]),
                        b: f(c[2]),
                        a: f(c[3]),
                    }),
                    store: gal::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    encoder.finish()
}

fn game(log: &Log) -> quasar_editor::play::AppFactory {
    let game = TestGame { log: log.clone() };
    Arc::new(move || {
        let mut app = App::new();
        app.add_plugins(game.clone());
        app
    })
}

fn editor(make: &quasar_editor::play::AppFactory) -> Editor {
    let mut app = make();
    let registry = app.world_mut().remove_resource::<TypeRegistry>().unwrap();
    let scene = Scene::from_text(
        &json!({
            "format": 1,
            "name": "level",
            "nodes": [
                {"id": "base", "components": {
                    "Transform": {"translation": [3.0, 0.0, 0.0]},
                    "Paint": {"color": [200, 30, 40, 255]}}},
                {"id": "top", "parent": "base", "components": {
                    "Transform": {"translation": [1.0, 0.0, 0.0]},
                    "Paint": {"color": [30, 40, 200, 255]}}}
            ]
        })
        .to_string(),
    )
    .unwrap();
    Editor::new(scene, Arc::new(registry), ".").unwrap()
}

#[test]
fn games_without_a_render_setup_have_no_viewport_renderer() {
    let make: quasar_editor::play::AppFactory = Arc::new(App::new);
    assert!(!GameViewport::available(&make));
    let log = Log::default();
    assert!(GameViewport::available(&game(&log)));
}

/// Draws one workbench frame; returns the pixels and the viewport rect.
fn frame(
    gpu: &Gpu,
    view: &mut WorkbenchView,
    bench: &mut Workbench,
    editor: &Editor,
    size: (u32, u32),
) -> (Vec<u8>, quasar_ui::Rect) {
    let screen = quasar_ui::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    bench.prepare(editor, screen, 1.0, &MonospaceMeasure);
    let target = OffscreenTarget::new(gpu, size.0, size.1).unwrap();
    let report = target
        .render(gpu, |gpu, t| view.commands(gpu, t, bench, editor))
        .unwrap();
    let rect = bench.view(editor).unwrap().rect;
    target.release(gpu).unwrap();
    (report.rgba, rect)
}

fn pixel(rgba: &[u8], width: u32, x: f32, y: f32) -> [u8; 4] {
    let i = ((y as u32 * width + x as u32) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 24)
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_viewport_shows_the_game_renderer_and_follows_edits() {
    let log = Log::default();
    let make = game(&log);
    let mut editor = editor(&make);
    let gpu = Gpu::headless().unwrap();
    let mut view = WorkbenchView::new(&gpu, None).unwrap();
    view.set_content(
        &gpu,
        &ViewportContent::renderer(GameViewport::factory(make.clone(), ".".into(), None)),
    )
    .unwrap();
    let mut bench = Workbench::default();
    let size = (1280, 800);

    // The game's frame fills the viewport: the child is painted last.
    let (rgba, rect) = frame(&gpu, &mut view, &mut bench, &editor, size);
    assert_eq!(view.scene_error(), None);
    assert_eq!(
        view.scene_target_size(),
        Some((rect.width.round() as u32, rect.height.round() as u32))
    );
    // A corner of the viewport, away from grid lines, markers and labels.
    let probe = (rect.x + rect.width - 6.0, rect.y + rect.height - 6.0);
    assert!(
        near(pixel(&rgba, size.0, probe.0, probe.1), [30, 40, 200, 255]),
        "{:?}",
        pixel(&rgba, size.0, probe.0, probe.1)
    );
    // Outside the viewport the panels are drawn as before.
    assert!(!near(
        pixel(&rgba, size.0, 4.0, size.1 as f32 - 4.0),
        [30, 40, 200, 255]
    ));
    {
        let log = log.lock().unwrap();
        let (seen, camera) = log.last().unwrap();
        // World transforms compose through the parent.
        assert_eq!(
            seen.0,
            [
                ("base".to_string(), 3.0, [200, 30, 40, 255]),
                ("top".to_string(), 4.0, [30, 40, 200, 255])
            ]
        );
        let camera = camera.expect("the editor camera is in the snapshot");
        assert_eq!(camera.size, view.scene_target_size().unwrap());
    }

    // A move is drawn from the next frame on.
    editor
        .perform(ActionRequest::new(
            "transform.translate",
            json!({"ids": ["base"], "delta": [2.0, 0.0, 0.0]}),
        ))
        .unwrap();
    frame(&gpu, &mut view, &mut bench, &editor, size);
    assert_eq!(
        log.lock().unwrap().last().unwrap().0.0[1],
        ("top".to_string(), 6.0, [30, 40, 200, 255])
    );

    // Hidden nodes are not drawn: the parent's colour shows.
    editor
        .perform(ActionRequest::new(
            "node.hide",
            json!({"ids": ["top"], "hidden": true}),
        ))
        .unwrap();
    let (rgba, _) = frame(&gpu, &mut view, &mut bench, &editor, size);
    assert!(near(
        pixel(&rgba, size.0, probe.0, probe.1),
        [200, 30, 40, 255]
    ));

    // A parent goes with what is below it, also when that is hidden itself.
    let both = json!({"ids": ["base", "top"], "hidden": true});
    let hide = ActionRequest::new("node.hide", both);
    editor.perform(hide).unwrap();
    frame(&gpu, &mut view, &mut bench, &editor, size);
    assert_eq!(log.lock().unwrap().last().unwrap().0, Seen::default());

    // A smaller window: the target follows the viewport.
    let (_, small) = frame(&gpu, &mut view, &mut bench, &editor, (1000, 700));
    assert_eq!(
        view.scene_target_size(),
        Some((small.width.round() as u32, small.height.round() as u32))
    );
    view.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

/// Paints everything, and is never done loading.
struct Endless;

impl quasar_render_graph::RenderFeature for Endless {
    fn name(&self) -> &str {
        "endless"
    }
    fn prepare(
        &mut self,
        ctx: &quasar_render_graph::FeatureContext<'_>,
    ) -> quasar_frame::GraphicsResult<quasar_render_graph::FeatureOutput> {
        let paint = clear(ctx.gpu, &ctx.target.color, [200, 30, 40, 255]);
        Ok(quasar_render_graph::FeatureOutput::new(vec![paint]))
    }
    fn is_loading(&self) -> bool {
        true
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_picture_shows_what_has_loaded_in_time() {
    let make: quasar_editor::play::AppFactory = Arc::new(|| {
        let mut app = App::new();
        app.add_plugins((ComponentsPlugin, RenderGraphPlugin));
        app.insert_resource(RenderSetup::new(|_| {
            let mut composer = Composer::new();
            composer.add(0, Endless);
            Ok(composer)
        }));
        app
    });
    let editor = editor(&game(&Log::default()));
    let content = ViewportContent::renderer(GameViewport::factory(make, ".".into(), None));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.png");
    let size = (1280, 800);
    quasar_editor::gui::workbench_screenshot(&editor, size, &file, &content).unwrap();
    let image = quasar_render_2d::Image::load(&file).unwrap();
    let mut bench = Workbench::default();
    let screen = quasar_ui::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    bench.prepare(&editor, screen, 1.0, &MonospaceMeasure);
    let rect = bench.view(&editor).unwrap().rect;
    let at = (rect.x + rect.width - 6.0, rect.y + 6.0);
    let shown = pixel(image.rgba(), size.0, at.0, at.1);
    assert!(near(shown, [200, 30, 40, 255]), "{shown:?}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_scene_the_game_refuses_is_reported_in_the_viewport() {
    let log = Log::default();
    let make = game(&log);
    let mut editor = editor(&make);
    // A component the game never registered: the editor (open schema)
    // keeps it, the game's world cannot instantiate it.
    let scene = Scene::from_text(
        &json!({"format": 1, "name": "bad", "nodes": [
            {"id": "x", "components": {"Mystery": {}}}
        ]})
        .to_string(),
    )
    .unwrap();
    editor = Editor::new(scene, Arc::new(quasar_editor::OpenSchema), ".").unwrap_or(editor);
    let gpu = Gpu::headless().unwrap();
    let mut view = WorkbenchView::new(&gpu, None).unwrap();
    view.set_content(
        &gpu,
        &ViewportContent::renderer(GameViewport::factory(make, ".".into(), None)),
    )
    .unwrap();
    let mut bench = Workbench::default();
    frame(&gpu, &mut view, &mut bench, &editor, (1280, 800));
    assert!(
        view.scene_error().is_some_and(|e| e.contains("Mystery")),
        "{:?}",
        view.scene_error()
    );
    view.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

#[cfg(feature = "voxel")]
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn voxel_blocks_are_drawn_solid_without_a_game_renderer() {
    use quasar_editor::tools::voxel::VoxelPlugin;
    let dir = tempfile::tempdir().unwrap();
    let scene =
        Scene::from_text(&json!({"format": 1, "name": "s", "nodes": []}).to_string()).unwrap();
    let mut editor = Editor::new(scene, Arc::new(quasar_editor::OpenSchema), dir.path()).unwrap();
    editor
        .add_plugin(VoxelPlugin::with_blocks(["stone"]))
        .unwrap();
    for (action, args) in [
        ("voxel.create", json!({"path": "hut.structure.json"})),
        ("voxel.fill", json!({"from": [-1, 0, -1], "to": [1, 0, 1]})),
    ] {
        editor.perform(ActionRequest::new(action, args)).unwrap();
    }
    let gpu = Gpu::headless().unwrap();
    // No game renderer: the solid pass makes its own target.
    let mut view = WorkbenchView::new(&gpu, None).unwrap();
    let mut bench = Workbench::default();
    let size = (1280, 800);
    let (rgba, rect) = frame(&gpu, &mut view, &mut bench, &editor, size);
    assert!(view.scene_target_size().is_some());
    // The middle of the top face is filled with the block's colour, not
    // the background showing through an outline.
    let camera = bench.view(&editor).unwrap();
    let at = camera.project([0.5, 1.0, 0.5]).unwrap();
    assert!(at[0] > rect.x && at[0] < rect.x + rect.width);
    assert!(at[1] > rect.y && at[1] < rect.y + rect.height);
    let p = pixel(&rgba, size.0, at[0], at[1]);
    let spread = p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap();
    assert!(spread > 40, "{p:?} is not a block colour");
    // An empty structure draws nothing and keeps the plain viewport.
    editor
        .perform(ActionRequest::new(
            "voxel.fill",
            json!({"from": [-1, 0, -1], "to": [1, 0, 1], "air": true}),
        ))
        .unwrap();
    frame(&gpu, &mut view, &mut bench, &editor, size);
    assert_eq!(view.scene_target_size(), None);
    view.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

/// Playing, the viewport is the game's screen: what the running world
/// extracted (its own resources too), through its own camera.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn playing_shows_the_running_game() {
    use quasar_editor::play::{GamePlay, PlayFrame};
    let log = Log::default();
    let test = TestGame { log: log.clone() };
    #[derive(Resource, Default)]
    struct Flash(bool);
    let make: quasar_editor::play::AppFactory = Arc::new(move || {
        let mut app = App::new();
        app.add_plugins(test.clone())
            .init_resource::<Flash>()
            .add_systems(
                quasar_runtime::FixedTick,
                |mut flash: ResMut<Flash>, mut q: Query<&mut Paint>| {
                    flash.0 = true;
                    for mut paint in &mut q {
                        paint.color = [10, 220, 90, 255];
                    }
                },
            );
        app
    });
    let mut editor = editor(&make);
    let shared = PlayFrame::default();
    editor.set_play_host(Some(Box::new(
        GamePlay::new(make.clone(), ".").with_frame(shared.clone()),
    )));
    let gpu = Gpu::headless().unwrap();
    let mut view = WorkbenchView::new(&gpu, None).unwrap();
    view.set_content(
        &gpu,
        &ViewportContent::renderer(GameViewport::factory(make, ".".into(), Some(shared))),
    )
    .unwrap();
    let mut bench = Workbench::default();
    let size = (1280, 800);
    let act = |e: &mut Editor, action: &str, args| {
        e.perform(ActionRequest::new(action, args)).unwrap();
    };
    let mut shown = |editor: &Editor| {
        let (rgba, rect) = frame(&gpu, &mut view, &mut bench, editor, size);
        assert_eq!(view.scene_error(), None);
        let centre = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        let camera = log.lock().unwrap().last().unwrap().1;
        (pixel(&rgba, size.0, centre.0, centre.1), camera)
    };

    assert!(shown(&editor).1.is_some());
    act(&mut editor, "play", json!({}));
    assert!(editor.shows_game());
    editor.advance(0.1).unwrap();
    let (color, camera) = shown(&editor);
    assert!(near(color, [10, 220, 90, 255]), "{color:?}");
    assert_eq!(camera, None, "the game's own camera");
    // Paused, the frame stays; the scene view looks through the editor's.
    act(&mut editor, "pause", json!({}));
    assert!(near(shown(&editor).0, [10, 220, 90, 255]));
    act(&mut editor, "play.view", json!({"view": "scene"}));
    assert!(shown(&editor).1.is_some());
    act(&mut editor, "stop", json!({}));
    assert!(!editor.shows_game());
    assert!(!near(shown(&editor).0, [10, 220, 90, 255]));
    view.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

/// Selecting a node shows the level it is in, while editing and in the scene
/// view of a running game.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_level_of_what_is_selected_is_shown() {
    use quasar_components::{Levels, ViewedLevel};
    use quasar_editor::play::{GamePlay, PlayFrame};
    let test = TestGame {
        log: Log::default(),
    };
    let seen: Arc<Mutex<String>> = Arc::default();
    let note = seen.clone();
    let make: quasar_editor::play::AppFactory = Arc::new(move || {
        let note = note.clone();
        let mut app = App::new();
        app.add_plugins(test.clone()).add_systems(
            Extract,
            move |levels: Levels, viewed: Res<ViewedLevel>| {
                *note.lock().unwrap() = levels.name(viewed.level()).to_owned();
            },
        );
        app
    });
    let mut editor = editor(&make);
    let act = |e: &mut Editor, action: &str, args| {
        e.perform(ActionRequest::new(action, args)).unwrap();
    };
    for (id, parent, components) in [
        (
            "cave",
            None,
            json!({"Transform": {}, "Level": {"name": "The cave", "rests": true}}),
        ),
        ("bat", Some("cave"), json!({"Transform": {}})),
    ] {
        let node = json!({"id": id, "parent": parent, "components": components});
        act(&mut editor, "node.create", node);
    }
    let shared = PlayFrame::default();
    let play = GamePlay::new(make.clone(), ".").with_frame(shared.clone());
    editor.set_play_host(Some(Box::new(play)));
    let gpu = Gpu::headless().unwrap();
    let mut view = WorkbenchView::new(&gpu, None).unwrap();
    let factory = GameViewport::factory(make, ".".into(), Some(shared));
    view.set_content(&gpu, &ViewportContent::renderer(factory))
        .unwrap();
    let mut bench = Workbench::default();
    let mut shown = |editor: &Editor| {
        frame(&gpu, &mut view, &mut bench, editor, (640, 480));
        assert_eq!(view.scene_error(), None);
        seen.lock().unwrap().clone()
    };
    act(&mut editor, "select", json!({"ids": ["base"]}));
    assert_eq!(shown(&editor), "");
    act(&mut editor, "select", json!({"ids": ["bat"]}));
    assert_eq!(editor.state().level.as_deref(), Some("cave"));
    assert_eq!(shown(&editor), "The cave");
    // Nothing selected: it stays, until another is asked for.
    act(&mut editor, "select.none", json!({}));
    assert_eq!(shown(&editor), "The cave");
    act(&mut editor, "view.level", json!({}));
    assert_eq!(shown(&editor), "");
    let wrong = ActionRequest::new("view.level", json!({"level": "bat"}));
    assert!(editor.perform(wrong).unwrap_err().contains("cave"));

    act(&mut editor, "play", json!({}));
    act(&mut editor, "view.level", json!({"level": "cave"}));
    editor.advance(0.1).unwrap();
    assert_eq!(shown(&editor), "", "the game's own camera");
    act(&mut editor, "play.view", json!({"view": "scene"}));
    assert_eq!(shown(&editor), "The cave");
    act(&mut editor, "play.view", json!({"view": "game"}));
    assert_eq!(shown(&editor), "");
    view.release(&gpu).unwrap();
    gpu.wait().unwrap();
}
