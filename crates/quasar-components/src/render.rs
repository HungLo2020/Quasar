//! What an entity looks like: cameras, meshes, sprites, lights and text.
//!
//! These are plain data. A renderer draws them; Quasar's own is the
//! standard render plugin in `quasar-render-graph` (feature `standard`,
//! umbrella feature `render`), which the game window and the editor's
//! viewport both use, so a scene looks the same in both. Sizes are in
//! world units, angles in degrees, colours linear RGBA, and asset paths
//! relative to the game's asset folder.
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// How a [`Camera`] projects the world.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Projection {
    /// 3D: `fov_y` is the vertical field of view in degrees.
    Perspective {
        #[serde(default = "fov_y")]
        fov_y: f32,
        #[serde(default = "near")]
        near: f32,
        #[serde(default = "far")]
        far: f32,
    },
    /// 2D (or isometric): `height` world units fit the view vertically.
    Orthographic {
        #[serde(default = "height")]
        height: f32,
        #[serde(default)]
        near: f32,
        #[serde(default = "far_2d")]
        far: f32,
    },
}

// What a scene that leaves a field out gets.
fn fov_y() -> f32 {
    60.0
}
fn near() -> f32 {
    0.1
}
fn far() -> f32 {
    500.0
}
fn height() -> f32 {
    10.0
}
fn far_2d() -> f32 {
    1000.0
}

impl Default for Projection {
    fn default() -> Self {
        Self::Perspective {
            fov_y: fov_y(),
            near: near(),
            far: far(),
        }
    }
}

/// A view into the world. It looks along its transform's -Z with +Y up.
/// The active camera with the lowest `order` draws the game window.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub projection: Projection,
    /// What the view shows where nothing is drawn.
    pub clear_color: [f32; 4],
    pub order: i32,
    pub active: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            projection: Projection::default(),
            clear_color: [0.07, 0.09, 0.12, 1.0],
            order: 0,
            active: true,
        }
    }
}

impl Camera {
    /// A 2D camera showing `height` world units vertically, from 0 to
    /// 1000 units in front of it (put it at z = 100 to see z = 0).
    pub fn orthographic(height: f32) -> Self {
        Self {
            projection: Projection::Orthographic {
                height,
                near: 0.0,
                far: far_2d(),
            },
            ..Self::default()
        }
    }
}

/// A built-in shape, or a glTF model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// A 1x1x1 cube centred on the origin.
    #[default]
    Cube,
    /// A sphere of diameter 1.
    Sphere,
    /// A cylinder of diameter 1 and height 1, along Y.
    Cylinder,
    /// A 1x1 square in the XZ plane facing +Y (floors).
    Plane,
    /// A 1x1 square in the XY plane facing +Z (signs, cards).
    Quad,
    /// A `.gltf` or `.glb` file in the asset folder.
    Model(String),
}

/// Draws a shape at the entity's transform.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mesh {
    pub shape: Shape,
    /// Base colour; multiplies the texture.
    pub color: [f32; 4],
    /// An image in the asset folder, or empty.
    pub texture: String,
    /// Light the mesh gives off (linear RGB).
    pub emissive: [f32; 3],
    /// Ignore lights: draw in its own colour.
    pub unlit: bool,
}

impl Default for Mesh {
    fn default() -> Self {
        Self {
            shape: Shape::Cube,
            color: [0.8, 0.8, 0.8, 1.0],
            texture: String::new(),
            emissive: [0.0; 3],
            unlit: false,
        }
    }
}

/// A flat picture facing +Z, `size` world units, drawn unlit (2D games
/// look along -Z with an orthographic [`Camera`]). Higher `layer`s draw on
/// top of lower ones at the same depth.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sprite {
    /// An image in the asset folder, or empty for a plain rectangle.
    pub image: String,
    pub size: [f32; 2],
    pub tint: [f32; 4],
    pub layer: i32,
    /// Mirror the picture.
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            image: String::new(),
            size: [1.0, 1.0],
            tint: [1.0; 4],
            layer: 0,
            flip_x: false,
            flip_y: false,
        }
    }
}

/// The kind of a [`Light`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    /// Sunlight along the transform's -Z everywhere.
    #[default]
    Directional,
    /// From the entity's position in every direction, out to `range`.
    Point,
    /// A cone along the transform's -Z of `angle` degrees, out to `range`.
    Spot,
}

/// Lights meshes.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Light {
    pub kind: LightKind,
    /// Linear RGB.
    pub color: [f32; 3],
    pub intensity: f32,
    /// Point and spot lights: how far the light reaches.
    pub range: f32,
    /// Spot lights: the cone's full angle in degrees.
    pub angle: f32,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            kind: LightKind::Directional,
            color: [1.0, 0.97, 0.92],
            intensity: 1.0,
            range: 10.0,
            angle: 45.0,
        }
    }
}

/// A line of text facing +Z, drawn unlit; `size` is its height in world
/// units.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    pub text: String,
    pub size: f32,
    pub color: [f32; 4],
}

impl Default for Text {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            size: 0.5,
            color: [1.0; 4],
        }
    }
}
