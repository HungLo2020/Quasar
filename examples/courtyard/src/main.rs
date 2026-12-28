//! Opens the yard in a window, or draws it to a file with
//! `--screenshot FILE.png`, seen from `--from stairs`, `lever` or `guard`.
//! `--assets cooked` reads what `quasar-cook` made.
use quasar::assets::AssetFiles;
use quasar::prelude::*;

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("courtyard: {e}");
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
    let mut app = courtyard::app()?;
    if let Some(path) = value("--assets") {
        let files = AssetFiles::open(path).map_err(|e| e.to_string())?;
        app.world().resource::<AssetRoot>().set(files.source());
    }
    app.startup();
    if let Some(place) = value("--from") {
        courtyard::go(&mut app, place)?;
    }
    let Some(path) = value("--screenshot") else {
        let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
            title: "Courtyard".into(),
            application_id: "courtyard".into(),
            size: (1280, 720),
            ..Default::default()
        });
        return quasar::runtime::run_windowed(app, config).map_err(|e| e.to_string());
    };
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..60 {
        app.frame(tick);
    }
    let size = (1280, 720);
    let rgba = quasar::render_standard::screenshot(&mut app, size)?;
    quasar::frame::Image::new(size.0, size.1, rgba)
        .and_then(|image| image.write_png(path))
        .map_err(|e| format!("{path}: {e}"))?;
    Ok(0)
}
