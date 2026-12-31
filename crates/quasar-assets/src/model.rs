//! Renderer-neutral model data and bounded texture preparation. No scene identity or GAL.
pub use crate::MODEL_FILE;
#[cfg(feature = "levels")]
pub use crate::model_levels::LevelOptions;
#[cfg(feature = "packed-models")]
pub use crate::model_packed::OptimizeOptions;
use crate::{Asset, AssetError, AssetErrorKind, AssetPath};
use quasar_pictures::PackedPicture;
use std::borrow::Cow;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}
#[derive(Clone, Debug)]
pub struct ModelPrimitive {
    pub name: String,
    pub vertices: Vec<ModelVertex>,
    pub indices: Vec<u32>,
    pub material: usize,
    /// Per-vertex joint influences, parallel to `vertices`, when the
    /// primitive is skinned and the loader imported skins.
    pub skin: Option<ModelSkinWeights>,
    /// Linear RGBA vertex colours (glTF `COLOR_0`), parallel to `vertices`.
    pub colors: Option<Vec<[f32; 4]>>,
    /// The part with fewer and fewer triangles, for when it is far away. None
    /// until [`add_levels`](Model3D::add_levels) makes them.
    pub levels: Vec<ModelLevel>,
}
/// A part of a model with fewer triangles, made of the part's own vertices.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelLevel {
    pub indices: Vec<u32>,
    /// How far its surface is off at most, in the units of the part.
    pub error: f32,
}
/// Up to four joint influences per vertex. `joints` index the owning
/// [`ModelSkin::joints`] list; `weights` sum to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelSkinWeights {
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
}
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ModelInstance {
    pub node: usize,
    pub name: String,
    pub primitive: usize,
    /// World transform of the node in the default pose. Skinned instances
    /// ignore it at render time: joint matrices already place the mesh.
    pub transform: [[f32; 4]; 4],
    /// Skin used by this instance's node, if any.
    pub skin: Option<usize>,
}
/// One glTF node: the full authored hierarchy, including nodes without
/// meshes (pivots, joints, attachment points).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ModelNode {
    /// Authored name, or `node<index>` when unnamed.
    pub name: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub translation: [f32; 3],
    /// Unit quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// World transform in the default pose (column-major).
    pub world: [[f32; 4]; 4],
    /// Primitives drawn by this node's mesh.
    pub primitives: Vec<usize>,
    pub skin: Option<usize>,
}
impl ModelNode {
    /// Local translation · rotation · scale matrix (column-major).
    pub fn local_matrix(&self) -> [[f32; 4]; 4] {
        trs_matrix(self.translation, self.rotation, self.scale)
    }
}
/// Column-major `T * R * S` from a translation, unit `[x, y, z, w]`
/// quaternion and scale.
pub fn trs_matrix(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> [[f32; 4]; 4] {
    let [x, y, z, w] = q;
    let (x2, y2, z2) = (x + x, y + y, z + z);
    let (xx, yy, zz) = (x * x2, y * y2, z * z2);
    let (xy, xz, yz) = (x * y2, x * z2, y * z2);
    let (wx, wy, wz) = (w * x2, w * y2, w * z2);
    [
        [
            (1. - (yy + zz)) * s[0],
            (xy + wz) * s[0],
            (xz - wy) * s[0],
            0.,
        ],
        [
            (xy - wz) * s[1],
            (1. - (xx + zz)) * s[1],
            (yz + wx) * s[1],
            0.,
        ],
        [
            (xz + wy) * s[2],
            (yz - wx) * s[2],
            (1. - (xx + yy)) * s[2],
            0.,
        ],
        [t[0], t[1], t[2], 1.],
    ]
}
/// Column-major 4x4 product `a * b` (applies `b` first).
pub fn multiply_matrices(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|i| a[i][r] * b[c][i]).sum()))
}
/// A glTF skin: joints and their inverse bind matrices.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ModelSkin {
    pub name: String,
    /// Node indices; vertex joint indices refer to positions in this list.
    pub joints: Vec<usize>,
    /// One per joint; identity when the file omits them.
    pub inverse_bind_matrices: Vec<[[f32; 4]; 4]>,
    /// Optional common root node.
    pub skeleton: Option<usize>,
}
impl ModelSkin {
    /// Skinning palette `world(joint) * inverse_bind` from per-node world
    /// matrices (as produced by [`Model3D::world_transforms`]). Missing nodes
    /// use identity. Upload the result as the joint palette.
    pub fn joint_matrices(&self, world: &[[[f32; 4]; 4]]) -> Vec<[[f32; 4]; 4]> {
        self.joints
            .iter()
            .zip(&self.inverse_bind_matrices)
            .map(|(joint, inverse)| {
                multiply_matrices(world.get(*joint).copied().unwrap_or(IDENTITY), *inverse)
            })
            .collect()
    }
}
pub(crate) const IDENTITY: [[f32; 4]; 4] = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];
/// Animated node property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum ModelChannelTarget {
    Translation,
    Rotation,
    Scale,
}
/// Keyframe interpolation as authored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum ModelInterpolation {
    Step,
    Linear,
    /// Values are `[in_tangent, value, out_tangent]` triples per key.
    CubicSpline,
}
/// One animated property of one node. Vec3 values use the first three
/// components; rotations are `[x, y, z, w]`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelChannel {
    pub node: usize,
    pub target: ModelChannelTarget,
    pub interpolation: ModelInterpolation,
    /// Strictly non-decreasing key times in seconds.
    pub times: Vec<f32>,
    pub values: Vec<[f32; 4]>,
}
/// A named animation clip.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelAnimation {
    pub name: String,
    pub channels: Vec<ModelChannel>,
    /// Latest key time across channels.
    pub duration: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum TextureFilter {
    Nearest,
    Linear,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum TextureWrap {
    Clamp,
    Repeat,
    Mirror,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ModelSampler {
    pub min: TextureFilter,
    pub mag: TextureFilter,
    pub mip: Option<TextureFilter>,
    pub wrap_u: TextureWrap,
    pub wrap_v: TextureWrap,
}
impl Default for ModelSampler {
    fn default() -> Self {
        Self {
            min: TextureFilter::Linear,
            mag: TextureFilter::Linear,
            mip: Some(TextureFilter::Linear),
            wrap_u: TextureWrap::Repeat,
            wrap_v: TextureWrap::Repeat,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct ModelImage {
    pub width: u32,
    pub height: u32,
    pub pixels: ModelPixels,
}
#[derive(Clone, Debug, PartialEq)]
pub enum ModelPixels {
    /// Straight-alpha RGBA, 4 bytes a pixel, top row first.
    Rgba(Vec<u8>),
    /// As a graphics card reads it, with its smaller copies.
    Packed(PackedPicture),
}
impl From<PackedPicture> for ModelImage {
    fn from(packed: PackedPicture) -> Self {
        Self {
            width: packed.width(),
            height: packed.height(),
            pixels: ModelPixels::Packed(packed),
        }
    }
}
impl ModelImage {
    /// `rgba` is 4 bytes a pixel, top row first.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self {
            width,
            height,
            pixels: ModelPixels::Rgba(rgba),
        }
    }
    /// Its pixels as RGBA, unpacked if they are packed.
    pub fn rgba(&self) -> Cow<'_, [u8]> {
        match &self.pixels {
            ModelPixels::Rgba(rgba) => Cow::Borrowed(rgba),
            ModelPixels::Packed(packed) => Cow::Owned(packed.unpack(0).rgba),
        }
    }
    /// Some of its colors as RGBA, enough for an average: those of a smaller
    /// copy if there is one.
    pub fn sample(&self) -> Cow<'_, [u8]> {
        let ModelPixels::Packed(packed) = &self.pixels else {
            return self.rgba();
        };
        let is_small = |level: &usize| {
            let (width, height) = packed.level_size(*level);
            width.max(height) <= 64
        };
        let last = packed.levels().len() - 1;
        let level = (0..last).find(is_small).unwrap_or(last);
        Cow::Owned(packed.unpack(level).rgba)
    }
    /// The memory its pixels take.
    pub fn bytes(&self) -> usize {
        match &self.pixels {
            ModelPixels::Rgba(rgba) => rgba.len(),
            ModelPixels::Packed(packed) => packed.bytes(),
        }
    }
}
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ModelTexture {
    pub image: usize,
    pub sampler: ModelSampler,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum ModelAlpha {
    Opaque,
    Mask,
    Blend,
}
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct UvTransform {
    pub offset: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
}
impl Default for UvTransform {
    fn default() -> Self {
        Self {
            offset: [0.; 2],
            scale: [1.; 2],
            rotation: 0.,
        }
    }
}
impl UvTransform {
    pub fn apply(self, uv: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.rotation.sin_cos();
        [
            self.offset[0] + c * uv[0] * self.scale[0] - s * uv[1] * self.scale[1],
            self.offset[1] + s * uv[0] * self.scale[0] + c * uv[1] * self.scale[1],
        ]
    }
}
#[derive(Clone, Debug)]
#[cfg_attr(
    feature = "packed-models",
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct ModelMaterial {
    pub base_uv: UvTransform,
    pub normal_uv: UvTransform,
    /// UV transform of `emissive_texture` (KHR_texture_transform).
    pub emissive_uv: UvTransform,
    pub metallic_roughness_texture: Option<usize>,
    pub emissive_texture: Option<usize>,
    pub occlusion_texture: Option<usize>,
    /// How much of `occlusion_texture` counts, from 0 to 1.
    pub occlusion_strength: f32,
    pub name: String,
    pub base_color: [f32; 4],
    pub base_texture: Option<usize>,
    pub normal_texture: Option<usize>,
    pub normal_scale: f32,
    pub emissive: [f32; 3],
    /// How many times brighter `emissive` is in light that isn't cut off at
    /// white (KHR_materials_emissive_strength).
    pub emissive_strength: f32,
    pub metallic: f32,
    pub roughness: f32,
    pub alpha: ModelAlpha,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    pub unlit: bool,
    /// How much of the light goes through it, from 0 to 1
    /// (KHR_materials_transmission).
    pub transmission: f32,
    /// How far light goes through it, in units of the mesh. 0 is a thin pane
    /// (KHR_materials_volume).
    pub thickness: f32,
    /// The index of refraction: how much light bends on its way in. 1.5 is
    /// glass (KHR_materials_ior).
    pub refraction: f32,
}
impl ModelMaterial {
    pub fn validate(&self) -> Result<(), AssetError> {
        let unit = |v: f32| v.is_finite() && (0. ..=1.).contains(&v);
        if !self.base_color.iter().copied().all(unit)
            || !self.emissive.iter().all(|v| v.is_finite() && *v >= 0.)
            || !self.emissive_strength.is_finite()
            || self.emissive_strength < 0.
            || !unit(self.occlusion_strength)
            || !unit(self.metallic)
            || !unit(self.roughness)
            || !unit(self.alpha_cutoff)
            || !unit(self.transmission)
            || !(self.thickness.is_finite() && self.thickness >= 0.)
            || !(self.refraction.is_finite() && self.refraction >= 1.)
            || !self.normal_scale.is_finite()
            || self.normal_scale < 0.
            || !self
                .base_uv
                .offset
                .iter()
                .chain(&self.base_uv.scale)
                .chain(&self.normal_uv.offset)
                .chain(&self.normal_uv.scale)
                .chain(&self.emissive_uv.offset)
                .chain(&self.emissive_uv.scale)
                .chain([
                    &self.base_uv.rotation,
                    &self.normal_uv.rotation,
                    &self.emissive_uv.rotation,
                ])
                .all(|v| v.is_finite())
        {
            return Err(AssetError::new(
                AssetErrorKind::Loader,
                "invalid model material factors or UV transform",
            ));
        }
        Ok(())
    }
}
impl Default for ModelMaterial {
    fn default() -> Self {
        Self {
            base_uv: UvTransform::default(),
            normal_uv: UvTransform::default(),
            emissive_uv: UvTransform::default(),
            metallic_roughness_texture: None,
            emissive_texture: None,
            occlusion_texture: None,
            occlusion_strength: 1.,
            name: "default".into(),
            base_color: [1.; 4],
            base_texture: None,
            normal_texture: None,
            normal_scale: 1.,
            emissive: [0.; 3],
            emissive_strength: 1.,
            metallic: 1.,
            roughness: 1.,
            alpha: ModelAlpha::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
            unlit: false,
            transmission: 0.,
            thickness: 0.,
            refraction: 1.5,
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Model3D {
    pub primitives: Vec<ModelPrimitive>,
    pub instances: Vec<ModelInstance>,
    /// Full node hierarchy, indexed like the source file.
    pub nodes: Vec<ModelNode>,
    /// Imported skins (empty unless the loader imported animation data).
    pub skins: Vec<ModelSkin>,
    /// Imported animation clips (empty unless requested).
    pub animations: Vec<ModelAnimation>,
    pub materials: Vec<ModelMaterial>,
    pub images: Vec<ModelImage>,
    pub textures: Vec<ModelTexture>,
    pub warnings: Vec<String>,
    /// Pictures that a lenient load did without, and why: they are plain
    /// white.
    pub missing_images: Vec<(String, String)>,
    pub dependencies: Vec<AssetPath>,
    /// Its parts have the [`levels`](ModelPrimitive::levels) that they get.
    pub has_levels: bool,
}

/// In the warnings of every glTF model with shapes.
pub(crate) const KEEPS_PBR: &str =
    "PBR data is retained; classic rendering requires an explicit approximation policy";

impl Model3D {
    /// Reads the glTF model at `path`, also if it lacks some of its pictures
    /// (see [`missing_images`](Self::missing_images)), or the one that a
    /// [`MODEL_FILE`] names.
    #[cfg(feature = "gltf")]
    pub fn read(
        files: &crate::AssetFiles,
        path: &str,
    ) -> Result<crate::Handle<Self>, crate::AssetError> {
        Self::read_with(files, path, crate::GltfLoader::lenient())
    }

    /// Reads only the nodes and clips of the file at `path`, which can be
    /// without any shapes.
    #[cfg(feature = "gltf")]
    pub fn read_clips(
        files: &crate::AssetFiles,
        path: &str,
    ) -> Result<crate::Handle<Self>, crate::AssetError> {
        Self::read_with(files, path, crate::GltfLoader::clips())
    }

    /// [`read`](Self::read) with a loader of your own.
    #[cfg(feature = "gltf")]
    pub fn read_with(
        files: &crate::AssetFiles,
        path: &str,
        loader: crate::GltfLoader,
    ) -> Result<crate::Handle<Self>, crate::AssetError> {
        let mut named = None;
        if path.ends_with(MODEL_FILE) {
            let about = serde_json::from_str::<serde_json::Value>(&files.read_text(path)?);
            let about = about.ok().and_then(|about| {
                let model = about["model"].as_str()?;
                (!model.ends_with(MODEL_FILE)).then(|| model.to_owned())
            });
            let wrong = "has to name a glTF file as its \"model\"";
            named = Some(about.ok_or_else(|| {
                crate::AssetError::new(crate::AssetErrorKind::Loader, format!("{path}: {wrong}"))
            })?);
        }
        let mut server = crate::AssetServer::new();
        server.register(loader);
        server.mount("", files.source())?;
        server.load::<crate::GltfLoader>(named.as_deref().unwrap_or(path))
    }

    /// What its file has and the model does without:
    /// [`warnings`](Self::warnings) that say something about this file, and not
    /// the reminder about realistic materials that every model has.
    pub fn left_out(&self) -> impl Iterator<Item = &str> {
        let warnings = self.warnings.iter().map(String::as_str);
        warnings.filter(|warning| *warning != KEEPS_PBR)
    }

    /// Node index by name.
    pub fn node_index(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|node| node.name == name)
    }
    /// World matrices for every node from per-node local matrices, e.g. an
    /// animated pose. `local(node)` returning `None` keeps the authored
    /// local transform. Parents are resolved first, so rigid-part rigs can
    /// rotate a node about its pivot and carry its children along.
    pub fn world_transforms(
        &self,
        local: impl Fn(usize) -> Option<[[f32; 4]; 4]>,
    ) -> Vec<[[f32; 4]; 4]> {
        let mut world = vec![None; self.nodes.len()];
        for index in 0..self.nodes.len() {
            // Walk up to the first resolved ancestor, then resolve downwards.
            let mut chain = vec![index];
            while let Some(parent) = self.nodes[*chain.last().unwrap()].parent {
                if world[parent].is_some() || chain.contains(&parent) {
                    break;
                }
                chain.push(parent);
            }
            for &node in chain.iter().rev() {
                if world[node].is_some() {
                    continue;
                }
                let matrix = local(node).unwrap_or_else(|| self.nodes[node].local_matrix());
                let parent = self.nodes[node]
                    .parent
                    .and_then(|parent| world[parent])
                    .unwrap_or(IDENTITY);
                world[node] = Some(multiply_matrices(parent, matrix));
            }
        }
        world.into_iter().map(|m| m.unwrap_or(IDENTITY)).collect()
    }
}
impl Asset for Model3D {
    fn dependencies(&self) -> Vec<AssetPath> {
        self.dependencies.clone()
    }
    fn memory_size(&self) -> usize {
        self.images.iter().map(ModelImage::bytes).sum::<usize>()
            + self
                .primitives
                .iter()
                .map(|p| {
                    p.vertices.len() * std::mem::size_of::<ModelVertex>()
                        + p.indices.len() * 4
                        + p.levels.iter().map(|l| l.indices.len() * 4).sum::<usize>()
                        + p.name.len()
                })
                .sum::<usize>()
            + self.instances.len() * std::mem::size_of::<ModelInstance>()
            + self.nodes.len() * std::mem::size_of::<ModelNode>()
            + self
                .primitives
                .iter()
                .filter_map(|p| p.skin.as_ref())
                .map(|s| s.joints.len() * 24)
                .sum::<usize>()
            + self
                .animations
                .iter()
                .flat_map(|a| &a.channels)
                .map(|c| c.times.len() * 4 + c.values.len() * 16)
                .sum::<usize>()
            + self.materials.len() * std::mem::size_of::<ModelMaterial>()
    }
}
#[derive(Clone, Copy, Debug)]
pub struct ModelLimits {
    pub max_source_bytes: usize,
    pub max_total_buffer_bytes: usize,
    pub max_vertices: usize,
    pub max_indices: usize,
    pub max_primitives: usize,
    pub max_instances: usize,
    pub max_materials: usize,
    pub max_images: usize,
    pub max_image_dimension: u32,
    pub max_decoded_image_bytes: usize,
    pub max_nodes: usize,
    pub max_depth: usize,
    /// Joints per skin.
    pub max_joints: usize,
    /// Total animation keyframes across all channels.
    pub max_keyframes: usize,
}
impl Default for ModelLimits {
    fn default() -> Self {
        Self {
            max_source_bytes: 32 * 1024 * 1024,
            max_total_buffer_bytes: 64 * 1024 * 1024,
            max_vertices: 1_000_000,
            max_indices: 3_000_000,
            max_primitives: 1024,
            max_instances: 4096,
            max_materials: 256,
            max_images: 64,
            max_image_dimension: 4096,
            max_decoded_image_bytes: 128 * 1024 * 1024,
            max_nodes: 4096,
            max_depth: 128,
            max_joints: 256,
            max_keyframes: 1_000_000,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MipColor {
    Srgb,
    Linear,
    Normal,
}
impl ModelImage {
    /// CPU-generated mips with explicit color/normal semantics; every backend uploads the same bytes.
    pub fn mip_chain(
        &self,
        color: MipColor,
        generate: bool,
        max_bytes: usize,
    ) -> Result<Vec<Self>, AssetError> {
        let len = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| AssetError::new(AssetErrorKind::Budget, "image size overflow"))?;
        let whole = self.rgba();
        if self.width == 0 || self.height == 0 || len != whole.len() {
            return Err(AssetError::new(
                AssetErrorKind::Loader,
                "invalid RGBA image",
            ));
        }
        if len > max_bytes {
            return Err(AssetError::new(
                AssetErrorKind::Budget,
                "mipmap budget exceeded",
            ));
        }
        let mut levels: Vec<(u32, u32, Cow<'_, [u8]>)> = vec![(self.width, self.height, whole)];
        let mut used = len;
        while let (true, Some((wide, high, from))) = (generate, levels.last())
            && (*wide > 1 || *high > 1)
        {
            let width = (wide / 2).max(1);
            let height = (high / 2).max(1);
            let bytes = width as usize * height as usize * 4;
            used = used
                .checked_add(bytes)
                .ok_or_else(|| AssetError::new(AssetErrorKind::Budget, "mipmap budget overflow"))?;
            if used > max_bytes {
                return Err(AssetError::new(
                    AssetErrorKind::Budget,
                    "mipmap budget exceeded",
                ));
            }
            let mut rgba = Vec::with_capacity(bytes);
            for y in 0..height {
                for x in 0..width {
                    // Include every source texel for odd dimensions rather than dropping the final row/column.
                    let mut sum = [0f32; 4];
                    let mut count = 0.;
                    for sy in y * high / height..(y + 1) * high / height {
                        for sx in x * wide / width..(x + 1) * wide / width {
                            for (c, out) in sum.iter_mut().enumerate() {
                                let value = from[((sy * wide + sx) * 4) as usize + c] as f32 / 255.;
                                *out += if c < 3 {
                                    match color {
                                        MipColor::Srgb => decode(value),
                                        MipColor::Normal => value * 2. - 1.,
                                        MipColor::Linear => value,
                                    }
                                } else {
                                    value
                                };
                            }
                            count += 1.;
                        }
                    }
                    for v in &mut sum {
                        *v /= count;
                    }
                    if color == MipColor::Normal {
                        let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
                        if length > 1e-6 {
                            for v in &mut sum[..3] {
                                *v /= length;
                            }
                        } else {
                            sum[..3].copy_from_slice(&[0., 0., 1.]);
                        }
                    }
                    for (c, v) in sum.into_iter().enumerate() {
                        let v = if c < 3 {
                            match color {
                                MipColor::Srgb => encode(v),
                                MipColor::Normal => v * 0.5 + 0.5,
                                MipColor::Linear => v,
                            }
                        } else {
                            v
                        };
                        rgba.push((v.clamp(0., 1.) * 255.).round() as u8);
                    }
                }
            }
            levels.push((width, height, Cow::Owned(rgba)));
        }
        let made = levels
            .into_iter()
            .map(|(w, h, rgba)| Self::new(w, h, rgba.into_owned()));
        Ok(made.collect())
    }
}
/// One picture for a renderer out of pictures of how open places are (its red
/// is used), how rough (green) and how metallic (blue). Gray
/// pictures work for each, as do ones that hold several. `None` without any.
pub fn finish_image(
    occlusion: Option<&ModelImage>,
    roughness: Option<&ModelImage>,
    metal: Option<&ModelImage>,
) -> Option<ModelImage> {
    // One picture for all three is what a card may read as it is.
    if let (Some(all), Some(b), Some(c)) = (occlusion, roughness, metal)
        && std::ptr::eq(all, b)
        && std::ptr::eq(all, c)
        && matches!(all.pixels, ModelPixels::Packed(_))
    {
        return Some(all.clone());
    }
    let from = [occlusion, roughness, metal].map(|image| {
        let image = image?;
        let rgba = image.rgba();
        (rgba.len() >= image.width as usize * image.height as usize * 4).then_some((image, rgba))
    });
    let width = from.iter().flatten().map(|(i, _)| i.width).max()?;
    let height = from.iter().flatten().map(|(i, _)| i.height).max()?;
    let mut rgba = vec![255; width as usize * height as usize * 4];
    for (c, image) in from.iter().enumerate() {
        let Some((image, pixels)) = image else {
            continue;
        };
        let row = |y: u32| (y * image.height / height * image.width) as usize;
        for y in 0..height {
            let row = row(y);
            let line = &mut rgba[(y * width) as usize * 4..][..width as usize * 4];
            for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = x * image.width as usize / width as usize;
                pixel[c] = pixels[(row + x) * 4 + c];
            }
        }
    }
    Some(ModelImage::new(width, height, rgba))
}
fn decode(x: f32) -> f32 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn encode(x: f32) -> f32 {
    if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }
}
