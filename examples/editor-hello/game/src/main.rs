//! The editor-hello game: loads the main scene and runs it headless for
//! `--ticks` ticks, or, with `--remote ADDR`, in real time under remote
//! control until a `quit` request (how the editor plays it as a separate
//! process).
use quasar::prelude::*;
use quasar::scene::Scene;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let scene_path = value("--scene")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("scenes/main.scene.json"));
    let ticks: u64 = value("--ticks").and_then(|t| t.parse().ok()).unwrap_or(40);
    let text = std::fs::read_to_string(&scene_path).expect("read the scene");
    let scene = Scene::from_text(&text).expect("parse the scene");
    let mut app =
        editor_hello::app_with_scene(&scene, &root.join("assets")).expect("load the scene");
    if let Some(addr) = value("--remote") {
        app.add_plugins((
            quasar::tools::RemoteControlPlugin {
                listen: Some(addr.clone()),
                stdio: false,
            },
            quasar::scene::remote::SceneRemotePlugin,
        ));
        std::process::exit(run_headless(app, HeadlessRun::default()));
    }
    app.startup();
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
    let world = app.world_mut();
    let mut q = world.query::<(&quasar::scene::ecs::SceneId, &Transform)>();
    let mut rows: Vec<_> = q
        .iter(world)
        .map(|(id, t)| {
            format!(
                "{} yaw {:.3}",
                id.0,
                t.rotation.to_euler(quasar::math::EulerRot::YXZ).0
            )
        })
        .collect();
    rows.sort();
    println!("{} ticks", ticks);
    for row in rows {
        println!("  {row}");
    }
}
