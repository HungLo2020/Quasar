//! What happens to things in water.
use crate::Transform;
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use serde::{Deserialize, Serialize};

/// Notices the liquid it is in, and floats on it or sinks.
///
/// With a [`Body`](crate::physics::Body) or
/// [`Character`](crate::physics::Character) it is lifted and slowed down by
/// what it is in, and carried along where that flows. A character swims up
/// and down with [`swim`](crate::physics::Character::swim).
///
/// ```
/// use quasar_components::{Floats, InLiquid, physics::Character};
/// use quasar_ecs::prelude::*;
/// /// Swims up while it is under water.
/// fn swim(mut heroes: Query<(&mut Character, &InLiquid), With<Floats>>) {
///     for (mut hero, water) in &mut heroes {
///         hero.swim = if water.depth > 0.6 { 2.0 } else { 0.0 };
///     }
/// }
/// # let _ = swim;
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, InLiquid)]
#[serde(default)]
pub struct Floats {
    /// How heavy it is for its size. It floats on what is denser: water is
    /// 1, wood 0.6, a person 0.95, a stone 2.5. With 0 it is not moved, only
    /// told.
    pub density: f32,
    /// How wide and high it is. 0 takes the size of its `Collider`, `Mesh` or
    /// `Sprite`. A model file without a collider counts as 1 wide and high.
    pub size: [f32; 2],
}

impl Default for Floats {
    fn default() -> Self {
        Self {
            density: 0.95,
            size: [0.0; 2],
        }
    }
}

impl Floats {
    pub fn new(density: f32) -> Self {
        Self {
            density,
            ..Self::default()
        }
    }
}

/// The liquid that something which [`Floats`] is in, updated every tick.
///
/// The liquids of tile maps and [`Water`](crate::Water) are found by the game
/// systems. A game that keeps
/// its liquids elsewhere, such as in blocks, fills this in by itself.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct InLiquid {
    /// What it is called in the file of liquids, or nothing.
    pub liquid: String,
    /// How much of it is in the liquid, from 0 to 1.
    pub depth: f32,
    /// How heavy the liquid is.
    pub density: f32,
    /// How much it slows things down, a second.
    pub drag: f32,
    /// How fast it flows, in the world.
    pub flow: Vec3,
    /// Where the liquid pushes up, from the middle of what is in it: away
    /// from the middle, this turns it.
    pub lever: Vec3,
}

/// Something that [`Floats`] came into a liquid or left it.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct LiquidTouched {
    pub entity: Entity,
    pub liquid: String,
    /// It came in; otherwise it left.
    pub entered: bool,
}

impl InLiquid {
    /// How much of its weight the liquid takes, and how much the liquid
    /// slows it down.
    pub fn forces(&self, floats: &Floats) -> (f32, f32) {
        if floats.density <= 0.0 || self.depth <= 0.0 {
            return (0.0, 0.0);
        }
        let lift = self.depth * self.density / floats.density;
        (lift.clamp(0.0, 10.0), (self.depth * self.drag).max(0.0))
    }
}
