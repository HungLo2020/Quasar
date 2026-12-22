//! What makes `quasar-components` work in a game: the plugins that move
//! bodies, play sounds and run the on-screen UI.
//!
//! The components are plain data; the crates that do the work
//! (`quasar-physics`, `quasar-audio`, `quasar-ui`) know nothing of entities.
//! This crate joins the two on `quasar-runtime`. Each part has a feature:
//!
//! - `check`: `check::SideBySide` and `check::CheckPlugin`
//! - `content`: `content::ContentPlugin`
//! - `multiplayer`: `multiplayer::MultiplayerPlugin`
//! - `physics-2d`, `physics-3d`: `physics::PhysicsPlugin`
//! - `saves`: `saves::SavesPlugin`
//! - `scenes`: `scenes::ScenesPlugin`
//! - `sound` (heard with `sound-device`): `sound::SoundPlugin`
//! - `navigation` (with a physics part): `navigation::NavigationPlugin`
//! - `building` (with a physics part): `building::BuildPlugin`
//! - `particles`: `particles::ParticlePlugin`, which the standard renderer
//!   adds by itself
//! - `sprites`: `sprites::SpritePlugin`, which the standard renderer adds by
//!   itself
//! - `tilemap`: `tilemap::TileMapPlugin`, which the physics and render plugins
//!   add by themselves
//! - `ui`: `ui::UiPlugin`, drawn by `quasar-render-graph`'s standard renderer
//! - `voxel`: `voxel::VoxelPlugin`

#[cfg(all(
    feature = "building",
    any(feature = "physics-2d", feature = "physics-3d")
))]
pub mod building;
#[cfg(feature = "check")]
pub mod check;
#[cfg(feature = "content")]
pub mod content;
#[cfg(any(feature = "particles", feature = "sprites", feature = "building"))]
mod files;
#[cfg(feature = "multiplayer")]
pub mod multiplayer;
#[cfg(all(
    feature = "navigation",
    any(feature = "physics-2d", feature = "physics-3d")
))]
pub mod navigation;
#[cfg(feature = "particles")]
pub mod particles;
#[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
pub mod physics;
#[cfg(feature = "saves")]
pub mod saves;
#[cfg(feature = "scenes")]
pub mod scenes;
#[cfg(feature = "sound")]
pub mod sound;
#[cfg(feature = "sprites")]
pub mod sprites;
#[cfg(feature = "tilemap")]
pub mod tilemap;
#[cfg(feature = "ui")]
pub mod ui;
#[cfg(feature = "voxel")]
pub mod voxel;
