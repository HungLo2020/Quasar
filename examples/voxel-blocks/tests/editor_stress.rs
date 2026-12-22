//! Editor stress at the scale of a large game (ignored by default; `tools/full_checks.py`
//! runs it for every release, in a debug build, where it takes a few
//! seconds; the numbers in the measurements page are from `--release`):
//!
//! ```sh
//! cargo test --release -p voxel-blocks --test editor_stress -- --ignored --nocapture
//! ```
//!
//! Cuts a full-height 48 x 384 x 48 region (nine chunk columns) out of the
//! tall world as a `.structure.json`, opens it with the editor's voxel
//! plugin and times what a person does with it: open, workbench frames
//! with the voxel tool, the tool's viewport paint, single-block edits,
//! undo, a box fill and save. Then it edits the whole tall world in place:
//! single blocks, brush strokes and a shaft from bottom to top. Prints `key=value` lines and asserts every
//! visible block is drawn and edits and frames stay interactive. Results:
//! `docs/measurements/voxel-stress.md`.
use quasar_editor::tools::voxel::VoxelPlugin;
use quasar_editor::tools::voxel::world::GameApp;
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, Editor, OpenSchema};
use quasar_math::IVec3;
use quasar_scene::Scene;
use quasar_ui::{MonospaceMeasure, Rect, UiInput, Vec2};
use quasar_voxel::AIR;
use quasar_voxel_world::structure::Structure;
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;
use voxel_blocks::content::Content;
use voxel_blocks::session::Session;
use voxel_blocks::settings::Settings;

fn ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

fn p99(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * 0.99) as usize]
}

/// The tall world's blocks in `[0, 48)` x `[0, top)` x `[0, 48)`.
fn region() -> Structure {
    let world = Session::of(Settings {
        tall: true,
        seed: 0xb10c,
        radius: 2,
        ..Settings::default()
    });
    let mut s = Structure::new("region");
    let catalog = &world.rules.content.catalog;
    for y in 0..world.rules.top() {
        for z in 0..48 {
            for x in 0..48 {
                let id = world
                    .volume()
                    .get(world.rules.ch.block, IVec3::new(x, y, z));
                if id != AIR {
                    s.set([x, y, z], Some(&catalog.get(id).unwrap().name))
                        .unwrap();
                }
            }
        }
    }
    s
}

fn frame(bench: &mut Workbench, editor: &mut Editor, input: &UiInput) -> f64 {
    let started = Instant::now();
    bench.update(
        editor,
        input,
        Rect::new(0.0, 0.0, 1600.0, 960.0),
        1.0,
        &MonospaceMeasure,
        1.0 / 60.0,
    );
    ms(started)
}

#[test]
#[ignore = "stress run: a few seconds, longer to build"]
fn a_very_large_region_stays_interactive_in_the_editor() {
    let started = Instant::now();
    let structure = region();
    let cells = structure.len();
    let text = structure.to_json();
    println!(
        "region cells={cells} json_mb={:.1} export_ms={:.0}",
        text.len() as f64 / 1048576.0,
        ms(started)
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("structures")).unwrap();
    std::fs::write(dir.path().join("structures/region.structure.json"), &text).unwrap();
    drop(text);

    let mut editor = Editor::new(Scene::new("stress"), Arc::new(OpenSchema), dir.path()).unwrap();
    let blocks: Vec<String> = Content::new().catalog.defs()[1..]
        .iter()
        .map(|d| d.name.clone())
        .collect();
    editor.add_plugin(VoxelPlugin::with_blocks(blocks)).unwrap();
    let started = Instant::now();
    editor
        .perform(ActionRequest::new(
            "doc.open",
            json!({"path": "structures/region.structure.json"}),
        ))
        .unwrap();
    let open_ms = ms(started);
    editor
        .perform(ActionRequest::new(
            "tool.select",
            json!({"tool": "voxel.place"}),
        ))
        .unwrap();

    let mut bench = Workbench::default();
    let first_frame_ms = frame(&mut bench, &mut editor, &UiInput::default());
    let view = bench.view(&editor).expect("a viewport");
    let input = UiInput {
        pointer: Some(Vec2::new(700.0, 400.0)),
        ..UiInput::default()
    };
    let frames: Vec<f64> = (0..60)
        .map(|_| frame(&mut bench, &mut editor, &input))
        .collect();
    let mut paint = Vec::new();
    let mut drawn = 0;
    for _ in 0..20 {
        let started = Instant::now();
        let p = bench.tool_paint(&editor, &view);
        paint.push(ms(started));
        drawn = p
            .iter()
            .filter(|p| matches!(p, quasar_editor::view::ViewPaint::Solid { .. }))
            .count();
    }

    // Single-block edits on top of the region, each undone, and the
    // tool's paint right after one (it finds the surface again).
    let (mut place, mut undo, mut repaint) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..50 {
        let cell = [i % 48, 370, (i * 7) % 48];
        let started = Instant::now();
        editor
            .perform(ActionRequest::new(
                "voxel.place",
                json!({"cell": cell, "block": "stone"}),
            ))
            .unwrap();
        place.push(ms(started));
        let started = Instant::now();
        std::hint::black_box(bench.tool_paint(&editor, &view));
        repaint.push(ms(started));
        let started = Instant::now();
        editor
            .perform(ActionRequest::new("undo", json!({})))
            .unwrap();
        undo.push(ms(started));
    }
    let started = Instant::now();
    editor
        .perform(ActionRequest::new(
            "voxel.fill",
            json!({"from": [0, 300, 0], "to": [15, 315, 15], "block": "planks"}),
        ))
        .unwrap();
    let fill_ms = ms(started);
    let started = Instant::now();
    editor
        .perform(ActionRequest::new("doc.save", json!({})))
        .unwrap();
    let save_ms = ms(started);

    let surface = surface_cells(&structure);
    let (frame_p99, paint_p99, place_p99, undo_p99, repaint_p99) =
        (p99(frames), p99(paint), p99(place), p99(undo), p99(repaint));
    println!(
        "editor open_ms={open_ms:.0} first_frame_ms={first_frame_ms:.1} frame_p99_ms={frame_p99:.2} \
         paint_p99_ms={paint_p99:.2} drawn={drawn} surface={surface} place_p99_ms={place_p99:.2} \
         undo_p99_ms={undo_p99:.2} repaint_after_edit_p99_ms={repaint_p99:.1} fill_4096_ms={fill_ms:.1} save_ms={save_ms:.0}"
    );
    if let Some(dir) = std::env::var_os("QUASAR_TOUR_DIR") {
        // What the window shows: the region from outside, every block.
        editor
            .perform(ActionRequest::new(
                "camera.set",
                json!({"camera": {"mode": "three_d", "target": [24.0, 90.0, 24.0], "yaw": 0.7, "pitch": 0.45, "distance": 170.0}}),
            ))
            .unwrap();
        let path = std::path::Path::new(&dir).join("voxel-region.png");
        let started = Instant::now();
        quasar_editor::gui::workbench_screenshot(&editor, (1600, 960), &path, &Default::default())
            .unwrap();
        println!("screenshot={} ms={:.0}", path.display(), ms(started));
    }
    assert_eq!(drawn, surface, "every surface block is drawn");
    assert!(place_p99 < 5.0 && undo_p99 < 5.0, "edits stay interactive");
    assert!(
        frame_p99 < 16.7 && paint_p99 < 16.7 && repaint_p99 < 16.7,
        "60 fps with the region open and while editing it"
    );
}

/// The whole tall world, edited in place: 384 blocks high, with the light
/// and the ground of the game.
#[test]
#[ignore = "stress run: a few seconds, longer to build"]
fn a_full_height_world_is_edited_smoothly() {
    let dir = tempfile::tempdir().unwrap();
    let scene = include_str!("../scenes/main.scene.json")
        .replace("\"classic\"", "\"mountains\"")
        .replace("\"height\": 80", "\"height\": 384");
    let scene = Scene::from_text(&scene).unwrap();
    let mut editor = Editor::new(scene, Arc::new(OpenSchema), dir.path()).unwrap();
    editor.set_extension(GameApp(Arc::new(|| {
        let mut app = quasar_runtime::App::new();
        app.add_plugins(voxel_blocks::game::VoxelBlocks::default().unseen());
        app
    })));
    editor.add_plugin(VoxelPlugin::default()).unwrap();
    let mut act = |name: &str, args: serde_json::Value| {
        let started = Instant::now();
        let done = editor.perform(ActionRequest::new(name, args));
        (done.unwrap_or_else(|e| panic!("{name}: {e}")), ms(started))
    };
    let (_, open_ms) = act("voxel.open", json!({}));

    // Around one place, as people build. The first edit of an area loads it.
    let ground = json!({"origin": [24.5, 383, 24.5], "direction": [0, -1, 0]});
    let (hit, first_ms) = act("voxel.inspect", ground);
    let y = hit["cell"][1].as_i64().unwrap();
    assert!(y > 40, "{hit}");
    let (mut place, mut undo, mut sculpt, mut back) = (vec![], vec![], vec![], vec![]);
    act(
        "voxel.sculpt",
        json!({"center": [24, y, 24], "radius": 24, "mode": "paint", "block": "grass"}),
    );
    for i in 0..60_i64 {
        let cell = [10 + i * 5 % 28, y + 2 + i % 3, 10 + i * 11 % 28];
        place.push(act("voxel.place", json!({"cell": cell, "block": "lamp"})).1);
        undo.push(act("undo", json!({})).1);
    }
    for i in 0..12_i64 {
        let mode = ["add", "remove", "smooth"][i as usize % 3];
        let at = [14 + i * 2, y, 30 - i];
        let brush = json!({"center": at, "radius": 5, "mode": mode, "block": "stone"});
        sculpt.push(act("voxel.sculpt", brush).1);
        back.push(act("undo", json!({})).1);
    }
    // From the bottom to the top of the world.
    let shaft = json!({"from": [20, 1, 20], "to": [23, 380, 23], "air": true});
    let (dug, shaft_ms) = act("voxel.fill", shaft);
    assert!(dug["changed"].as_u64().unwrap() > 500, "{dug}");
    let (_, shaft_undo_ms) = act("undo", json!({}));
    let (_, save_ms) = act("doc.save", json!({}));
    let (place_p99, undo_p99, sculpt_p99, back_p99) =
        (p99(place), p99(undo), p99(sculpt), p99(back));
    println!(
        "world open_ms={open_ms:.0} first_look_ms={first_ms:.0} place_p99_ms={place_p99:.2} undo_p99_ms={undo_p99:.2} \
         sculpt_p99_ms={sculpt_p99:.1} sculpt_undo_p99_ms={back_p99:.1} shaft_ms={shaft_ms:.1} shaft_undo_ms={shaft_undo_ms:.1} save_ms={save_ms:.1}"
    );
    assert!(place_p99 < 5.0 && undo_p99 < 5.0, "one block at once");
    assert!(
        sculpt_p99 < 16.7 && back_p99 < 16.7,
        "a stroke within a frame"
    );
    assert!(shaft_ms < 100.0 && shaft_undo_ms < 100.0);
}

/// Cells with at least one open face.
fn surface_cells(s: &Structure) -> usize {
    s.cells()
        .filter(|(c, _)| {
            [
                [1, 0, 0],
                [-1, 0, 0],
                [0, 1, 0],
                [0, -1, 0],
                [0, 0, 1],
                [0, 0, -1],
            ]
            .iter()
            .any(|d| s.get([c[0] + d[0], c[1] + d[1], c[2] + d[2]]).is_none())
        })
        .count()
}
