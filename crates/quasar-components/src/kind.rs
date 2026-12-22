//! Entities made from a file by name.
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// What this entity is: `sheep`, `door`. A file of the game's content with
/// that name lists its components, and it gets all of them that it doesn't
/// have.
///
/// ```json
/// {"id": "dolly", "components": {"Kind": "sheep", "Transform": {"translation": [3, 0, 1]}}}
/// ```
///
/// From code that is `commands.spawn((Kind::new("sheep"), place))`. The
/// content plugin in `quasar-systems` does it.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Kind {
    /// The id of its record in the table `kinds`.
    pub name: String,
    is_whole: bool,
}

impl Kind {
    /// The kind called `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_whole: false,
        }
    }

    /// One that has all its components already, or lacks some on purpose.
    pub fn whole(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_whole: true,
        }
    }

    /// Whether it got its components.
    pub fn is_whole(&self) -> bool {
        self.is_whole
    }
}

impl From<String> for Kind {
    fn from(name: String) -> Self {
        Self::new(name)
    }
}
impl From<Kind> for String {
    fn from(kind: Kind) -> Self {
        kind.name
    }
}
