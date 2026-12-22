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
//! - `machines`: `machines::MachinesPlugin`, for factories that go on while
//!   nobody is near.
//! - `values`: `values::ValuesPlugin`, for worlds that change bit by bit.
//! - `sky`: `sky::SkyPlugin`, for days and weather, which the standard
//!   renderer adds by itself
//! - `terrain`: `terrain::TerrainPlugin` with [`foliage`], which the physics and render
//!   plugins add by themselves
//! - `tilemap`: `tilemap::TileMapPlugin`, which the physics and render plugins
//!   add by themselves, and `follow::FollowCameraPlugin` for 2D cameras, which
//!   the standard renderer adds
//! - `ui`: `ui::UiPlugin`, drawn by `quasar-render-graph`'s standard renderer
//! - `voxel`: `voxel::VoxelPlugin`
//! - `water`: `water::WaterPlugin`, which the 3D physics and the render
//!   plugin add by themselves

#[cfg(all(
    feature = "building",
    any(feature = "physics-2d", feature = "physics-3d")
))]
pub mod building;
#[cfg(feature = "check")]
pub mod check;
#[cfg(feature = "content")]
pub mod content;
pub mod drafts;
#[cfg(any(feature = "terrain", feature = "values"))]
mod eye;
#[cfg(any(
    feature = "particles",
    feature = "sprites",
    feature = "building",
    feature = "sky",
    feature = "values",
    feature = "terrain",
    feature = "machines"
))]
mod files;
#[cfg(feature = "terrain")]
pub mod foliage;
#[cfg(feature = "tilemap")]
pub mod follow;
#[cfg(feature = "machines")]
pub mod machines;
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
#[cfg(feature = "sky")]
pub mod sky;
#[cfg(feature = "sound")]
pub mod sound;
#[cfg(feature = "sprites")]
pub mod sprites;
#[cfg(feature = "terrain")]
pub mod terrain;
#[cfg(feature = "tilemap")]
pub mod tilemap;
#[cfg(feature = "ui")]
pub mod ui;
#[cfg(feature = "values")]
pub mod values;
#[cfg(feature = "voxel")]
pub mod voxel;
#[cfg(feature = "water")]
pub mod water;

/// The world transform right now, from the entity's parents' own.
#[cfg(any(feature = "physics-2d", feature = "physics-3d", feature = "voxel"))]
pub(crate) fn global(
    world: &quasar_ecs::prelude::World,
    entity: quasar_ecs::prelude::Entity,
) -> quasar_math::Affine3A {
    let own = world
        .get::<quasar_components::Transform>(entity)
        .copied()
        .unwrap_or_default()
        .affine();
    match world.get::<quasar_ecs::prelude::ChildOf>(entity) {
        Some(parent) => global(world, parent.parent()) * own,
        None => own,
    }
}
