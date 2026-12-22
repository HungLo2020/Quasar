//! Plays the game in a window, draws it to a file with
//! `--screenshot FILE.png` after `--ticks N`, or measures it with
//! `--measure many`.
use quasar::prelude::*;

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("gearworks: {e}");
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
    let number = |flag: &str, or: u32| {
        value(flag).map_or(Ok(or), |n| {
            n.parse().map_err(|_| format!("{flag} {n}: not a number"))
        })
    };
    let mut app = gearworks::app(value("--saves").map(AsRef::as_ref))?;
    if let Some(what) = value("--measure") {
        let machines = number("--machines", 50_000)?;
        return gearworks::measure::measure(app, what, machines).map(|()| 0);
    }
    let Some(path) = value("--screenshot") else {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "Gearworks".into(),
            application_id: "gearworks".into(),
            size: (1280, 720),
            ..Default::default()
        });
        return quasar::runtime::run_windowed(app, config).map_err(|e| e.to_string());
    };
    let ticks = number("--ticks", 1200)?;
    app.startup();
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..ticks {
        app.frame(tick);
    }
    let size = (1280, 720);
    let rgba = quasar::render_graph::standard::screenshot(&mut app, size)?;
    quasar::frame::Image::new(size.0, size.1, rgba)
        .and_then(|image| image.write_png(path))
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(0)
}
