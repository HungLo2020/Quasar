//! Opens the house in a window, or draws it to a file with
//! `--screenshot FILE.png`: from the place `--from room`, `floor`, `store` or
//! `terrace`, or past the `glass`, at `--hour 20`, and without the parts of the light in
//! `--without bounced,occlusion,screen,probes,edges`.
use quasar::prelude::*;

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("sunroom: {e}");
            std::process::exit(1);
        }
    }
}

fn run() -> Result<i32, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        let at = args.iter().position(|a| a == flag)?;
        args.get(at + 1).map(String::as_str)
    };
    let mut app = sunroom::app()?;
    app.startup();
    if let Some(place) = value("--from") {
        sunroom::go(&mut app, place)?;
    }
    if let Some(hour) = value("--hour") {
        let hour = hour
            .parse()
            .map_err(|_| format!("--hour {hour}: not a number"))?;
        sunroom::set_hour(&mut app, hour);
    }
    if let Some(parts) = value("--without") {
        *app.world_mut().resource_mut() = sunroom::Without::parse(parts)?;
    }
    let Some(path) = value("--screenshot") else {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "Sunroom".into(),
            application_id: "sunroom".into(),
            size: (1280, 720),
            ..Default::default()
        });
        return quasar::runtime::run_windowed(app, config).map_err(|e| e.to_string());
    };
    sunroom::settle(&mut app);
    let size = (1280, 720);
    let rgba = quasar::render_standard::screenshot(&mut app, size)?;
    quasar::frame::Image::new(size.0, size.1, rgba)
        .and_then(|image| image.write_png(path))
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(0)
}
