//! Plays the game in a window. Games are saved in the folder `save` beside
//! this example, or in the one after `--saves`.
use cellar_key::CellarKey;
use quasar::prelude::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.iter().position(|a| a == "--saves");
    let folder = folder.and_then(|at| args.get(at + 1)).cloned();
    let saves = folder.unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/save").into());
    let mut app = App::new();
    app.add_plugins(CellarKey {
        saves: saves.into(),
    });
    let config = quasar::app::AppConfig::for_window(quasar::window::WindowConfig {
        title: "Cellar Key".into(),
        application_id: "cellar-key".into(),
        size: (1280, 720),
        ..Default::default()
    });
    match quasar::runtime::run_windowed(app, config) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("cellar-key: {e}");
            std::process::exit(1);
        }
    }
}
