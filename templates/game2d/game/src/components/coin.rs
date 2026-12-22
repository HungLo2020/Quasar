//! The `Coin` component.
use quasar::prelude::*;
use serde::{Deserialize, Serialize};

/// Something the player can pick up. It needs a `Collider` that is a trigger.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Coin {
    /// Points it is worth.
    pub points: u32,
}

impl Default for Coin {
    fn default() -> Self {
        Self { points: 1 }
    }
}

/// Registers [`Coin`] so scenes and the editor know it.
pub fn register(app: &mut App) {
    app.register_component::<Coin>();
    app.world_mut()
        .resource_mut::<TypeRegistry>()
        .with_default::<Coin>();
}
