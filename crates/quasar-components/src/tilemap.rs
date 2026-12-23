//! Maps made of tiles.
use crate::GlobalTransform;
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use serde::{Deserialize, Serialize};

/// Draws a tile map, with its top left corner at the entity.
///
/// Give the entity a [`Collider`](crate::physics::Collider) too and the
/// map's solid tiles stop what moves: those with a boolean property `solid`,
/// and every tile of a layer that has it.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct TileMap {
    /// A map in the asset folder: Tiled's `.tmj`, or `.tilemap.json`.
    pub map: String,
    /// How wide a tile is, in world units.
    pub tile_size: f32,
    /// The map's furthest layer is drawn at this layer, the next one a layer
    /// higher, and so on. A `Sprite` on the same layer as one of them is
    /// drawn among its tiles, and one on a higher layer in front of it.
    pub layer: i32,
    pub tint: [f32; 4],
    /// Blend between pixels instead of keeping them sharp.
    pub smooth: bool,
}

impl Default for TileMap {
    fn default() -> Self {
        Self {
            map: String::new(),
            tile_size: 1.0,
            layer: 0,
            tint: [1.0; 4],
            smooth: false,
        }
    }
}

impl TileMap {
    pub fn new(map: impl Into<String>) -> Self {
        Self {
            map: map.into(),
            ..Self::default()
        }
    }

    /// The tile that `point` in the world is in, for the map at `place`
    /// whose tiles are `shape` as high as wide (1 for square ones).
    pub fn tile_at(&self, place: &GlobalTransform, shape: f32, point: Vec3) -> (i32, i32) {
        let p = place.to_local(point) / f64::from(self.tile_size);
        (p.x.floor() as i32, (-p.y / f64::from(shape)).floor() as i32)
    }

    /// Where the middle of a tile is in the world. See
    /// [`tile_at`](Self::tile_at).
    pub fn middle_of(&self, place: &GlobalTransform, shape: f32, x: i32, y: i32) -> Vec3 {
        let size = f64::from(self.tile_size);
        let (x, y) = (f64::from(x) + 0.5, -(f64::from(y) + 0.5) * f64::from(shape));
        let turn = place.0.matrix3;
        let along = turn.x_axis.as_dvec3() * (x * size) + turn.y_axis.as_dvec3() * (y * size);
        (along + place.translation().as_dvec3()).as_vec3()
    }
}

/// Makes the [`TileMap`] on the same entity a world too big to keep in
/// memory. Its tiles come and go in square chunks around every
/// [`TileViewer`], are made by the game's own generator, and are saved once
/// they were changed.
///
/// The map's file still says which layers and tilesets there are. Tiles that
/// are in the file are laid over what the generator made, for places that
/// should always be there.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TileWorld {
    /// How many tiles wide and high the world is, to the right of and below
    /// the entity. 0 for a world without an end.
    pub size: [u32; 2],
    /// The name the game gave its generator, or nothing for a world with only
    /// the tiles in the map's file.
    pub generator: String,
    /// Given to the generator, which makes another world for each.
    pub seed: u64,
    /// The folder that changed chunks are saved in, one readable file for
    /// each. Without it, changes last until the game ends, and are part of
    /// the game's saves if it has any: leave it empty then.
    pub saves: String,
}

/// Keeps the tiles of every [`TileWorld`] around this entity loaded: put it
/// on players, and on whatever else has to have ground under it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TileViewer {
    /// How far, in tiles. More than the screen shows, so that new tiles are
    /// there before they are seen.
    pub range: u32,
}

impl Default for TileViewer {
    fn default() -> Self {
        Self { range: 96 }
    }
}
