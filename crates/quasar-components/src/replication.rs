//! Replication markers, as data for `quasar-replicate`.

use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Marks an entity for replication with its tracking rules (Minecraft's
/// `clientTrackingRange` and `updateInterval`).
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

/// A synched data value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DataValue {
    /// `byte`.
    Byte(i8),
    /// `int` / var-int.
    Int(i32),
    /// `long`.
    Long(i64),
    /// `float`.
    Float(f32),
    /// `boolean`.
    Bool(bool),
    /// A string.
    String(String),
    /// Raw bytes (codec-defined payloads).
    Bytes(Vec<u8>),
}

/// Entity data the server sends to viewers when it changes (Minecraft's
/// `SynchedEntityData`): slots by small numeric ID, each with a dirty flag.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SynchedData {
    slots: Vec<Option<(DataValue, bool)>>,
    dirty: bool,
}

impl SynchedData {
    /// Defines slot `id` with its initial value (not dirty).
    pub fn define(&mut self, id: u8, value: DataValue) -> &mut Self {
        let i = usize::from(id);
        if self.slots.len() <= i {
            self.slots.resize(i + 1, None);
        }
        assert!(
            self.slots[i].is_none(),
            "synched data slot {id} defined twice"
        );
        self.slots[i] = Some((value, false));
        self
    }

    /// The value in slot `id`.
    pub fn get(&self, id: u8) -> Option<&DataValue> {
        self.slots.get(usize::from(id))?.as_ref().map(|(v, _)| v)
    }

    /// Sets slot `id`; marks it dirty only if the value changed. Panics if
    /// the slot was never defined.
    pub fn set(&mut self, id: u8, value: DataValue) {
        let slot = self
            .slots
            .get_mut(usize::from(id))
            .and_then(Option::as_mut)
            .unwrap_or_else(|| panic!("synched data slot {id} is not defined"));
        if slot.0 != value {
            slot.0 = value;
            slot.1 = true;
            self.dirty = true;
        }
    }

    /// Whether any slot changed since the last [`Self::pack_dirty`].
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Changed slots in ID order; clears the dirty flags.
    pub fn pack_dirty(&mut self) -> Vec<(u8, DataValue)> {
        let mut out = Vec::new();
        if !self.dirty {
            return out;
        }
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Some((value, dirty)) = slot
                && *dirty
            {
                *dirty = false;
                out.push((i as u8, value.clone()));
            }
        }
        self.dirty = false;
        out
    }

    /// Every defined slot in ID order (for a viewer that starts tracking).
    pub fn pack_all(&self) -> Vec<(u8, DataValue)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|(v, _)| (i as u8, v.clone())))
            .collect()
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
