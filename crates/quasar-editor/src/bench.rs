//! The editor's own performance checks (`<editor> bench`), one per target
//! in the design doc. Each prints `key=value` metrics that
//! `tools/check_budgets.py` compares with `examples/editor-hello/budgets.json`.
//!
//! Everything here runs headless on the CPU: the same [`Workbench`] the
//! window shows, driven by synthetic input. What it measures:
//!
//! | Metric | Target | How |
//! | --- | --- | --- |
//! | `action_p99_ms`, `undo_p99_ms` | under 1 ms | `transform.translate` then `undo` on one node of a 10,000-node scene |
//! | `field_p99_ms` | under 1 ms | one field of that node, as the inspector sets it while a value is dragged |
//! | `tree_frame_p99_ms` | 60 fps (16.7 ms) | workbench frames scrolling the scene tree of a 100,000-node scene |
//! | `first_frame_ms` | under 1.5 s | making the editor on a 10,000-node scene and its first workbench frame |
//! | `idle_frame_ms`, `idle_redraws` | near zero, 0 | 300 workbench frames with no input, counted through [`RedrawGate`] |
//! | `overlay_ms` | under 1 ms | building the viewport overlays (grid, links, markers, gizmo, tool paint) for 1,000 shown nodes |
//! | `everything_ms` | under 1 s | the slowest of: select all, move, duplicate, delete and their undos, for every node of a 10,000-node scene, each with the frame and overlays after it |
//! | `play_enter_ms` | under 200 ms | `play` on a 10,000-node scene, slowest of three (only when the editor has a play host) |
//!
//! The window adds GPU work on top of these; it draws only when
//! [`RedrawGate`] says something changed, so an idle window draws nothing.
//! Relinking after a game change is measured by `tools/editor_relink.py`.
use crate::workbench::{RedrawGate, Workbench};
use crate::{ActionRequest, EditCommand, Editor};
use quasar_profile::Distribution;
use quasar_scene::{Node, Scene};
use quasar_ui::{MonospaceMeasure, Rect, UiInput, Vec2};
use serde_json::json;
use std::time::Instant;

/// A scene of `n` nodes: groups of 100 under `group_<g>`, each with a
/// Transform spread over the ground plane.
pub fn scene(n: usize) -> Scene {
    let mut scene = Scene::new("bench");
    let transform = |i: usize| {
        let (x, z) = ((i % 100) as f32 * 2.0, (i / 100) as f32 * 2.0);
        json!({"translation": [x, 0.0, z], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]})
    };
    for i in 0..n {
        let group = i / 100;
        let mut node = Node {
            id: if i % 100 == 0 {
                format!("group_{group}")
            } else {
                format!("node_{i}")
            },
            name: String::new(),
            ..Node::default()
        };
        if i % 100 != 0 {
            node.parent = Some(format!("group_{group}"));
        }
        node.components.insert("Transform".into(), transform(i));
        scene.nodes.push(node);
    }
    scene
}

/// Microseconds as milliseconds, to the microsecond.
fn ms(micros: f64) -> f64 {
    micros.round() / 1000.0
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let started = Instant::now();
    let out = f();
    (out, started.elapsed().as_secs_f64() * 1e6)
}

fn frame(bench: &mut Workbench, editor: &mut Editor, input: &UiInput) -> f64 {
    timed(|| {
        bench.update(
            editor,
            input,
            Rect::new(0.0, 0.0, 1600.0, 960.0),
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
        );
    })
    .1
}

/// The metrics, as `(key, value)` in print order. `make` makes an editor
/// on a scene the way the command line does (schema, play host, plugins).
pub fn run(make: &dyn Fn(Scene) -> Result<Editor, String>) -> Result<Vec<(String, f64)>, String> {
    let mut out = Vec::new();
    let mut put = |k: &str, v: f64| out.push((k.to_owned(), v));

    // Opening: the editor and its first frame.
    let big = scene(10_000);
    let (made, open) = timed(|| -> Result<(Editor, Workbench), String> {
        let mut editor = make(big)?;
        let mut bench = Workbench::default();
        frame(&mut bench, &mut editor, &UiInput::default());
        Ok((editor, bench))
    });
    let (mut editor, mut bench) = made?;
    put("first_frame_ms", ms(open));

    // One action and its undo.
    let (mut act, mut undo, mut field) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..400 {
        let id = format!("node_{}", 1 + (i * 37) % 9_999);
        let id = if id.ends_with("00") {
            "node_1".into()
        } else {
            id
        };
        let request = ActionRequest::new(
            "transform.translate",
            json!({"ids": [&id], "delta": [0.5, 0.0, 0.0]}),
        );
        let (r, t) = timed(|| editor.perform(request));
        r?;
        act.push(t);
        let (r, t) = timed(|| editor.perform(ActionRequest::new("undo", json!({}))));
        r?;
        undo.push(t);
        let command = EditCommand::SetField {
            address: format!("{id}:Transform.translation.0"),
            value: json!(i),
        };
        let (r, t) = timed(|| editor.session_mut().try_out(Some(&command)));
        r.map_err(|e| e.to_string())?;
        field.push(t);
    }
    let p99 =
        |v: Vec<f64>| ms(Distribution::from_values(v.into_iter().map(|t| t as u64)).p99 as f64);
    put("action_p99_ms", p99(act));
    put("undo_p99_ms", p99(undo));
    put("field_p99_ms", p99(field));

    // Entering play (the game's own systems on a 10,000-node scene).
    // The slowest of three.
    if editor.play_host().is_some() {
        let mut worst = 0.0f64;
        for _ in 0..3 {
            let (r, t) = timed(|| editor.perform(ActionRequest::new("play", json!({}))));
            r?;
            worst = worst.max(t);
            editor.perform(ActionRequest::new("stop", json!({})))?;
        }
        put("play_enter_ms", ms(worst));
    }

    // Idle: no input, nothing should redraw after the first frames.
    let mut gate = RedrawGate::default();
    let idle = UiInput {
        pointer: Some(Vec2::new(800.0, 480.0)),
        ..UiInput::default()
    };
    let mut times = Vec::new();
    let mut redraws = 0u32;
    for i in 0..302 {
        times.push(frame(&mut bench, &mut editor, &idle));
        let draw = gate.should_draw(&bench, &editor, &idle);
        // The first two frames draw the window once.
        if i >= 2 && draw {
            redraws += 1;
        }
    }
    put("idle_frame_ms", p99(times));
    put("idle_redraws", f64::from(redraws));

    // Viewport overlays for 1,000 shown nodes with one selected.
    {
        let mut editor = make(scene(1_000))?;
        editor.perform(ActionRequest::new("select", json!({"ids": ["node_510"]})))?;
        let mut bench = Workbench::default();
        frame(&mut bench, &mut editor, &UiInput::default());
        let view = bench.view(&editor).ok_or("the layout has no viewport")?;
        let mut times = Vec::new();
        for _ in 0..200 {
            let (paint, t) = timed(|| {
                let world = bench.world(&editor);
                let mut paint = crate::view::ground_grid(&editor, &view);
                paint.extend(bench.overlay_paint(&editor, &view, &world));
                paint.extend(bench.tool_paint(&editor, &view));
                paint
            });
            std::hint::black_box(paint);
            times.push(t);
        }
        put("overlay_ms", p99(times));
    }

    // Doing something to everything in a 10,000-node scene.
    {
        let mut editor = make(scene(10_000))?;
        let mut bench = Workbench::default();
        frame(&mut bench, &mut editor, &UiInput::default());
        let mut worst = 0.0f64;
        for (action, args) in [
            ("select.all", json!({})),
            ("transform.translate", json!({"delta": [0.0, 1.0, 0.0]})),
            ("undo", json!({})),
            ("node.duplicate", json!({})),
            ("undo", json!({})),
            ("select.all", json!({})),
            ("node.delete", json!({})),
            ("undo", json!({})),
        ] {
            let (r, t) = timed(|| {
                let r = editor.perform(ActionRequest::new(action, args));
                frame(&mut bench, &mut editor, &UiInput::default());
                if let Some(view) = bench.view(&editor) {
                    let world = bench.world(&editor);
                    std::hint::black_box(crate::view::ground_grid(&editor, &view));
                    std::hint::black_box(bench.overlay_paint(&editor, &view, &world));
                }
                r
            });
            r?;
            worst = worst.max(t);
        }
        put("everything_ms", ms(worst));
    }

    // Scrolling the tree of a 100,000-node scene.
    {
        let mut editor = make(scene(100_000))?;
        let mut bench = Workbench::default();
        frame(&mut bench, &mut editor, &UiInput::default());
        let tree = bench.part("tree").ok_or("the layout has no scene tree")?;
        let at = Vec2::new(tree.x + tree.width * 0.5, tree.y + tree.height * 0.5);
        let mut times = Vec::new();
        for i in 0..240 {
            let input = UiInput {
                pointer: Some(at),
                scroll: Vec2::new(0.0, if i < 200 { -3.0 } else { 3.0 }),
                ..UiInput::default()
            };
            times.push(frame(&mut bench, &mut editor, &input));
        }
        put("tree_frame_p99_ms", p99(times));
    }

    Ok(out)
}
