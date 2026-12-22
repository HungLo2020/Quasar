//! editor-hello: the smallest game made from Quasar's project template.
//!
//! The game is a library exporting one plugin, [`HelloGame`], which both the
//! game binary (`src/main.rs`) and the editor binary (`../editor`) use. The
//! game crate never depends on the editor, so a release build of the game
//! contains none of it.
//!
//! ```sh
//! cargo run -p editor-hello                        # the game, in a window
//! cargo run -p editor-hello -- --ticks 40          # the game, headless
//! cargo run -p editor-hello-editor -- show         # the editor's CLI
//! cargo run -p editor-hello-editor                 # the editor window
//! cargo run -p editor-hello -- --screenshot shot.png  # one frame, offscreen
//! ```
//!
//! Components live in `src/components/` and systems in `src/systems/`,
//! one per file; the editor's Code menu (or the `code.component.new`,
//! `code.system.new` and `code.field.add` actions) writes new ones there
//! and keeps each folder's `mod.rs` list up to date.
//!
//! Nothing here draws: the scene's `Camera`, `Mesh`, `Light` and `Text`
//! components are drawn by Quasar's standard renderer, which the plugin
//! adds (see [`render`]), so the game window and the editor's viewport show
//! the same thing. Physics and sound are plugins too: take out what the
//! game does not use, here and in `Cargo.toml`, for a faster build.
use quasar::prelude::*;
use quasar::scene::{DirAssets, Scene};
use std::path::Path;

pub mod components;
pub mod render;
pub mod systems;

pub use components::{Pickup, Spin};

/// The game: its components, registered so scenes and the editor know
/// them, and its systems.
#[derive(Clone)]
pub struct HelloGame;

impl Plugin for HelloGame {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin::default());
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .with_default::<Transform>();
        // The game moves on 60 times a second; drawing is as fast as the
        // screen, and smooth in between.
        app.set_clock(Clock::new(TICKS_PER_SECOND, 8));
        render::add_renderer(app, assets_dir());
        // `Body`, `Collider`, `Character`... and `Sound`.
        app.add_plugins((PhysicsPlugin::three_d(), SoundPlugin));
        components::register(app);
        systems::register(app);
    }
}

/// How often the game's systems in `FixedTick` run.
pub const TICKS_PER_SECOND: f64 = 60.0;

/// The folder with the game's `scenes` and `assets`: beside the program in
/// a finished build, else the project's.
pub fn root() -> std::path::PathBuf {
    quasar::runtime::game_dir(MAIN_SCENE, concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
}

/// The scene the game starts with, inside [`root`]: `main_scene` in
/// `quasar.toml`.
pub const MAIN_SCENE: &str = quasar::runtime::main_scene(include_str!("../../quasar.toml"));

/// The asset folder.
pub fn assets_dir() -> std::path::PathBuf {
    root().join("assets")
}

/// Builds the game's app with `scene` loaded.
pub fn app_with_scene(scene: &Scene, assets: &Path) -> Result<App, String> {
    let mut app = App::new();
    app.add_plugins(HelloGame);
    quasar::scene::ecs::instantiate(app.world_mut(), scene, &DirAssets(assets.into()))
        .map_err(|e| e.to_string())?;
    Ok(app)
}
