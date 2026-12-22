//! What makes `quasar-components` work in a game: the plugins that move
//! bodies, play sounds and run the on-screen UI.
//!
//! The components are plain data; the crates that do the work
//! (`quasar-physics`, `quasar-audio`, `quasar-ui`) know nothing of entities.
//! This crate joins the two on `quasar-runtime`. Each part has a feature:
//!
//! - `physics-2d`, `physics-3d`: `physics::PhysicsPlugin`
//! - `sound` (heard with `sound-device`): `sound::SoundPlugin`
//! - `navigation` (with a physics part): `navigation::NavigationPlugin`
//! - `particles`: `particles::ParticlePlugin`, which the standard renderer
//!   adds by itself
//! - `sprites`: `sprites::SpritePlugin`, which the standard renderer adds by
//!   itself
//! - `tilemap`: `tilemap::TileMapPlugin`, which the physics and render plugins
//!   add by themselves
//! - `ui`: `ui::UiPlugin`, drawn by `quasar-render-graph`'s standard renderer

#[cfg(any(feature = "particles", feature = "sprites"))]
mod files;
#[cfg(all(
    feature = "navigation",
    any(feature = "physics-2d", feature = "physics-3d")
))]
pub mod navigation;
#[cfg(feature = "particles")]
pub mod particles;
#[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
pub mod physics;
#[cfg(feature = "sound")]
pub mod sound;
#[cfg(feature = "sprites")]
pub mod sprites;
#[cfg(feature = "tilemap")]
pub mod tilemap;
#[cfg(feature = "ui")]
pub mod ui;
