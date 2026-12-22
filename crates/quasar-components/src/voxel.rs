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
/// the camera, or a [`VoxelViewer`], is loaded. Or, with
/// [`whole`](Self::whole), a thing made of blocks: a ship, a vehicle, a
/// lift. A game can have any number of both at once.
///
/// Its entity's transform places it, and its scale is the size of a block.
///
/// A whole one with a [`Body`](crate::physics::Body) moves like anything
/// else with a body: it falls, flies, collides and rests. What it weighs
/// comes from its blocks. Its body may also be that of an entity above it,
/// or there may be none: then it is where its transform says.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct VoxelWorld {
    /// The block file: a `.toml` in the asset folder that lists the blocks
    /// and how they look. Empty for the table `blocks` of the game's content.
    pub blocks: String,
    /// What the ground is like: `flat`, `hills`, one that the game added,
    /// or empty for nothing at all.
    pub terrain: String,
    /// Another seed is another world.
    pub seed: u64,
    /// What was built in it: a `.json` in the asset folder, made by the
    /// editor or by the game. May be empty.
    pub changes: String,
    /// Whether all of it is always there, whoever is near, with no limit to
    /// its height. It has no terrain, and `bottom`, `height`, `distance` and
    /// `far` mean nothing. For what moves, or is small.
    pub whole: bool,
    /// Whether a [`whole`](Self::whole) one comes apart: blocks that nothing
    /// holds any more become an entity of their own, with a body like its.
    pub splits: bool,
    /// The height of the lowest blocks.
    pub bottom: i32,
    /// Blocks from bottom to top.
    pub height: u32,
    /// How far around the camera it is loaded, in chunks of 16 blocks.
    pub distance: u32,
    /// How much of the ground beyond that is seen from afar, without trees
    /// and buildings: 0 is none, and each step after that sees twice as
    /// far. The terrain has to know what it looks like from there.
    pub far: u32,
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
            whole: false,
            splits: false,
            bottom: -64,
            height: 192,
            distance: 8,
            far: 0,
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

    /// A thing made of the blocks in a file: [`whole`](Self::whole), empty
    /// at first, and it [comes apart](Self::splits).
    pub fn grid(blocks: impl Into<String>) -> Self {
        Self {
            terrain: String::new(),
            whole: true,
            splits: true,
            ..Self::new(blocks)
        }
    }

    /// How far one can see in it, in blocks: right for a camera's `far`, and
    /// for where fog hides everything.
    pub fn reach(&self) -> f32 {
        let loaded = (self.distance as f32 + 1.0) * 16.0;
        let far = match self.far.min(8) {
            0 => 0.0,
            // As far as the tiles of the coarsest step reach.
            n => 32.0 * (1u32 << n) as f32,
        };
        loaded.max(far)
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

/// Lines around some blocks: the one the player looks at, or what a tool
/// is about to change.
///
/// It belongs to the [`VoxelWorld`] on its entity, or on the one above it
/// in the scene; without one there, to all of them.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoxelOutline {
    /// The first and last block, both included.
    pub from: [i32; 3],
    pub to: [i32; 3],
    /// Red, green, blue and alpha, 0 to 1. With an alpha of 0 it is not
    /// drawn.
    pub color: [f32; 4],
}

impl Default for VoxelOutline {
    fn default() -> Self {
        Self {
            from: [0; 3],
            to: [0; 3],
            color: [0.02, 0.02, 0.02, 1.0],
        }
    }
}

impl VoxelOutline {
    /// Around one block.
    pub fn around(cell: [i32; 3]) -> Self {
        Self {
            from: cell,
            to: cell,
            ..Self::default()
        }
    }
}
