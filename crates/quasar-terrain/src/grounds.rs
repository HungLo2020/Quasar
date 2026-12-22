//! What the ground is made of: grass, rock, snow, and where each of them is.
use quasar_core::Noise;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The most ground types a terrain can have.
pub const MAX_GROUNDS: usize = 8;

/// How much of each ground type is seen at a place, in the order of the file.
/// Together they are 1.
pub type Cover = [f32; MAX_GROUNDS];

/// How thickly each ground type lies over those before it at a place, from 0
/// to 1: under thick snow there may be rock, and under that there is grass.
/// The first always counts as 1.
pub type Layers = [f32; MAX_GROUNDS];

/// Lays `amount` (0 to 1) of the ground numbered `ground` over what is there.
pub fn set_ground(layers: &mut Layers, ground: usize, amount: f32) {
    if ground < MAX_GROUNDS && amount > 0.0 {
        let amount = amount.min(1.0);
        layers[ground] += (1.0 - layers[ground]) * amount;
        for above in &mut layers[ground + 1..] {
            *above *= 1.0 - amount;
        }
    }
}

/// The ground types of a terrain, from a readable JSON file:
///
/// ```
/// let grounds = quasar_terrain::Grounds::from_json(r#"{ "format": 1, "grounds": [
///     { "name": "grass", "picture": "grass.png", "size": 3 },
///     { "name": "rock", "color": [0.4, 0.38, 0.36], "slope": [35, 90], "blend": 6 },
///     { "name": "snow", "color": [0.9, 0.92, 0.95], "height": [140, 9000], "slope": [0, 40] }
/// ]}"#).unwrap();
/// assert_eq!(grounds.find("snow"), Some(2));
/// // High up it is snow, but not where it is steep.
/// assert!(grounds.natural(0.0, 0.0, 200.0, 10.0)[2] > 0.9);
/// assert!(grounds.natural(0.0, 0.0, 200.0, 60.0)[1] > 0.9);
/// ```
///
/// The first is everywhere. Each one after it lies over those before it,
/// where its height and slope allow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grounds {
    pub format: u32,
    pub grounds: Vec<Ground>,
}

/// One type of ground.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ground {
    pub name: String,
    /// Its picture in the asset folder, which has to repeat without seams.
    /// Without one it has only its color.
    pub picture: String,
    /// How many units wide the picture is on the ground.
    pub size: f32,
    /// What the picture is multiplied with: red, green, blue from 0 to 1.
    pub color: [f32; 3],
    /// How much it shines, from 0 to 1: wet sand, ice.
    pub shine: f32,
    /// How bumpy it looks in the light, going by how bright its picture is.
    pub bumps: f32,
    /// The lowest and highest place it is at.
    pub height: [f32; 2],
    /// The flattest and steepest it lies on, in degrees: 0 is flat, 90 is a
    /// wall.
    pub slope: [f32; 2],
    /// How far it reaches past those limits while it gets thinner: degrees
    /// for the slope, units for the height.
    pub blend: f32,
    /// How ragged the edge of its heights is, in units.
    pub ragged: f32,
}

impl Default for Ground {
    fn default() -> Self {
        Self {
            name: String::new(),
            picture: String::new(),
            size: 4.0,
            color: [1.0; 3],
            shine: 0.0,
            bumps: 0.5,
            height: [-1e6, 1e6],
            slope: [0.0, 90.0],
            blend: 4.0,
            ragged: 0.0,
        }
    }
}

/// What is wrong with a file, for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerrainError(pub String);

impl fmt::Display for TerrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TerrainError {}

pub(crate) fn problem<T>(text: impl Into<String>) -> Result<T, TerrainError> {
    Err(TerrainError(text.into()))
}

impl Default for Grounds {
    /// Grass, with rock where it is steep.
    fn default() -> Self {
        let ground = |name: &str, color, slope| Ground {
            name: name.into(),
            color,
            slope,
            blend: 8.0,
            ..Ground::default()
        };
        Self {
            format: 1,
            grounds: vec![
                ground("grass", [0.16, 0.26, 0.07], [0.0, 90.0]),
                ground("rock", [0.23, 0.21, 0.19], [38.0, 90.0]),
            ],
        }
    }
}

/// 1 between the limits, falling to 0 over `blend` outside of them.
fn within([low, high]: [f32; 2], blend: f32, v: f32) -> f32 {
    let away = (low - v).max(v - high).max(0.0);
    if blend <= 0.0 {
        return if away > 0.0 { 0.0 } else { 1.0 };
    }
    let t = (1.0 - away / blend).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Grounds {
    pub fn from_json(text: &str) -> Result<Self, TerrainError> {
        let grounds: Self = serde_json::from_str(text).map_err(|e| TerrainError(e.to_string()))?;
        grounds.check()?;
        Ok(grounds)
    }

    fn check(&self) -> Result<(), TerrainError> {
        if self.format != 1 {
            return problem(format!("format {} is newer than this Quasar", self.format));
        }
        if self.grounds.is_empty() || self.grounds.len() > MAX_GROUNDS {
            return problem(format!("there must be 1 to {MAX_GROUNDS} grounds"));
        }
        for (i, g) in self.grounds.iter().enumerate() {
            if g.name.is_empty() || self.find(&g.name) != Some(i) {
                return problem(format!("ground {} needs a name of its own", i + 1));
            }
            let numbers = [g.size, g.shine, g.bumps, g.blend, g.ragged];
            let all = numbers.iter().chain(&g.color).chain(&g.height);
            if all.chain(&g.slope).any(|v| !v.is_finite()) || g.size <= 0.0 {
                return problem(format!("{}: its size must be above 0", g.name));
            }
        }
        Ok(())
    }

    /// Which one is called `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.grounds.iter().position(|g| g.name == name)
    }

    /// What lies at `x`, `z` by the rules, `height` units up on a slope of
    /// `slope` degrees.
    pub fn natural(&self, x: f32, z: f32, height: f32, slope: f32) -> Layers {
        let mut layers = [0.0; MAX_GROUNDS];
        layers[0] = 1.0;
        for (i, g) in self.grounds.iter().enumerate().skip(1) {
            let uneven = if g.ragged > 0.0 {
                let noise = Noise::new(i as u64);
                noise.perlin2(x / 23.0, z / 23.0) + 0.5 * noise.perlin2(x / 7.0, z / 7.0)
            } else {
                0.0
            };
            layers[i] = within(g.height, g.blend, height + uneven * g.ragged)
                * within(g.slope, g.blend, slope);
        }
        layers
    }
}
