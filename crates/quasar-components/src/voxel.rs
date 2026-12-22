//! Worlds of blocks.
//!
//! These are plain data. Quasar's own `VoxelPlugin` in `quasar-systems`
//! (umbrella feature `voxel-world`) loads and lights the blocks around the
//! player, the standard renderer draws them, and the physics plugin lets
//! things collide with them.
//!
//! ```
//! use quasar_components::voxel::{VoxelViewer, VoxelWorld};
//! # use quasar_ecs::prelude::*;
//! fn setup(mut commands: Commands) {
//!     commands.spawn(VoxelWorld {
//!         blocks: "blocks.toml".into(),
//!         terrain: "hills".into(),
//!         ..VoxelWorld::default()
//!     });
//!     // Blocks load around the camera, or around entities with this.
//!     commands.spawn(VoxelViewer::default());
//! }
//! # let _ = setup;
//! ```
use crate::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// A world made of blocks, as large as it needs to be: only what is near
/// the camera, or a [`VoxelViewer`], is loaded.
///
/// Its entity's transform places it, and its scale is the size of a block.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct VoxelWorld {
    /// The block file: a `.toml` in the asset folder that lists the blocks
    /// and how they look.
    pub blocks: String,
    /// What the ground is like: `flat`, `hills`, one that the game added,
    /// or empty for nothing at all.
    pub terrain: String,
    /// Another seed is another world.
    pub seed: u64,
    /// What was built in it: a `.json` in the asset folder, made by the
    /// editor or by the game. May be empty.
    pub changes: String,
    /// The height of the lowest blocks.
    pub bottom: i32,
    /// Blocks from bottom to top.
    pub height: u32,
    /// How far around the camera it is loaded, in chunks of 16 blocks.
    pub distance: u32,
    /// Whether light comes from the sky.
    pub sky: bool,
    /// The strength of that light: less at night.
    pub sky_brightness: f32,
    /// The brightness where no light reaches.
    pub darkness: f32,
    /// How much corners between blocks darken, 0 to 1.
    pub corner_shade: f32,
    /// Whether it casts shadows and others cast shadows on it.
    pub shadows: bool,
    /// Whether bodies and characters collide with it.
    pub solid: bool,
}

impl Default for VoxelWorld {
    fn default() -> Self {
        Self {
            blocks: String::new(),
            terrain: "flat".into(),
            seed: 0,
            changes: String::new(),
            bottom: -64,
            height: 192,
            distance: 8,
            sky: true,
            sky_brightness: 1.0,
            darkness: 0.06,
            corner_shade: 0.45,
            shadows: true,
            solid: true,
        }
    }
}

impl VoxelWorld {
    /// A flat world of the blocks in a file.
    pub fn new(blocks: impl Into<String>) -> Self {
        Self {
            blocks: blocks.into(),
            ..Self::default()
        }
    }

    /// With another kind of ground.
    pub fn with_terrain(mut self, terrain: impl Into<String>, seed: u64) -> Self {
        self.terrain = terrain.into();
        self.seed = seed;
        self
    }
}

/// Keeps the [`VoxelWorld`]s around this entity loaded. Without any in the
/// game, that is around the active camera; a server gives one to each
/// player.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct VoxelViewer {
    /// In chunks of 16 blocks; 0 takes the world's own distance.
    pub distance: u32,
}
