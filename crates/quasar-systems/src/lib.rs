//! What makes `quasar-components` work in a game: the plugins that move
//! bodies, play sounds and run the on-screen UI.
//!
//! The components are plain data; the crates that do the work
//! (`quasar-physics`, `quasar-audio`, `quasar-ui`) know nothing of entities.
//! This crate joins the two on `quasar-runtime`. Each part has a feature:
//!
//! - `physics-2d`, `physics-3d` or `sprites`: `aim::AimPlugin`, which the
//!   physics and the standard renderer add by themselves
//! - `content`: `content::ContentPlugin`
//! - `multiplayer`: `multiplayer::MultiplayerPlugin`
//! - `models`: `models::ModelPlugin`, which the standard renderer adds by
//!   itself
//! - `physics-2d`, `physics-3d`: `physics::PhysicsPlugin`
//! - `saves`: `saves::SavesPlugin`
//! - `scenes`: `scenes::ScenesPlugin`, and [`prefabs`]
//! - `sound` (heard with `sound-device`): `sound::SoundPlugin`
//! - `navigation` (with a physics part): `navigation::NavigationPlugin`
//! - `particles`: `particles::ParticlePlugin`, which the standard renderer
//!   adds by itself
//! - `sprites`: `sprites::SpritePlugin`, and `follow::FollowCameraPlugin` for
//!   2D cameras, which the standard renderer adds by itself
//! - `sky`: `sky::SkyPlugin`, for days and wind, which the standard
//!   renderer adds by itself
//! - `terrain`: `terrain::TerrainPlugin` with [`foliage`], which the physics and render
//!   plugins add by themselves
//! - `tilemap`: `tilemap::TileMapPlugin`, which the physics and render plugins
//!   add by themselves
//! - `ui`: `ui::UiPlugin`, drawn by `quasar-render-standard`
//! - `voxel`: `voxel::VoxelPlugin`
//! - `water`: `water::WaterPlugin`, which the 3D physics and the render
//!   plugin add by themselves

#[cfg(any(feature = "physics-2d", feature = "physics-3d", feature = "sprites"))]
pub mod aim;
#[cfg(feature = "sprites")]
pub mod animator;
#[cfg(feature = "behaviour-trees")]
pub mod behaviour_trees;
#[cfg(feature = "terrain")]
mod changes;
#[cfg(feature = "content")]
pub mod content;
#[cfg(any(
    feature = "behaviour-trees",
    feature = "particles",
    feature = "sprites",
    feature = "terrain",
    feature = "ui"
))]
mod files;
#[cfg(any(feature = "water", all(feature = "liquid", feature = "tilemap")))]
mod floats;
#[cfg(feature = "terrain")]
pub mod foliage;
#[cfg(any(feature = "sprites", feature = "tilemap"))]
pub mod follow;
#[cfg(feature = "models")]
pub mod models;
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
#[cfg(feature = "scenes")]
pub mod prefabs;
#[cfg(feature = "property-clips")]
pub mod property_clips;
#[cfg(all(feature = "models", feature = "physics-3d"))]
mod ragdolls;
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
#[cfg(feature = "voxel")]
pub mod voxel;
#[cfg(feature = "water")]
pub mod water;

/// The world transform right now, from the entity's parents' own.
#[cfg(any(
    feature = "physics-2d",
    feature = "physics-3d",
    feature = "sprites",
    feature = "tilemap",
    feature = "voxel"
))]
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
