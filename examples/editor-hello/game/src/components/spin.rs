//! The `Spin` component.
use quasar::prelude::*;
use serde::{Deserialize, Serialize};

/// Turns an entity about the vertical axis.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spin {
    /// Radians per second.
    pub speed: f32,
}

impl Default for Spin {
    fn default() -> Self {
        Self { speed: 0.0 }
    }
}

/// Registers [`Spin`] so scenes and the editor know it.
pub fn register(app: &mut App) {
    app.register_component::<Spin>();
    app.world_mut()
        .resource_mut::<TypeRegistry>()
        .with_default::<Spin>();
}
