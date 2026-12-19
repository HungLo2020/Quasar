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
//! Nothing here draws: the scene's `Camera`, `Mesh`, `Light` and `Text`
//! components are drawn by Quasar's standard renderer, which the plugin
//! adds (see [`render`]), so the game window and the editor's viewport show
//! the same thing.
use quasar::prelude::*;
use quasar::scene::{DirAssets, Scene};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub mod render;

/// Turns an entity about the vertical axis.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spin {
    /// Radians per second.
    pub speed: f32,
}

/// Something the player can pick up.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pickup {
    /// Points it is worth.
    pub points: u32,
    /// Colour as linear RGB.
    pub color: [f32; 3],
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            points: 10,
            color: [1.0, 0.8, 0.2],
        }
    }
}

/// The game: its components, registered so scenes and the editor know
/// them, and its systems.
#[derive(Clone)]
pub struct HelloGame;

impl Plugin for HelloGame {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin::default())
            .register_component::<Spin>()
            .register_component::<Pickup>()
            .add_systems(FixedTick, spin);
        render::add_renderer(app, assets_dir());
        let mut registry = app.world_mut().resource_mut::<TypeRegistry>();
        registry.with_default::<Spin>();
        registry.with_default::<Pickup>();
        registry.with_default::<Transform>();
    }
}

fn spin(clock: Res<Clock>, mut q: Query<(&Spin, &mut Transform)>) {
    let dt = clock.step_duration().as_secs_f32();
    for (spin, mut t) in &mut q {
        t.rotation *= quasar::math::Quat::from_rotation_y(spin.speed * dt);
    }
}

/// The asset folder: `assets` in the working directory (a shipped game),
/// else the project's (`cargo run` from anywhere).
pub fn assets_dir() -> std::path::PathBuf {
    let here = Path::new("assets");
    if here.is_dir() {
        return here.to_path_buf();
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets")
}

/// Builds the game's app with `scene` loaded.
pub fn app_with_scene(scene: &Scene, assets: &Path) -> Result<App, String> {
    let mut app = App::new();
    app.add_plugins(HelloGame);
    quasar::scene::ecs::instantiate(app.world_mut(), scene, &DirAssets(assets.into()))
        .map_err(|e| e.to_string())?;
    Ok(app)
}
