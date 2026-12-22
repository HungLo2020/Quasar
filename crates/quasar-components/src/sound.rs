//! What a game sounds like: effects, voices and music.
//!
//! These are plain data. Quasar's own `SoundPlugin` in `quasar-systems`
//! (umbrella feature `sound`) plays them, and
//! registers them for scenes and the editor.
//!
//! ```
//! use quasar_components::sound::Sound;
//! # use quasar_ecs::prelude::*;
//! fn open_chest(mut commands: Commands) {
//!     // Plays once and is gone.
//!     commands.spawn(Sound::once("chest.wav"));
//! }
//! fn start_level(mut commands: Commands) {
//!     commands.spawn(Sound::music("theme.ogg"));
//! }
//! # let _ = (open_chest, start_level);
//! ```
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Plays a sound file. It starts as soon as the entity is there.
///
/// Change its fields while it plays to change how it sounds; despawn the
/// entity to stop it. [`SoundState`], added along with this, tells how far
/// it is.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(SoundState)]
#[serde(default)]
pub struct Sound {
    /// A sound file in the asset folder: `.wav`, `.ogg`, and what the
    /// features of `quasar-audio` add (`mp3`, `flac`, `aac`).
    pub file: String,
    /// 1 is as loud as the file; up to 4.
    pub volume: f32,
    /// 2 plays twice as fast and an octave higher.
    pub pitch: f32,
    pub looping: bool,
    /// Whether it plays; it goes on where it was when this is set again.
    pub playing: bool,
    /// How far away it can be heard, in world units: it gets quieter with
    /// distance and comes from its side. 0 sounds the same everywhere
    /// (music, menus).
    pub reach: f32,
    /// The name of a volume the player can set, such as `music` or
    /// `effects`: see [`SoundSettings::groups`]. May be empty.
    pub group: String,
    /// Keeps playing while the game's clock is frozen (menu music).
    pub while_paused: bool,
    /// Despawns the entity when it is over.
    pub despawn: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            file: String::new(),
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            playing: true,
            reach: 0.0,
            group: String::new(),
            while_paused: false,
            despawn: false,
        }
    }
}

impl Sound {
    /// Plays a file.
    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            ..Self::default()
        }
    }

    /// Plays a file once and despawns its entity. In the group `effects`.
    pub fn once(file: impl Into<String>) -> Self {
        Self {
            despawn: true,
            ..Self::new(file).in_group("effects")
        }
    }

    /// Plays a file over and over. In the group `music`.
    pub fn music(file: impl Into<String>) -> Self {
        Self {
            looping: true,
            ..Self::new(file).in_group("music")
        }
    }

    /// Heard from the entity's place, up to `reach` world units away. Give
    /// the entity a `Transform` too.
    pub fn from_place(mut self, reach: f32) -> Self {
        self.reach = reach;
        self
    }

    /// Sets the volume.
    pub fn with_volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }

    /// Sets the pitch.
    pub fn with_pitch(mut self, pitch: f32) -> Self {
        self.pitch = pitch;
        self
    }

    /// Sets the [`group`](Self::group).
    pub fn in_group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }
}

/// How far a [`Sound`] is.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct SoundState {
    /// It played to its end.
    pub finished: bool,
    /// Seconds into the file.
    pub time: f32,
    again: bool,
}

impl SoundState {
    /// Plays the sound again from its start.
    pub fn restart(&mut self) {
        *self = Self {
            again: true,
            ..Self::default()
        };
    }

    /// Whether [`restart`](Self::restart) was called since the last time;
    /// for what plays the sound.
    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.again)
    }
}

/// Whose ears the game is heard with: this entity's transform, looking
/// along its -Z. Without one it is the active camera's.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(crate::Transform)]
#[serde(default)]
pub struct SoundListener {}

/// How loud the game is (a resource): what a settings menu changes.
#[derive(Resource, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSettings {
    /// Everything's volume, 0 to 1.
    pub volume: f32,
    pub muted: bool,
    /// The volume of each [`Sound::group`]; 1 for one that isn't listed.
    pub groups: BTreeMap<String, f32>,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
            groups: BTreeMap::new(),
        }
    }
}
