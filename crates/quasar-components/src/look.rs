//! The mood of a scene or of a part of it.
use crate::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How bright colors are fit to the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneCurve {
    /// As they are; what is too bright turns white.
    #[default]
    None,
    /// Colors stay as they are, and only what is too bright for the screen
    /// fades to white.
    Natural,
    /// Bright things keep their color; the picture gets a little flatter.
    Soft,
    /// Like film: more contrast, and highlights that fade to white.
    Film,
}

/// Fog, bloom and colors for the whole scene, or for the box
/// [`area`](Self::area) around the entity: a cave, a poisoned swamp. The
/// camera blends into an area's look as it goes in and out.
///
/// The default changes nothing. A scene without any look is drawn just as
/// if this did not exist, and costs nothing extra.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Look {
    /// The size of the box it is for, turned with the entity. All zero is
    /// everywhere.
    pub area: [f32; 3],
    /// How far outside its area it begins to show.
    pub blend: f32,
    /// Where several overlap, the highest covers the others.
    pub priority: i32,
    /// How bright the picture is: 2 is twice as bright.
    pub exposure: f32,
    pub tone: ToneCurve,
    /// How strongly bright things glow; 0.5 is a lot.
    pub bloom: f32,
    /// How bright something must be to glow. White paper in the sun is 1.
    pub bloom_from: f32,
    /// How far the glow reaches, from 1 to 8; each step doubles it.
    pub bloom_reach: u32,
    /// 0 is black and white, 1 changes nothing.
    pub saturation: f32,
    /// 1 changes nothing.
    pub contrast: f32,
    /// What the picture's red, green and blue are multiplied with.
    pub tint: [f32; 3],
    /// How dark the corners are, from 0 to 1.
    pub vignette: f32,
    /// What the camera's ambient light is multiplied with.
    pub ambient: [f32; 3],
    pub fog: Fog,
    /// How strongly the first directional light shines past what is in
    /// front of the open sky.
    pub sun_rays: f32,
    /// How many pixels thick lines around things are, up to 4; 0 is none.
    pub outline: f32,
    pub outline_color: [f32; 4],
}

/// The fog of a [`Look`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fog {
    pub color: [f32; 3],
    /// How far from the camera it begins.
    pub start: f32,
    /// How far from the camera it hides everything, also the background; 0
    /// is no such fog.
    pub end: f32,
    /// How thick fog on the ground is, for each unit one looks through it:
    /// 0.05 is a mist.
    pub ground: f32,
    /// The height the ground fog lies at.
    pub ground_height: f32,
    /// How quickly it thins out above that: 0.5 hugs the ground, 0.02
    /// fills a valley.
    pub ground_falloff: f32,
    /// How strongly lights shine in it; 1 is natural.
    pub glow: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            area: [0.0; 3],
            blend: 2.0,
            priority: 0,
            exposure: 1.0,
            tone: ToneCurve::None,
            bloom: 0.0,
            bloom_from: 1.0,
            bloom_reach: 5,
            saturation: 1.0,
            contrast: 1.0,
            tint: [1.0; 3],
            vignette: 0.0,
            ambient: [1.0; 3],
            fog: Fog::default(),
            sun_rays: 0.0,
            outline: 0.0,
            outline_color: [0.02, 0.015, 0.01, 1.0],
        }
    }
}

impl Default for Fog {
    fn default() -> Self {
        Self {
            color: [0.6, 0.65, 0.7],
            start: 0.0,
            end: 0.0,
            ground: 0.0,
            ground_height: 0.0,
            ground_falloff: 0.3,
            glow: 0.0,
        }
    }
}

/// How much of the [`Look`]s is drawn (a resource), for slower computers.
/// A game's settings screen can offer it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookQuality {
    /// Fog and colors, which cost next to nothing. No bloom, sun rays or
    /// outlines.
    Low,
    /// Everything but sun rays, and bloom that reaches less far.
    Medium,
    #[default]
    High,
}

/// Whether the edges of things are smoothed (a resource). A screen draws a
/// slanted edge in steps of a pixel; this finds them in the finished picture
/// and blends them away. The UI on top of it stays as it is.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeSmoothing {
    /// In scenes with a [`Lighting3d`](crate::Lighting3d).
    #[default]
    Auto,
    /// In every scene.
    On,
    /// Never, for pixel art and the slowest computers.
    Off,
    /// In every scene, by adding up several frames that are each drawn a
    /// fraction of a pixel off. Also what is thinner than a pixel, such as
    /// leaves and wires in the distance, stops to shimmer. Costs more than
    /// `On`, and things get a little softer while they move.
    Temporal,
}

/// How large the scene is drawn against the window it is shown in (a
/// resource): 1, the default, is pixel for pixel. Half the size, 0.5, has a
/// quarter of the pixels, for slow graphics cards. The UI is always as fine as
/// the window.
///
/// With [`EdgeSmoothing::Temporal`] the frames add up to the full size, which
/// looks much better than one that is enlarged. Above 1 the edges get
/// smoother, at a high price.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RenderScale(pub f32);

impl Default for RenderScale {
    fn default() -> Self {
        Self(1.0)
    }
}

impl RenderScale {
    /// The scale that is used: from 0.25 to 2, and 1 for a number that is
    /// none.
    pub fn of(self) -> f32 {
        if self.0.is_finite() {
            self.0.clamp(0.25, 2.0)
        } else {
            1.0
        }
    }
}

/// How many pixels the shape of a model may be off when it is far away and
/// drawn with fewer triangles (a resource). More is faster, and 0 always
/// draws all of them.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeshDetail(pub f32);

impl Default for MeshDetail {
    fn default() -> Self {
        Self(1.0)
    }
}

/// How fine shadows are and how much memory they take (a resource).
///
/// All lights share the memory. A lamp gets as much of it as it matters: one
/// that is close and lights much of the picture has sharper shadows than one
/// far away. If it isn't enough, shadows get coarser, and only then do the
/// lamps that matter least go without.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowQuality {
    /// The most pixels across one shadow map: a power of two from 512 to
    /// 4096. A sun has three maps, a spot light one, a point light six.
    pub size: u32,
    /// The most graphics memory for all of them, in megabytes. It is only
    /// taken when there are lights that need it.
    pub memory: u32,
}

impl Default for ShadowQuality {
    fn default() -> Self {
        Self {
            size: 2048,
            memory: 96,
        }
    }
}

/// Draws the scene through a shader pack: a `pipeline.json` with its own
/// shaders for the steps after the scene is drawn, such as sunlight, haze,
/// glow or a drawn look. Changes to its files show at once.
///
/// It works for the whole picture. Of several, the first counts.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShaderPack {
    /// The pack's `.json` in the asset folder. Empty is none.
    pub file: String,
    pub enabled: bool,
    /// Numbers for its shaders, in place of those in the file, by the name
    /// of the buffer. All of a buffer's numbers are given.
    pub buffers: BTreeMap<String, Vec<f32>>,
    /// Its options, in place of what the file says.
    pub options: BTreeMap<String, PackValue>,
}

/// The value of an option of a [`ShaderPack`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PackValue {
    Switch(bool),
    Number(f32),
}

impl Default for ShaderPack {
    fn default() -> Self {
        Self {
            file: String::new(),
            enabled: true,
            buffers: BTreeMap::new(),
            options: BTreeMap::new(),
        }
    }
}

impl ShaderPack {
    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            ..Self::default()
        }
    }
}
