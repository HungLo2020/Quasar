//! What is in the air: clouds, haze, wind, rain and snow.
use serde::{Deserialize, Serialize};

/// What is in the air at one moment. By itself it stays as it is: weather
/// that changes is a game that changes these numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Atmosphere {
    /// How much of the sky clouds cover, on top of the sky's own.
    pub clouds: f32,
    /// How dark they are, from 0 to 1.
    pub gloom: f32,
    /// How much of the sun's light comes through.
    pub sun: f32,
    /// How far one sees, where the sky's haze reaches further. 0 changes
    /// nothing.
    pub sight: f32,
    /// What the haze is colored with; how much is the fourth number.
    pub haze: [f32; 4],
    /// How hard it rains: 1 is a downpour.
    pub rain: f32,
    pub snow: f32,
    /// How much dust, sand or ash is blown about.
    pub dust: f32,
    /// The colors of those three.
    pub rain_color: [f32; 4],
    pub snow_color: [f32; 4],
    pub dust_color: [f32; 4],
    /// Whether roofs keep out rain and snow.
    pub roofs: bool,
    /// Where the wind blows to and how fast, along X and Z, in units a
    /// second.
    pub wind: [f32; 2],
    /// How much the sky is lit up, as by lightning, from 0 to 1.
    pub flash: f32,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            clouds: 0.0,
            gloom: 0.0,
            sun: 1.0,
            sight: 0.0,
            haze: [0.6, 0.6, 0.6, 0.0],
            rain: 0.0,
            snow: 0.0,
            dust: 0.0,
            rain_color: [0.72, 0.8, 0.9, 0.35],
            snow_color: [0.95, 0.97, 1.0, 0.9],
            dust_color: [0.72, 0.52, 0.34, 0.5],
            roofs: true,
            wind: [1.9, -0.7],
            flash: 0.0,
        }
    }
}
