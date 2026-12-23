//! Seas, lakes and rivers.
use crate::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Water with waves at the entity: a sea without an end, a lake, or a river
/// along points. Its fields are those of [`quasar_outdoors::Water`].
///
/// The entity's transform can't turn or scale it. What
/// [`Floats`](crate::Floats) floats on it, and characters swim in it.
///
/// ```
/// use quasar_components::Water;
///
/// let mut water = Water::lake([40.0, 25.0]);
/// water.clear = 3.0;
/// ```
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(transparent)]
pub struct Water(pub quasar_outdoors::Water);

crate::is_like!(Water, quasar_outdoors::Water);

impl Water {
    /// A sea without an end.
    pub fn sea() -> Self {
        Self(quasar_outdoors::Water::sea())
    }

    /// A lake `size` units wide and deep, with small waves.
    pub fn lake(size: [f32; 2]) -> Self {
        Self(quasar_outdoors::Water::lake(size))
    }

    /// A river along `points`: X, Y and Z from the entity, and the width.
    pub fn river(points: Vec<[f32; 4]>, flow: f32) -> Self {
        Self(quasar_outdoors::Water::river(points, flow))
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
