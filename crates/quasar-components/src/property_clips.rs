//! Clips that change components ([`PropertyClips`]).
use crate::render::Animation;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Lets the [`Animation`] beside it play clips from a file that change
/// components over time: a door that opens, a light that flickers, a
/// platform that goes up and down.
///
/// ```json
/// "PropertyClips": {"file": "door.clips.json"},
/// "Animation": {"clip": "open", "looping": false}
/// ```
///
/// The file has the clips by name, and in each the properties it changes, of
/// this entity or, with an ID in front, of one below it:
///
/// ```json
/// {"open": {"tracks": {
///     "Transform.rotation": {"smooth": true, "keys": [[0, [0, 0, 0]], [1.5, [0, 110, 0]]]},
///     "lamp:Light.intensity": {"keys": [[0, 0], [0.5, 3]]}}}}
/// ```
///
/// Any component that a scene can have works. Values change with the ticks,
/// before physics, and only while the clip plays: afterwards the game can
/// change them itself. On an entity with a model or sprite sheet, a clip
/// plays along with the one of the same name there.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[require(Animation)]
#[serde(default)]
pub struct PropertyClips {
    /// The path of the file (`.clips.json`) in the asset folder.
    pub file: String,
}

impl PropertyClips {
    pub fn new(file: impl Into<String>) -> Self {
        Self { file: file.into() }
    }
}
