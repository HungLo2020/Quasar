//! The `Door` component.
use quasar::prelude::*;
use serde::{Deserialize, Serialize};

/// Leads to another scene. It needs a `Collider` that is a trigger.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Door {
    /// The scene it leads to: `cave` is the file `scenes/cave.scene.json`.
    pub to: String,
}

/// Registers [`Door`] so scenes and the editor know it.
pub fn register(app: &mut App) {
    app.register_component::<Door>();
    app.world_mut()
        .resource_mut::<TypeRegistry>()
        .with_default::<Door>();
}
