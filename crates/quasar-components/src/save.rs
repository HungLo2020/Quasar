//! What belongs in a save.

use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Marks an entity that is saved with the world (`SavesPlugin` of
/// `quasar-systems`).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Persistent;
