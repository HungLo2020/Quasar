//! Cameras that draw into a picture instead of the window ([`CameraPicture`]).
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Makes the [`Camera`](crate::Camera) of its entity draw into a picture:
/// security screens, rear-view cameras, maps from above, portraits in a menu.
///
/// Everything that shows a picture can show it: a
/// [`Mesh`](crate::Mesh), a [`Material`](crate::Material), a
/// [`Sprite`](crate::Sprite) or an image of the UI. Instead of a file they name
/// `camera:` and the name of the picture:
///
/// ```json
/// [
///   {"id": "gate camera", "components": {
///     "Transform": {"translation": [0, 4, 9]},
///     "Camera": {},
///     "CameraPicture": {"name": "gate", "size": [320, 180], "refresh": {"kind": "times", "per_second": 10}}}},
///   {"id": "screen", "components": {
///     "Transform": {"scale": [1.6, 0.9, 1]},
///     "Mesh": {"shape": "quad", "texture": "camera:gate", "unlit": true}}}
/// ]
/// ```
///
/// The camera's `order` doesn't matter then, and what is further away than its
/// `far` isn't drawn. While its `active` is off, the picture stays as it is.
/// It is empty until the camera draws for the first time, and again when its
/// size changes or another camera takes over the name.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default, deny_unknown_fields)]
pub struct CameraPicture {
    /// What `camera:` is followed by where the picture is shown.
    pub name: String,
    /// Its width and height in pixels. What counts is [`Self::pixels`].
    pub size: [u32; 2],
    pub refresh: PictureRefresh,
    /// Whether things cast shadows in it. They cost the most in a small
    /// picture.
    pub shadows: bool,
    /// Parts of the renderer that are left out of it, by name: `particles`,
    /// `water`, `voxels`, `weather` and so on.
    pub without: Vec<String>,
}

impl Default for CameraPicture {
    fn default() -> Self {
        Self {
            name: String::new(),
            size: [512, 512],
            refresh: PictureRefresh::Always,
            shadows: true,
            without: Vec::new(),
        }
    }
}

impl CameraPicture {
    /// What a picture's name begins with where a file would be named.
    pub const PREFIX: &'static str = "camera:";

    /// The most pixels it can be wide or high.
    pub const MOST: u32 = 8192;

    /// The size it is drawn in: [`Self::size`] with at least 1 and at most
    /// [`Self::MOST`] each way.
    pub fn pixels(&self) -> [u32; 2] {
        self.size.map(|s| s.clamp(1, Self::MOST))
    }

    /// Has it drawn once more, with [`PictureRefresh::Asked`].
    pub fn draw_again(&mut self) {
        if let PictureRefresh::Asked { times } = &mut self.refresh {
            *times = times.wrapping_add(1);
        }
    }
}

/// When a [`CameraPicture`] is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum PictureRefresh {
    /// In every frame.
    #[default]
    Always,
    /// So many times in a second of the game's time, at most once in a frame.
    Times { per_second: f32 },
    /// Once, and again when `times` changes, which
    /// [`CameraPicture::draw_again`] does.
    Asked {
        #[serde(default)]
        times: u32,
    },
}
