//! Light and darkness in 2D scenes.
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Makes a 2D scene dark where no light falls. There is one for the whole
/// scene, on any entity; without it everything is fully lit.
///
/// Light comes from [`Light2d`]s, from daylight, and from tiles with the
/// property `light`, a color such as `#ffaa55` (`light_strength` makes them
/// brighter or dimmer).
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting2d {
    /// The light that is everywhere, as linear RGB.
    pub ambient: [f32; 3],
    /// The light of the sky. With a [`TileMap`](crate::TileMap) it falls
    /// where no tile is, not even one of a background wall, and shines a
    /// little way in from there. Ladders, platforms and tiles with the
    /// property `see_through` let it pass.
    pub daylight: [f32; 3],
    /// Deeper than this height in the world there is no daylight, also where
    /// no tile is.
    pub underground: f32,
    /// How many tiles daylight and the light of tiles reach into the dark.
    pub reach: f32,
    /// How far the light of a [`Light2d`] with sharp shadows gets into what
    /// stops it, in world units, so that walls can be seen.
    pub wall_depth: f32,
    /// Draws light in squares of this size in world units, for pixel art;
    /// 0 for smooth light.
    pub pixel: f32,
    /// The brightest that lights can make a place together. At 1 a picture is
    /// never brighter than it was painted; more lets lamps glare.
    pub brightest: f32,
    /// How many steps of brightness there are from dark to light; 0 for
    /// smooth light.
    pub levels: u32,
}

impl Default for Lighting2d {
    fn default() -> Self {
        Self {
            ambient: [0.1; 3],
            daylight: [0.9; 3],
            underground: -1.0e9,
            reach: 16.0,
            wall_depth: 0.5,
            pixel: 0.0,
            brightest: 1.25,
            levels: 0,
        }
    }
}

/// What walls do to a [`Light2d`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightWalls {
    /// It spreads through the open places of a tile map, also around
    /// corners, and only a little into solid tiles. Without a tile map
    /// nothing stops it.
    #[default]
    Around,
    /// Solid tiles and [`BlocksLight`] throw sharp shadows.
    Shadows,
    /// Nothing stops it.
    Through,
}

/// A light in a 2D scene that has [`Lighting2d`]: a torch, a lamp, a glowing
/// mushroom.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Light2d {
    /// Linear RGB.
    pub color: [f32; 3],
    pub intensity: f32,
    /// How far it reaches, in world units.
    pub range: f32,
    pub walls: LightWalls,
    /// For `shadows`: how soft their edges are, from 0 to 1.
    pub softness: f32,
    /// For `shadows` and `through`: how wide its beam is in degrees, around
    /// the entity's own X direction. 360 shines every way.
    pub angle: f32,
    /// How much it flickers, from 0 to 1.
    pub flicker: f32,
    /// How often it flickers, in times a second.
    pub flicker_speed: f32,
}

impl Default for Light2d {
    fn default() -> Self {
        Self {
            color: [1.0, 0.85, 0.6],
            intensity: 1.0,
            range: 8.0,
            walls: LightWalls::Around,
            softness: 0.1,
            angle: 360.0,
            flicker: 0.0,
            flicker_speed: 8.0,
        }
    }
}

impl Light2d {
    /// How bright it is `seconds` after the game started. Lights with
    /// different `seed`s flicker each in their own way.
    pub fn brightness(&self, seconds: f32, seed: u32) -> f32 {
        let strength = self.intensity.max(0.0);
        if self.flicker <= 0.0 {
            return strength;
        }
        // Three waves that are never in step look random enough.
        let own = (seed.wrapping_mul(0x9e37_79b9) >> 16) as f32 / 1000.0;
        let t = seconds * self.flicker_speed * std::f32::consts::TAU + own;
        let wave = (t.sin() + (t * 0.61 + own).sin() + (t * 1.73 + own * 2.0).sin()) / 6.0 + 0.5;
        strength * (1.0 - self.flicker.min(1.0) * wave)
    }
}

/// Throws shadows in the light of [`Light2d`]s with sharp shadows: a crate, a
/// door, a creature.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlocksLight {
    /// The size of the box around the entity that light doesn't pass. Zero is
    /// the size of its [`Sprite`](crate::Sprite).
    pub size: [f32; 2],
}
