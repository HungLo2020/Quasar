//! The editor-hello game: loads the main scene and shows it in a window.
//! With `--ticks N` it runs headless for N ticks instead (and with
//! `--screenshot PNG` draws the result offscreen); with `--remote ADDR` it
//! runs in real time under remote control until a `quit` request (how the
//! editor plays it as a separate process).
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
    let headless = value("--ticks").is_some() || value("--screenshot").is_some();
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
    if !headless {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "editor-hello".into(),
            application_id: "editor-hello".into(),
            size: (1280, 720),
            ..Default::default()
        });
        match quasar::runtime::run_windowed(app, config) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("editor-hello: {e}");
                std::process::exit(1);
            }
        }
    }
    app.startup();
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
    if let Some(path) = value("--screenshot") {
        let size = (960, 540);
        let rgba = editor_hello::render::screenshot(&mut app, size).expect("render");
        quasar::frame::Image::new(size.0, size.1, rgba)
            .and_then(|image| image.write_png(path))
            .expect("write the screenshot");
        println!("wrote {path}");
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
