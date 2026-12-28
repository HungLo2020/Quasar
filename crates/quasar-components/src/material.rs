//! What things are made of, and light as in the real world.
use crate::Transform;
use crate::look::ToneCurve;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The end of the name of a material's file, a [`MaterialFile`].
pub const MATERIAL: &str = ".material.json";

/// What a [`Mesh`](crate::Mesh) is made of: metal or not, polished or rough,
/// with the bumps and patterns of its pictures. Its color and picture are the
/// mesh's.
///
/// In a scene with [`Lighting3d`] materials look as in the real world.
/// Without it, one roughness and metal for the whole thing comes near.
///
/// A glTF model has materials of its own; this changes them all.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Material {
    /// A [`MaterialFile`] in the asset folder (`.material.json`), for a
    /// material that several things share. What is below doesn't count then.
    pub file: String,
    /// 1 is bare metal, 0 is anything else. In between is for dust and rust.
    pub metal: f32,
    /// 0 is a mirror, 0.3 is polished, 1 is chalk.
    pub roughness: f32,
    /// A picture of bumps (a normal map, as OpenGL and glTF have them).
    pub normal_map: String,
    /// How high the bumps look, up to 8.
    pub normal_strength: f32,
    /// How rough each place is: a gray picture, or the green in one that
    /// holds several maps. Scales `roughness`, so set that to 1 for what the
    /// picture says.
    pub roughness_map: String,
    /// Where there is metal: a gray picture, or the blue in one that holds
    /// several maps. Scales `metal`.
    pub metal_map: String,
    /// Where little light gets, such as creases: a gray picture, or the red
    /// in one that holds several maps.
    pub occlusion_map: String,
    /// Where and in which color it glows. Scales the mesh's `emissive`.
    pub glow_map: String,
    /// How often its pictures repeat across a shape, each way.
    pub tiles: [f32; 2],
    /// Leaves out what is less opaque than this, from 0 to 1: 0.5 for leaves
    /// and fences.
    pub cutout: f32,
    /// How much light goes through, from 0 to 1: 1 is glass, tinted by the
    /// color and frosted by `roughness`. Shows its best with [`Lighting3d`].
    pub transmission: f32,
    /// How far light goes through it, in the units of the mesh: around 1 for
    /// a ball of glass, 0 for a window pane, which doesn't bend it.
    pub thickness: f32,
    /// How much it bends light, as the index of refraction: 1.33 for water,
    /// 1.5 for glass, 2.4 for diamond. More also mirrors more.
    pub refraction: f32,
    /// A shader of your own (`.wgsl`, or a graph, `.shader.json`) that changes all of
    /// the above in each place, or moves its corners: a flag, lava, a shield.
    /// See the guide on shaders for materials.
    pub shader: String,
    /// Settings and pictures of the shader, by name. It has usual values for
    /// what is left out.
    pub parameters: BTreeMap<String, ParameterValue>,
}

/// A setting of a [`Material::shader`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParameterValue {
    Switch(bool),
    Number(f32),
    /// A color, a direction and the like: 2 to 4 numbers.
    Numbers(Vec<f32>),
    /// A picture in the asset folder.
    Picture(String),
}

impl From<bool> for ParameterValue {
    fn from(on: bool) -> Self {
        Self::Switch(on)
    }
}

impl From<f32> for ParameterValue {
    fn from(number: f32) -> Self {
        Self::Number(number)
    }
}

impl<const N: usize> From<[f32; N]> for ParameterValue {
    fn from(numbers: [f32; N]) -> Self {
        Self::Numbers(numbers.to_vec())
    }
}

impl From<&str> for ParameterValue {
    fn from(picture: &str) -> Self {
        Self::Picture(picture.to_owned())
    }
}

impl Default for Material {
    fn default() -> Self {
        Self {
            file: String::new(),
            metal: 0.0,
            roughness: 0.6,
            normal_map: String::new(),
            normal_strength: 1.0,
            roughness_map: String::new(),
            metal_map: String::new(),
            occlusion_map: String::new(),
            glow_map: String::new(),
            tiles: [1.0; 2],
            cutout: 0.0,
            transmission: 0.0,
            thickness: 0.0,
            refraction: 1.5,
            shader: String::new(),
            parameters: BTreeMap::new(),
        }
    }
}

impl Material {
    /// Bare metal in the mesh's color.
    pub fn metal(roughness: f32) -> Self {
        Self {
            metal: 1.0,
            roughness,
            ..Self::default()
        }
    }

    /// Something that isn't metal: plastic, wood, stone.
    pub fn rough(roughness: f32) -> Self {
        Self {
            roughness,
            ..Self::default()
        }
    }

    /// Glass: clear with a `roughness` of 0, frosted with more. Give it a
    /// `thickness` if it is no thin pane.
    pub fn glass(roughness: f32) -> Self {
        Self {
            roughness,
            transmission: 1.0,
            ..Self::default()
        }
    }

    /// A shader of your own, a `.wgsl` or a graph (`.shader.json`).
    pub fn shader(path: impl Into<String>) -> Self {
        Self {
            shader: path.into(),
            ..Self::default()
        }
    }

    /// Sets the setting `name` of its shader: a number, a list of numbers, a
    /// switch, or the path of a picture.
    pub fn with(mut self, name: impl Into<String>, value: impl Into<ParameterValue>) -> Self {
        self.parameters.insert(name.into(), value.into());
        self
    }

    /// The material in a file.
    pub fn file(path: impl Into<String>) -> Self {
        Self {
            file: path.into(),
            ..Self::default()
        }
    }
}

/// A material that several things share, in a readable `.material.json` in
/// the asset folder: the fields of [`Material`], and the color and picture.
///
/// ```
/// let oak: quasar_components::MaterialFile = serde_json::from_str(
///     r#"{ "texture": "oak.png", "normal_map": "oak_bumps.png", "roughness": 0.7 }"#,
/// ).unwrap();
/// assert_eq!(oak.material.roughness, 0.7);
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialFile {
    /// Multiplies the color of the mesh.
    pub color: [f32; 4],
    /// For meshes without a picture of their own.
    pub texture: String,
    /// Adds to the light the mesh gives off.
    pub emissive: [f32; 3],
    #[serde(flatten)]
    pub material: Material,
}

impl Default for MaterialFile {
    fn default() -> Self {
        Self {
            color: [1.0; 4],
            texture: String::new(),
            emissive: [0.0; 3],
            material: Material::default(),
        }
    }
}

/// Lights a 3D scene as in the real world. There is one for the whole scene,
/// on any entity; without it the scene is drawn in the classic, simpler way.
///
/// * [`Material`]s and glTF models show metal, roughness and all their maps.
/// * Light comes from all around: the [`Sky`](crate::Sky) lights what faces
///   it and mirrors in smooth things. Without a sky, light and reflections
///   are the camera's `ambient`.
/// * Light adds up as it does in the world, and what is too bright for the
///   screen fades to white.
/// * Lamps get weaker with the square of the distance: their `intensity` is
///   how bright they are one unit away. A lamp for a room needs around 5 to
///   20.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Lighting3d {
    /// How strong the light from all around is.
    pub sky_light: f32,
    /// How strongly smooth things mirror what is around them.
    pub reflections: f32,
    /// How much of what the camera sees they mirror, from 0 to 1. What it
    /// doesn't see comes from a [`ReflectionProbe`] or the sky. Off at
    /// [`LookQuality::Low`](crate::LookQuality).
    pub screen_reflections: f32,
    /// How dark corners, creases and the places under things get, where light
    /// from around doesn't reach; 0 to 1. Light that comes straight from a
    /// lamp or the sun stays. Off at [`LookQuality::Low`](crate::LookQuality).
    pub occlusion: f32,
    /// How far away things still darken each other this way, in units.
    pub occlusion_reach: f32,
    /// How bright colors are fit to the screen. A [`Look`](crate::Look) with
    /// a curve of its own wins.
    pub tone: ToneCurve,
}

/// Light that bounces off things onto others, in a scene with a
/// [`Lighting3d`]: a red wall beside a white one makes it a little red, a sunny
/// spot on the floor lights the room, and where no light gets in it is dark.
///
/// It is found while the game runs, so everything may move and change: lamps
/// turned on, doors that open, the time of day. Light takes a moment to get
/// used to such a change. Meshes, models without bones and landscapes give
/// light back; everything receives it but block worlds.
///
/// There is one for the scene. It covers what is around the camera, or
/// [`area`](Self::area).
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct BouncedLight {
    /// How much it replaces the even light of the sky, from 0 to 1.
    pub strength: f32,
    /// How far apart the points are at which light is found, in units. Walls
    /// should be thicker than a tenth of it, and rooms at least three wide.
    pub spacing: f32,
    /// The size of the box around the entity that it covers, such as one
    /// building. All zero is what is around the camera: 24 points wide and 10
    /// high.
    pub area: [f32; 3],
    /// How many wider grids lie around it, from 0 to 3. Each has as many
    /// points, twice as far apart, so that light also bounces further
    /// away, in less detail. Each needs about as much memory as the first.
    pub wider: u32,
}

impl Default for BouncedLight {
    fn default() -> Self {
        Self {
            strength: 1.0,
            spacing: 2.0,
            area: [0.0; 3],
            wider: 0,
        }
    }
}

/// Mirrors a room in the smooth things in it, in a scene with a
/// [`Lighting3d`]. Without one, they mirror the sky, also indoors.
///
/// Put it in the middle of a room, with [`size`](Self::size) reaching to the
/// walls. It takes a picture all around from where it is, a side in each frame.
/// Where several overlap, the smaller one wins: one for the hall and one for
/// the alcove in it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct ReflectionProbe {
    /// How large the room is, in units. It turns and grows with the entity.
    pub size: [f32; 3],
    /// How far outside of its box it turns into what is there, in units. Keep it
    /// below the thickness of the walls.
    pub blend: f32,
    /// How much it replaces the sky, from 0 to 1.
    pub strength: f32,
    pub refresh: ReflectionRefresh,
}

impl Default for ReflectionProbe {
    fn default() -> Self {
        Self {
            size: [10.0, 4.0, 10.0],
            blend: 0.2,
            strength: 1.0,
            refresh: ReflectionRefresh::Changes,
        }
    }
}

/// When a [`ReflectionProbe`] takes its picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReflectionRefresh {
    /// When the scene opens, and when the probe itself moves.
    Once,
    /// Also when lights change, or meshes in the room.
    #[default]
    Changes,
    /// All the time, for what else moves: characters, block worlds.
    Always,
}

impl Default for Lighting3d {
    fn default() -> Self {
        Self {
            sky_light: 1.0,
            reflections: 1.0,
            screen_reflections: 1.0,
            occlusion: 1.0,
            occlusion_reach: 1.0,
            tone: ToneCurve::Natural,
        }
    }
}
