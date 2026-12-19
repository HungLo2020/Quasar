//! The `Pickup` component.
use quasar::prelude::*;
use serde::{Deserialize, Serialize};

/// Something the player can pick up.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pickup {
    /// Points it is worth.
    pub points: u32,
    /// Colour as linear RGB.
    pub color: [f32; 3],
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            points: 10,
            color: [1.0, 0.8, 0.2],
        }
    }
}

/// Registers [`Pickup`] so scenes and the editor know it.
pub fn register(app: &mut App) {
    app.register_component::<Pickup>();
    app.world_mut()
        .resource_mut::<TypeRegistry>()
        .with_default::<Pickup>();
}
