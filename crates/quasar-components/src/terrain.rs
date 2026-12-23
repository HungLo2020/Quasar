//! Large smooth landscapes.
use crate::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A landscape of hills and plains, as large as it needs to be: fine near
/// the camera and coarser further away.
///
/// Its entity's transform moves it, and its middle is there. It can't be
/// turned or scaled.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Terrain {
    /// Where its heights come from: a grey picture in the asset folder, black
    /// low and white high. 16-bit PNGs are smooth. Empty for a generator.
    pub heights: String,
    /// The height of the picture's black and its white.
    pub range: [f32; 2],
    /// What makes the heights when there is no picture: `hills`, one that the
    /// game added, or empty for flat ground.
    pub generator: String,
    /// Given to the generator. Another seed is another land.
    pub seed: u64,
    /// How wide (X) and deep (Z) it is. 0 for land without an end, which only
    /// a generator can make.
    pub size: [f32; 2],
    /// How far apart its points are: what can be dug and seen from close by.
    pub spacing: f32,
    /// A `.json` in the asset folder with the kinds of ground: their
    /// pictures, and at which heights and slopes they are. Empty is grass,
    /// and rock where it is steep.
    pub grounds: String,
    /// How much of each kind of ground shows, by name: 1 is all there would
    /// be, 0 none, and between that it comes in patches. Those left out are
    /// 1.
    pub amounts: BTreeMap<String, f32>,
    /// What was sculpted and painted: a folder in the asset folder with a
    /// readable file for each changed part, or one `.json` with all of them.
    /// The editor writes there.
    pub changes: String,
    /// The folder that changes made while playing are saved in, laid over
    /// the others. Empty: they last until the game ends.
    pub saves: String,
    /// How far one sees it.
    pub distance: f32,
    /// How far away it is still drawn finely: 2 is twice as far as 1, and
    /// draws about four times as much.
    pub detail: f32,
    /// Whether bodies and characters collide with it, and agents walk on it.
    pub solid: bool,
    /// Whether it casts shadows. They fall on it either way.
    pub shadows: bool,
}

impl Default for Terrain {
    fn default() -> Self {
        Self {
            heights: String::new(),
            range: [0.0, 200.0],
            generator: String::new(),
            seed: 0,
            size: [1024.0; 2],
            spacing: 1.0,
            grounds: String::new(),
            amounts: BTreeMap::new(),
            changes: String::new(),
            saves: String::new(),
            distance: 4000.0,
            detail: 1.0,
            solid: true,
            shadows: true,
        }
    }
}

impl Terrain {
    /// Land without an end, made by a generator.
    pub fn endless(generator: impl Into<String>, seed: u64) -> Self {
        Self {
            generator: generator.into(),
            seed,
            size: [0.0; 2],
            ..Self::default()
        }
    }

    /// The heights of a grey picture, `size` units wide and deep, with black
    /// at the height 0 and white at `top`.
    pub fn picture(heights: impl Into<String>, size: [f32; 2], top: f32) -> Self {
        Self {
            heights: heights.into(),
            range: [0.0, top],
            size,
            ..Self::default()
        }
    }
}

/// Grass, trees and stones on the [`Terrain`] of the same entity. Rules in a
/// file say what grows where; single plants can be taken away and planted.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Foliage {
    /// A `.json` in the asset folder with the kinds of plants. Empty is
    /// grass, flowers, bushes, trees and stones.
    pub plants: String,
    /// Another seed puts them elsewhere.
    pub seed: u64,
    /// How much of each kind there is, by name, from 0 to 1. Those left out
    /// are 1. While it changes, plants grow or go one by one.
    pub amounts: BTreeMap<String, f32>,
    /// A folder in the asset folder with what was planted and taken away, in
    /// readable files, or one `.json` with all of it. The editor writes there.
    pub changes: String,
    /// The folder that changes made while playing are saved in, laid over
    /// the others. Empty: they last until the game ends.
    pub saves: String,
    /// Whether one bumps into trunks, and agents go around them.
    pub solid: bool,
}

impl Default for Foliage {
    fn default() -> Self {
        Self {
            plants: String::new(),
            seed: 0,
            amounts: BTreeMap::new(),
            changes: String::new(),
            saves: String::new(),
            solid: true,
        }
    }
}

/// One plant by itself, such as a tree that falls over. It is drawn like
/// those of a [`Foliage`], and stands where its transform puts it.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct LoosePlant {
    /// The file of plants, as [`Foliage::plants`].
    pub plants: String,
    /// Which one.
    pub kind: String,
}

/// How much [`Foliage`] is drawn (a resource), for slower computers. What
/// one bumps into stays as it is.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoliageQuality {
    /// 0.5 is seen half as far.
    pub distance: f32,
    /// The part of plants without a trunk that is drawn.
    pub density: f32,
}

impl Default for FoliageQuality {
    fn default() -> Self {
        Self {
            distance: 1.0,
            density: 1.0,
        }
    }
}
