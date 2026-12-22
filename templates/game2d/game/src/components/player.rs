//! The `Player` component.
use quasar::prelude::*;
use serde::{Deserialize, Serialize};

/// The one who plays: walks, jumps and climbs with the keyboard or a gamepad.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    /// How fast it walks, in tiles a second.
    pub speed: f32,
    /// How fast it takes off when it jumps.
    pub jump: f32,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            speed: 7.0,
            jump: 16.0,
        }
    }
}

/// Registers [`Player`] so scenes and the editor know it.
pub fn register(app: &mut App) {
    app.register_component::<Player>();
    app.world_mut()
        .resource_mut::<TypeRegistry>()
        .with_default::<Player>();
}
