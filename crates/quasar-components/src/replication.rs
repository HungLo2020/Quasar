//! Replication markers, as data for `quasar-replicate`.

use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Marks an entity for replication with its tracking rules.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Replicated {
    /// Viewers farther than this (world units) stop tracking the entity.
    pub tracking_range: f64,
    /// Send position updates every this many ticks.
    pub update_interval: u32,
    /// Always send velocity with position updates.
    pub send_velocity: bool,
}

impl Default for Replicated {
    fn default() -> Self {
        Self {
            tracking_range: 80.0,
            update_interval: 3,
            send_velocity: true,
        }
    }
}

/// The viewers (player or connection entities) currently tracking an entity,
/// in the order they started.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct TrackedBy(Vec<Entity>);

impl TrackedBy {
    /// Starts tracking; `false` if already tracking.
    pub fn add(&mut self, viewer: Entity) -> bool {
        if self.0.contains(&viewer) {
            return false;
        }
        self.0.push(viewer);
        true
    }

    /// Stops tracking; `false` if not tracking.
    pub fn remove(&mut self, viewer: Entity) -> bool {
        let before = self.0.len();
        self.0.retain(|v| *v != viewer);
        self.0.len() != before
    }

    /// The viewers in order.
    pub fn viewers(&self) -> &[Entity] {
        &self.0
    }
}
