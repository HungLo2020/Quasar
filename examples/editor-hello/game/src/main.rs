//! The editor-hello game: loads the main scene and shows it in a window.
//! `--help` lists what it can do without one: see [`HELP`].
use quasar::prelude::*;
use quasar::scene::Scene;
use std::path::PathBuf;

const HELP: &str = "\
Plays the game in a window. Options:
  --scene FILE       play another scene
  --ticks N          run N ticks without a window, print the result and quit
  --screenshot PNG   draw the scene to a file without a window (after --ticks)
  --remote ADDR      let a script, an AI agent or the editor watch and control
                     the game, for example --remote 127.0.0.1:7777
  --headless         no window (with --remote)
  --help             show this";

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("editor-hello: {e}");
            std::process::exit(1);
        }
    }
}

fn run() -> Result<i32, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(0);
            }
            "--headless" => {}
            "--scene" | "--ticks" | "--screenshot" | "--remote" => {
                rest.next().ok_or_else(|| format!("{arg} needs a value"))?;
            }
            _ => return Err(format!("unknown option {arg}\n{HELP}")),
        }
    }
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let scene_path = value("--scene")
        .map(PathBuf::from)
        .unwrap_or_else(|| editor_hello::root().join(editor_hello::MAIN_SCENE));
    // The editor sets QUASAR_HEADLESS when it plays without a window.
    let headless =
        args.iter().any(|a| a == "--headless") || std::env::var_os("QUASAR_HEADLESS").is_some();
    let offscreen = value("--ticks").is_some() || value("--screenshot").is_some();
    let ticks: u64 = match value("--ticks") {
        Some(n) => n
            .parse()
            .map_err(|_| format!("--ticks needs a number, not {n}"))?,
        None => 60,
    };
    let scene_error = |e: String| format!("{}: {e}", scene_path.display());
    let text = std::fs::read_to_string(&scene_path).map_err(|e| scene_error(e.to_string()))?;
    let scene = Scene::from_text(&text).map_err(|e| scene_error(e.to_string()))?;
    let mut app = editor_hello::app_with_scene(&scene, &editor_hello::assets_dir())?;
    if let Some(addr) = value("--remote") {
        app.add_plugins((
            quasar::tools::RemoteControlPlugin {
                listen: Some(addr.clone()),
                stdio: false,
            },
            quasar::scene::remote::SceneRemotePlugin,
            ReflectRemotePlugin,
        ));
    }
    if !offscreen && headless {
        return Ok(run_headless(app, HeadlessRun::default()));
    }
    if !offscreen {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "editor-hello".into(),
            application_id: "editor-hello".into(),
            size: (1280, 720),
            ..Default::default()
        });
        return quasar::runtime::run_windowed(app, config).map_err(|e| e.to_string());
    }
    app.startup();
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..ticks {
        app.frame(tick);
    }
    if let Some(path) = value("--screenshot") {
        let size = (960, 540);
        let rgba = editor_hello::render::screenshot(&mut app, size)?;
        quasar::frame::Image::new(size.0, size.1, rgba)
            .and_then(|image| image.write_png(path))
            .map_err(|e| format!("{path}: {e}"))?;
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
    Ok(0)
}
