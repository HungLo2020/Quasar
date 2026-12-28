//! What a character does, from a file: [`BehaviourTree`].
use crate::behaviour::Dice;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Decides what this entity does, by a tree of the game's own actions and
/// facts in a file (`.tree.json`):
///
/// ```json
/// {"kind": "selector", "of": [
///     {"kind": "when", "if": [{"fact": "SeesPlayer"}],
///      "then": {"kind": "do", "action": {"Chase": {"speed": 4}}}},
///     {"kind": "do", "action": "Patrol"}]}
/// ```
///
/// The game registers the actions and facts, see
/// `quasar_systems::behaviour_trees`. It is a
/// [behaviour](crate::behaviour), so it has its turn among them. All entities
/// that name the same file share the tree.
#[derive(Component, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[require(Dice)]
#[serde(default)]
pub struct BehaviourTree {
    /// The path of the file in the asset folder. Without one, what ran is
    /// stopped.
    pub file: String,
    /// It decides in every so many ticks, not everyone in the same one.
    pub every_ticks: u32,
}

impl Default for BehaviourTree {
    fn default() -> Self {
        Self {
            file: String::new(),
            every_ticks: 1,
        }
    }
}

impl BehaviourTree {
    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            ..Self::default()
        }
    }
}
