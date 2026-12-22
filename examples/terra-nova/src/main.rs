//! Plays the game in a window, or draws it to a file with
//! `--screenshot FILE.png` after `--ticks N`, with the planet as alive as
//! `--life 0.8` says, at `--hour 18`. `--saves FOLDER` keeps the game, and
//! `--measure fly` or `grow` tells how fast it is.
use quasar::prelude::*;
use terra_nova::TerraNova;

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("terra-nova: {e}");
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
    let number = |flag: &str| {
        let parse = |n: &String| n.parse().map_err(|_| format!("{flag} {n}: not a number"));
        value(flag).map(parse).transpose()
    };
    let mut app = terra_nova::app(TerraNova {
        saves: value("--saves").map(Into::into),
    })?;
    if let Some(what) = value("--measure") {
        terra_nova::measure::measure(app, what, number("--seconds")?.unwrap_or(10.0))?;
        return Ok(0);
    }
    app.startup();
    terra_nova::measure::set(&mut app, number("--life")?, number("--hour")?);
    let Some(path) = value("--screenshot") else {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "Terra Nova".into(),
            application_id: "terra-nova".into(),
            size: (1280, 720),
            ..Default::default()
        });
        return quasar::runtime::run_windowed(app, config).map_err(|e| e.to_string());
    };
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..number("--ticks")?.unwrap_or(60.0) as u32 {
        app.frame(tick);
    }
    let size = (1280, 720);
    let rgba = quasar::render_graph::standard::screenshot(&mut app, size)?;
    quasar::frame::Image::new(size.0, size.1, rgba)
        .and_then(|image| image.write_png(path))
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(0)
}
