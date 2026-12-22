//! Plays the game in a window, or draws it to a file with
//! `--screenshot FILE.png` after `--ticks N`.
use quasar::prelude::*;

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("island-chase: {e}");
            std::process::exit(1);
        }
    }
}

fn run() -> Result<i32, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        let at = args.iter().position(|a| a == flag)?;
        args.get(at + 1)
    };
    let mut app = island_chase::app()?;
    let Some(path) = value("--screenshot") else {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "Island Chase".into(),
            application_id: "island-chase".into(),
            size: (1280, 720),
            ..Default::default()
        });
        return quasar::runtime::run_windowed(app, config).map_err(|e| e.to_string());
    };
    let ticks: u32 = value("--ticks").map_or(Ok(60), |n| {
        n.parse().map_err(|_| format!("--ticks {n}: not a number"))
    })?;
    app.startup();
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..ticks {
        app.frame(tick);
    }
    let size = (960, 540);
    let rgba = quasar::render_graph::standard::screenshot(&mut app, size)?;
    quasar::frame::Image::new(size.0, size.1, rgba)
        .and_then(|image| image.write_png(path))
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(0)
}
