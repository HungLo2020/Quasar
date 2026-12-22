//! Seas, lakes and rivers.
use crate::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Water with waves: a sea without an end, a lake, or a river along points.
///
/// Its surface is at the height of the entity, whose transform can't turn or
/// scale it. What [`Floats`](crate::Floats) floats on it, and characters swim
/// in it.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Water {
    /// How wide (X) and deep (Z) a lake is, with the entity in its middle. 0
    /// is a sea without an end.
    pub size: [f32; 2],
    /// Makes it a river instead: places on its way down, from the entity,
    /// each with the river's width there as the fourth number.
    pub points: Vec<[f32; 4]>,
    /// How far down it goes. 0 has no bottom.
    pub depth: f32,
    /// What it colors things in it with.
    pub color: [f32; 3],
    /// The color of the water itself, where one can't see the ground.
    pub deep: [f32; 3],
    /// How far one can see into it.
    pub clear: f32,
    /// How high its waves are.
    pub waves: f32,
    /// How much higher they are for each unit a second of wind.
    pub wind: f32,
    /// From one crest to the next, for the longest waves.
    pub wave_length: f32,
    /// 1 is as fast as real waves of that length.
    pub wave_speed: f32,
    /// Where the waves go, and still water flows, in degrees: 0 is +X, 90 is
    /// +Z.
    pub direction: f32,
    /// How fast it flows, in units a second: along a river, or in
    /// `direction`. It carries what is in it.
    pub flow: f32,
    /// How much foam there is on shores and crests, from 0 to 1.
    pub foam: f32,
    /// What it is called, as [`InLiquid`](crate::InLiquid) tells.
    pub kind: String,
    /// How heavy it is. Water is 1.
    pub density: f32,
    /// How much it slows things down, a second.
    pub drag: f32,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            size: [0.0; 2],
            points: Vec::new(),
            depth: 0.0,
            color: [0.55, 0.85, 0.85],
            deep: [0.015, 0.09, 0.13],
            clear: 9.0,
            waves: 0.12,
            wind: 0.03,
            wave_length: 14.0,
            wave_speed: 1.0,
            direction: 25.0,
            flow: 0.0,
            foam: 0.5,
            kind: "water".into(),
            density: 1.0,
            drag: 2.0,
        }
    }
}

impl Water {
    /// A sea without an end.
    pub fn sea() -> Self {
        Self::default()
    }

    /// A lake `size` units wide and deep, with small waves.
    pub fn lake(size: [f32; 2]) -> Self {
        Self {
            size,
            waves: 0.03,
            wind: 0.01,
            wave_length: 5.0,
            foam: 0.3,
            ..Self::default()
        }
    }

    /// A river along `points`: X, Y and Z from the entity, and the width.
    pub fn river(points: Vec<[f32; 4]>, flow: f32) -> Self {
        Self {
            points,
            flow,
            depth: 4.0,
            clear: 4.0,
            waves: 0.03,
            wind: 0.0,
            wave_length: 3.0,
            foam: 0.6,
            ..Self::default()
        }
    }
}

/// How well [`Water`] is drawn (a resource), for slower computers.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterQuality {
    /// It reflects only the sky.
    Low,
    /// It reflects the land, too, and bends what is seen through it.
    #[default]
    High,
}
