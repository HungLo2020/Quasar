//! Bounded glTF 2.0/GLB decoding. All I/O passes through LoadContext mounts.
use crate::{AssetError, AssetErrorKind, AssetLoader, LoadContext, model::*};
use base64::Engine;
use gltf::accessor::{DataType, Dimensions};
use quasar_pictures::PackedPicture;
use std::io::Cursor;
#[derive(Clone, Debug, Default)]
pub struct GltfLoader {
    pub limits: ModelLimits,
    pub scene: Option<usize>,
    /// Explicitly import authored default transforms while leaving animation clips unevaluated.
    pub allow_animation_default_pose: bool,
    /// Import skins (joints, inverse bind matrices, per-vertex `JOINTS_0` /
    /// `WEIGHTS_0`) and animation channels into [`Model3D::skins`] and
    /// [`Model3D::animations`] instead of rejecting them. Off by default so
    /// the static loader keeps rejecting files it would otherwise draw in
    /// their bind pose without warning.
    pub import_animation: bool,
    /// Load the rest of a file that uses something unsupported instead of
    /// rejecting it: morph targets, second UV sets, lines and points are
    /// left out, each named in [`Model3D::warnings`]. In a mesh without
    /// normals a triangle without an area gets one that points up, and a
    /// vertex whose joint weights are all zero follows its first joint.
    /// A picture file that isn't there is white, and named in
    /// [`Model3D::missing_images`].
    pub lenient: bool,
    /// Only the nodes and the animation clips, without shapes, pictures and
    /// materials. The file doesn't need to have any.
    pub clips_only: bool,
    /// Also take a file that only has clips for other models, as
    /// [`clips_only`](Self::clips_only) reads it. That is one with clips and
    /// without a node that has a mesh; with a mesh, broken or not, it has to
    /// load as a model.
    pub shapes_optional: bool,
}

/// The extensions of glTF that are read. Where only a part of one is,
/// `left_out` says so, and a file that requires it doesn't load.
const READ: [&str; 5] = [
    "KHR_materials_emissive_strength",
    "KHR_materials_ior",
    "KHR_materials_transmission",
    "KHR_materials_unlit",
    "KHR_texture_transform",
];
/// Read, but light loses its color on the way through a thing only roughly as
/// the extension wants it, so a file can't require it.
const ROUGHLY_READ: [&str; 1] = ["KHR_materials_volume"];

impl GltfLoader {
    /// A loader for files whose clips belong to another model.
    pub fn clips() -> Self {
        Self {
            clips_only: true,
            ..Self::lenient()
        }
    }

    /// A loader for models as artists export them: skins and animation
    /// clips are imported, and what isn't supported is left out with a
    /// warning in [`Model3D::warnings`] (see [`GltfLoader::lenient`]).
    pub fn lenient() -> Self {
        Self {
            import_animation: true,
            lenient: true,
            ..Self::default()
        }
    }
    /// A loader that imports skins and animation clips.
    pub fn animated() -> Self {
        Self {
            import_animation: true,
            ..Self::default()
        }
    }
}
fn error(message: impl Into<String>) -> AssetError {
    AssetError::new(AssetErrorKind::Loader, message)
}
fn budget(message: &str) -> AssetError {
    AssetError::new(AssetErrorKind::Budget, message)
}
fn static_only() -> AssetError {
    error(
        "this static-model loader does not support skins or animation clips; set import_animation",
    )
}
impl AssetLoader for GltfLoader {
    type Asset = Model3D;
    fn max_source_bytes(&self) -> usize {
        self.limits.max_source_bytes
    }
    fn load(&self, context: &LoadContext<'_>) -> Result<Model3D, AssetError> {
        self.decode(context).map_err(|e| match e.path() {
            // A file the model needs: say which.
            Some(file) if file != context.path() => AssetError::at(
                e.kind(),
                context.path(),
                format!("needs {file}: {}", e.message()),
            ),
            _ => AssetError::at(e.kind(), context.path(), e.message()),
        })
    }
}
impl GltfLoader {
    /// Reads a file that [`Model3D::pack`] made, as if it were the glTF file
    /// that it came from.
    fn unpack(&self, file: &[u8]) -> Result<Model3D, AssetError> {
        if self.scene.is_some() {
            return Err(error("a packed model has only its default scene"));
        }
        let mut model = Model3D::unpack(file, &self.limits, self.clips_only)?;
        let other_clips = self.shapes_optional && !model.animations.is_empty();
        if !self.clips_only && !other_clips && model.primitives.is_empty() {
            return Err(error("model has no triangle geometry"));
        }
        if self.import_animation {
            return Ok(model);
        }
        let clips = std::mem::take(&mut model.animations).len();
        if !model.skins.is_empty() || (clips > 0 && !self.allow_animation_default_pose) {
            return Err(static_only());
        }
        Ok(model)
    }

    fn decode(&self, c: &LoadContext<'_>) -> Result<Model3D, AssetError> {
        let l = self.limits;
        if c.bytes().len() > l.max_source_bytes {
            return Err(budget("model source exceeds byte budget"));
        }
        if l.max_source_bytes == 0
            || l.max_nodes == 0
            || l.max_depth == 0
            || l.max_image_dimension == 0
        {
            return Err(budget("model limits must be positive"));
        }
        if Model3D::is_packed(c.bytes()) {
            return self.unpack(c.bytes());
        }
        let file =
            gltf::Gltf::from_slice(c.bytes()).map_err(|e| error(format!("invalid glTF: {e}")))?;
        for extension in file.extensions_required() {
            if !READ.contains(&extension) {
                return Err(error(format!("unsupported required extension {extension}")));
            }
        }
        if file.nodes().len() > l.max_nodes
            || file.materials().len().saturating_add(1) > l.max_materials
            || file.images().len() > l.max_images
            || file.textures().len() > l.max_images.saturating_mul(4)
        {
            return Err(budget("model node/material/image budget exceeded"));
        }
        if !self.import_animation
            && (file.skins().len() != 0
                || (file.animations().len() != 0 && !self.allow_animation_default_pose))
        {
            return Err(static_only());
        }
        check_graph(&file, l.max_depth)?;
        let buffers = read_buffers(&file, c, l.max_total_buffer_bytes)?;
        check_accessors(&file, &buffers, self.lenient)?;
        let mut model = Model3D::default();
        if file.animations().len() != 0 && !self.import_animation {
            model.warnings.push(format!(
                "{} animation clips not evaluated: default-pose import explicitly enabled",
                file.animations().len()
            ));
        }
        let has_shapes = file.nodes().any(|node| node.mesh().is_some());
        let other_clips = self.shapes_optional && !has_shapes && file.animations().len() != 0;
        if self.clips_only || other_clips {
            self.import_nodes(&file, &[], &mut model)?;
            self.import_animations(&file, &buffers, &mut model)?;
            model.dependencies = c.read_dependencies();
            return Ok(model);
        }
        name_unread_extensions(&file, &mut model);
        self.read_images(&file, c, &buffers, &mut model)?;
        model.textures = read_textures(&file);
        self.read_materials(&file, &mut model)?;
        // The material of geometry without one.
        model.materials.push(ModelMaterial::default());
        let mut meshes = Vec::new();
        let mut used = Used::default();
        for mesh in file.meshes() {
            let name = mesh.name().unwrap_or("mesh");
            let mut mesh_parts = Vec::new();
            for primitive in mesh.primitives() {
                mesh_parts.extend(
                    self.read_primitive(name, &primitive, &buffers, &mut used, &mut model)?,
                );
            }
            meshes.push(mesh_parts);
        }
        self.place_instances(&file, &meshes, &mut model)?;
        if model.primitives.is_empty() {
            return Err(error("model has no triangle geometry"));
        }
        self.import_nodes(&file, &meshes, &mut model)?;
        if self.import_animation {
            self.import_skins(&file, &buffers, &mut model)?;
            self.import_animations(&file, &buffers, &mut model)?;
        }
        model.dependencies = c.read_dependencies();
        // Many materials may have the same one.
        let mut said = std::collections::BTreeSet::new();
        model
            .warnings
            .retain(|warning| said.insert(warning.clone()));
        model.warnings.push(KEEPS_PBR.into());
        Ok(model)
    }
}

/// What the primitives read so far take of the limits.
#[derive(Default)]
struct Used {
    vertices: usize,
    indices: usize,
}

/// Warns of the extensions that a file uses and that aren't read. glTF
/// allows to go on without them.
fn name_unread_extensions(file: &gltf::Gltf, model: &mut Model3D) {
    for extension in file.extensions_used() {
        if READ.contains(&extension) || ROUGHLY_READ.contains(&extension) {
            continue;
        }
        let uses = |m: &gltf::Material<'_>| m.extension_value(extension).is_some();
        let users = file.materials().filter(uses);
        let users: Vec<_> = users
            .map(|m| m.name().unwrap_or("material").to_owned())
            .collect();
        let of = match users.len() {
            0 => String::new(),
            1..=3 => format!(" of {}", users.join(", ")),
            count => format!(" of {} and {} more", users[..3].join(", "), count - 3),
        };
        let warning = format!("the extension {extension}{of} is not supported and left out");
        model.warnings.push(warning);
    }
}

/// Says `what` becomes of something in `extension`: a warning, or an error when
/// the file requires the extension.
fn left_out(
    file: &gltf::Gltf,
    model: &mut Model3D,
    extension: &str,
    what: &str,
) -> Result<(), AssetError> {
    if file.extensions_required().any(|e| e == extension) {
        return Err(error(format!("the file requires {extension}, but {what}")));
    }
    model.warnings.push(what.into());
    Ok(())
}

const TRANSFORM: &str = "KHR_texture_transform";

/// The placement of a normal or occlusion texture, which `gltf` doesn't read.
fn raw_transform(value: Option<&serde_json::Value>) -> Result<UvTransform, AssetError> {
    #[derive(serde::Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Raw {
        offset: [f32; 2],
        rotation: f32,
        scale: [f32; 2],
        tex_coord: u32,
    }
    impl Default for Raw {
        fn default() -> Self {
            let UvTransform {
                offset,
                scale,
                rotation,
            } = UvTransform::default();
            Self {
                offset,
                rotation,
                scale,
                tex_coord: 0,
            }
        }
    }
    let raw = value.cloned().map(serde_json::from_value::<Raw>);
    let raw = raw
        .transpose()
        .map_err(|e| error(format!("{TRANSFORM}: {e}")))?;
    let raw = raw.unwrap_or_default();
    if raw.tex_coord != 0 {
        return Err(error("texture transform requires TEXCOORD_0"));
    }
    Ok(UvTransform {
        offset: raw.offset,
        scale: raw.scale,
        rotation: raw.rotation,
    })
}

fn transform(t: Option<gltf::texture::TextureTransform<'_>>) -> Result<UvTransform, AssetError> {
    let Some(t) = t else {
        return Ok(UvTransform::default());
    };
    if t.tex_coord().is_some_and(|set| set != 0) {
        return Err(error("texture transform requires TEXCOORD_0"));
    }
    Ok(UvTransform {
        offset: t.offset(),
        scale: t.scale(),
        rotation: t.rotation(),
    })
}

impl GltfLoader {
    fn read_images(
        &self,
        file: &gltf::Gltf,
        c: &LoadContext<'_>,
        buffers: &[Vec<u8>],
        model: &mut Model3D,
    ) -> Result<(), AssetError> {
        let l = self.limits;
        let mut image_bytes = 0usize;
        for image in file.images() {
            let bytes = match image.source() {
                gltf::image::Source::Uri { uri, .. } => {
                    match read_uri(c, uri, l.max_source_bytes) {
                        Ok(bytes) => bytes,
                        // The shape is worth seeing without it.
                        Err(e) if self.lenient && e.path().is_some_and(|p| p != c.path()) => {
                            let file = e.path().map(ToString::to_string);
                            let missing = (file.unwrap_or_default(), e.message().to_owned());
                            model.missing_images.push(missing);
                            model.images.push(ModelImage::new(1, 1, vec![255; 4]));
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                gltf::image::Source::View { view, .. } => buffers[view.buffer().index()]
                    [view.offset()..view.offset() + view.length()]
                    .to_vec(),
            };
            if PackedPicture::is(&bytes) {
                let most = l.max_decoded_image_bytes.saturating_sub(image_bytes);
                let packed = PackedPicture::read(&bytes, most).map_err(|e| error(e.to_string()))?;
                if packed.width().max(packed.height()) > l.max_image_dimension {
                    return Err(budget("a picture is larger than the limit"));
                }
                image_bytes += packed.bytes();
                model.images.push(packed.into());
                continue;
            }
            let mut reader = image::ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .map_err(|e| error(e.to_string()))?;
            if !matches!(
                reader.format(),
                Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
            ) {
                return Err(error("model images must be PNG, JPEG or KTX2"));
            }
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(l.max_image_dimension);
            limits.max_image_height = Some(l.max_image_dimension);
            limits.max_alloc = Some(l.max_decoded_image_bytes.saturating_sub(image_bytes) as u64);
            reader.limits(limits);
            let decoder = reader.into_decoder().map_err(|e| error(e.to_string()))?;
            use image::ImageDecoder;
            let (width, height) = decoder.dimensions();
            let required = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| budget("image byte overflow"))?;
            image_bytes = image_bytes
                .checked_add(required)
                .ok_or_else(|| budget("image byte overflow"))?;
            if image_bytes > l.max_decoded_image_bytes {
                return Err(budget("decoded image byte budget exceeded"));
            }
            let decoded = image::DynamicImage::from_decoder(decoder)
                .map_err(|e| error(e.to_string()))?
                .into_rgba8();
            model
                .images
                .push(ModelImage::new(width, height, decoded.into_raw()));
        }
        Ok(())
    }

    fn read_materials(&self, file: &gltf::Gltf, model: &mut Model3D) -> Result<(), AssetError> {
        for material in file.materials() {
            let pbr = material.pbr_metallic_roughness();
            let base = pbr.base_color_texture();
            let normal = material.normal_texture();
            let emissive = material.emissive_texture();
            let occlusion = material.occlusion_texture();
            let metal = pbr.metallic_roughness_texture();
            if base.as_ref().is_some_and(|t| t.tex_coord() != 0)
                || normal.as_ref().is_some_and(|t| t.tex_coord() != 0)
                || emissive.as_ref().is_some_and(|t| t.tex_coord() != 0)
                || occlusion.as_ref().is_some_and(|t| t.tex_coord() != 0)
                || metal.as_ref().is_some_and(|t| t.tex_coord() != 0)
            {
                if !self.lenient {
                    return Err(error("only TEXCOORD_0 is supported"));
                }
                model
                    .warnings
                    .push("textures on a second set of UVs are left out".into());
            }
            // Keep the textures the first set of UVs can place.
            let base = base.filter(|t| t.tex_coord() == 0);
            let normal = normal.filter(|t| t.tex_coord() == 0);
            let emissive = emissive.filter(|t| t.tex_coord() == 0);
            let occlusion = occlusion.filter(|t| t.tex_coord() == 0);
            let metal = metal.filter(|t| t.tex_coord() == 0);
            let base_uv = base.as_ref().map(|t| transform(t.texture_transform()));
            let metal_uv = metal.as_ref().map(|t| transform(t.texture_transform()));
            let emissive_uv = emissive.as_ref().map(|t| transform(t.texture_transform()));
            let normal_uv = (normal.as_ref()).map(|t| raw_transform(t.extension_value(TRANSFORM)));
            let occlusion_uv =
                (occlusion.as_ref()).map(|t| raw_transform(t.extension_value(TRANSFORM)));
            let uvs = [base_uv, normal_uv, metal_uv, occlusion_uv, emissive_uv];
            let [base_uv, normal_uv, metal_uv, occlusion_uv, emissive_uv] =
                uvs.map(Option::transpose);
            let (normal_uv, metal_uv, occlusion_uv) = (normal_uv?, metal_uv?, occlusion_uv?);
            let emissive_uv = emissive_uv?;
            // A surface has one placement for all of its textures.
            let others = [normal_uv, metal_uv, occlusion_uv];
            let mut all = [base_uv?].into_iter().chain(others).chain([emissive_uv]);
            let base_uv = all.clone().flatten().next().unwrap_or_default();
            if !self.lenient && others.iter().flatten().any(|uv| *uv != base_uv) {
                return Err(error(
                    "the textures of a material have to be placed like its color texture",
                ));
            }
            if all.any(|uv| uv.is_some_and(|uv| uv != base_uv)) {
                let what = "all textures of a material are placed like its color texture";
                left_out(file, model, TRANSFORM, what)?;
            }
            let glass = material.transmission();
            let volume = material.volume();
            let has_picture =
                |g: &gltf::material::Transmission<'_>| g.transmission_texture().is_some();
            if glass.as_ref().is_some_and(has_picture) {
                let what = "pictures of transmission are left out";
                left_out(file, model, "KHR_materials_transmission", what)?;
            }
            if (volume.as_ref()).is_some_and(|v| v.thickness_texture().is_some()) {
                let what = "pictures of thickness are left out";
                left_out(file, model, "KHR_materials_volume", what)?;
            }
            // 0 is for things that only mirror.
            if material.ior().is_some_and(|ior| ior < 1.) {
                let what = "indices of refraction below 1 are read as 1";
                left_out(file, model, "KHR_materials_ior", what)?;
            }
            let thickness = volume.as_ref().map_or(0., |v| v.thickness_factor());
            let mut base_color = pbr.base_color_factor();
            // The color that light gets on its way through, all of it at once.
            if let Some(v) = volume.filter(|_| thickness > 0. && glass.is_some()) {
                let far = thickness / v.attenuation_distance();
                for (c, left) in base_color.iter_mut().zip(v.attenuation_color()) {
                    *c *= left.powf(far);
                }
            }
            let m = ModelMaterial {
                name: material.name().unwrap_or("material").into(),
                base_color,
                base_texture: base.map(|t| t.texture().index()),
                normal_texture: normal.as_ref().map(|t| t.texture().index()),
                normal_scale: normal.map_or(1., |t| t.scale()),
                emissive: material.emissive_factor(),
                emissive_strength: material.emissive_strength().unwrap_or(1.),
                metallic: pbr.metallic_factor(),
                roughness: pbr.roughness_factor(),
                alpha: match material.alpha_mode() {
                    gltf::material::AlphaMode::Opaque => ModelAlpha::Opaque,
                    gltf::material::AlphaMode::Mask => ModelAlpha::Mask,
                    gltf::material::AlphaMode::Blend => ModelAlpha::Blend,
                },
                alpha_cutoff: material.alpha_cutoff().unwrap_or(0.5),
                double_sided: material.double_sided(),
                unlit: material.unlit(),
                transmission: glass.as_ref().map_or(0., |g| g.transmission_factor()),
                thickness,
                refraction: material.ior().map_or(1.5, |i| i.max(1.)),
                base_uv,
                normal_uv: base_uv,
                metallic_roughness_texture: metal.map(|t| t.texture().index()),
                emissive_texture: emissive.map(|t| t.texture().index()),
                emissive_uv: emissive_uv.unwrap_or_default(),
                occlusion_strength: occlusion.as_ref().map_or(1., |t| t.strength()),
                occlusion_texture: occlusion.map(|t| t.texture().index()),
            };
            m.validate()?;
            model.materials.push(m);
        }
        Ok(())
    }

    /// Adds one part of the mesh `name` to the model and returns its index, or
    /// `None` for one that is left out.
    fn read_primitive(
        &self,
        name: &str,
        primitive: &gltf::Primitive<'_>,
        buffers: &[Vec<u8>],
        used: &mut Used,
        model: &mut Model3D,
    ) -> Result<Option<usize>, AssetError> {
        let l = self.limits;
        let default_material = model.materials.len() - 1;
        if model.primitives.len() >= l.max_primitives {
            return Err(budget("primitive budget exceeded"));
        }
        let triangles = primitive.mode() == gltf::mesh::Mode::Triangles;
        let morphs = primitive.morph_targets().next().is_some();
        if self.lenient && !triangles {
            model
                .warnings
                .push("lines, points and triangle strips are left out".into());
            return Ok(None);
        }
        if self.lenient && morphs {
            model
                .warnings
                .push("morph targets are left out: the base shape is shown".into());
        } else if !triangles || morphs {
            return Err(error(
                "only triangle primitives without morph targets are supported",
            ));
        }
        let count = primitive
            .get(&gltf::Semantic::Positions)
            .ok_or_else(|| error("primitive has no POSITION"))?
            .count();
        if count == 0 || count > l.max_vertices {
            return Err(budget("vertex count exceeds budget"));
        }
        let position = primitive.get(&gltf::Semantic::Positions).unwrap();
        if position.data_type() != DataType::F32
            || position.dimensions() != Dimensions::Vec3
            || position.normalized()
        {
            return Err(error("POSITION must be unnormalized float VEC3"));
        }
        if let Some(a) = primitive.get(&gltf::Semantic::Normals)
            && (a.count() != count
                || a.data_type() != DataType::F32
                || a.dimensions() != Dimensions::Vec3
                || a.normalized())
        {
            return Err(error("NORMAL must match POSITION as float VEC3"));
        }
        if let Some(a) = primitive.get(&gltf::Semantic::TexCoords(0))
            && (a.count() != count
                || a.dimensions() != Dimensions::Vec2
                || !matches!(a.data_type(), DataType::F32 | DataType::U8 | DataType::U16)
                || (a.data_type() != DataType::F32 && !a.normalized()))
        {
            return Err(error("TEXCOORD_0 has unsupported type or count"));
        }
        if let Some(a) = primitive.indices()
            && (a.dimensions() != Dimensions::Scalar
                || a.normalized()
                || !matches!(a.data_type(), DataType::U8 | DataType::U16 | DataType::U32))
        {
            return Err(error("indices must be unsigned scalar integers"));
        }
        let index_count = primitive.indices().map_or(count, |i| i.count());
        if index_count == 0
            || !index_count.is_multiple_of(3)
            || index_count > l.max_indices.saturating_sub(used.indices)
        {
            return Err(budget("triangle/index budget exceeded"));
        }
        let reader = primitive.reader(|b| Some(buffers[b.index()].as_slice()));
        let positions: Vec<_> = reader
            .read_positions()
            .ok_or_else(|| error("unsupported POSITION component type"))?
            .collect();
        let inds: Vec<u32> = reader
            .read_indices()
            .map_or_else(|| (0..count as u32).collect(), |i| i.into_u32().collect());
        if positions.len() != count
            || inds.iter().any(|i| *i as usize >= count)
            || positions.iter().flatten().any(|v| !v.is_finite())
        {
            return Err(error("invalid positions or indices"));
        }
        let normals = reader.read_normals().map(|n| n.collect::<Vec<_>>());
        let uv = reader
            .read_tex_coords(0)
            .map(|v| v.into_f32().collect::<Vec<_>>());
        if normals
            .as_ref()
            .is_some_and(|n| n.len() != count || n.iter().flatten().any(|v| !v.is_finite()))
            || uv
                .as_ref()
                .is_some_and(|n| n.len() != count || n.iter().flatten().any(|v| !v.is_finite()))
        {
            return Err(error("invalid normals/UVs"));
        }
        // COLOR_0 (RGB or RGBA; float or normalised integers) is linear.
        if let Some(a) = primitive.get(&gltf::Semantic::Colors(0)) {
            check_type(
                &a,
                "COLOR_0",
                &[DataType::F32, DataType::U8, DataType::U16],
                &[Dimensions::Vec3, Dimensions::Vec4],
            )?;
        }
        let colors = reader
            .read_colors(0)
            .map(|c| c.into_rgba_f32().collect::<Vec<_>>());
        if colors
            .as_ref()
            .is_some_and(|c| c.len() != count || c.iter().flatten().any(|v| !v.is_finite()))
        {
            return Err(error("invalid COLOR_0"));
        }
        let skin_weights = if self.import_animation {
            read_skin_weights(&reader, primitive, count, self.lenient)?
        } else {
            None
        };
        let material = primitive.material().index().unwrap_or(default_material);
        if uv.is_none()
            && !self.lenient
            && (model.materials[material].base_texture.is_some()
                || model.materials[material].normal_texture.is_some())
        {
            return Err(error("textured primitive has no TEXCOORD_0"));
        }
        let final_count = if normals.is_some() {
            count
        } else {
            index_count
        };
        if final_count > l.max_vertices.saturating_sub(used.vertices) {
            return Err(budget("decoded vertex budget exceeded"));
        }
        let mut skin_out = skin_weights.clone();
        let mut colors_out = colors.clone();
        let (verts, inds) = if let Some(normals) = normals {
            (
                positions
                    .iter()
                    .enumerate()
                    .map(|(i, p)| ModelVertex {
                        position: *p,
                        normal: normals[i],
                        uv: uv.as_ref().map_or([0.; 2], |u| u[i]),
                    })
                    .collect(),
                inds,
            )
        } else {
            let mut verts = Vec::with_capacity(final_count);
            for face in inds.as_chunks::<3>().0 {
                let a = positions[face[0] as usize];
                let b = positions[face[1] as usize];
                let c = positions[face[2] as usize];
                let ab = std::array::from_fn::<_, 3, _>(|i| f64::from(b[i]) - f64::from(a[i]));
                let ac = std::array::from_fn::<_, 3, _>(|i| f64::from(c[i]) - f64::from(a[i]));
                let n = [
                    ab[1] * ac[2] - ab[2] * ac[1],
                    ab[2] * ac[0] - ab[0] * ac[2],
                    ab[0] * ac[1] - ab[1] * ac[0],
                ];
                let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
                let flat = length == 0. || !length.is_finite();
                if flat && !self.lenient {
                    return Err(error("cannot generate a normal for a degenerate triangle"));
                }
                for i in face {
                    verts.push(ModelVertex {
                        position: positions[*i as usize],
                        normal: if flat {
                            [0., 1., 0.]
                        } else {
                            n.map(|v| (v / length) as f32)
                        },
                        uv: uv.as_ref().map_or([0.; 2], |u| u[*i as usize]),
                    });
                }
            }
            if let Some(colors) = &colors {
                colors_out = Some(inds.iter().map(|i| colors[*i as usize]).collect());
            }
            if let Some(skin) = &skin_weights {
                skin_out = Some(ModelSkinWeights {
                    joints: inds.iter().map(|i| skin.joints[*i as usize]).collect(),
                    weights: inds.iter().map(|i| skin.weights[*i as usize]).collect(),
                });
            }
            (verts, (0..final_count as u32).collect())
        };
        used.vertices += final_count;
        used.indices += index_count;
        model.primitives.push(ModelPrimitive {
            name: name.into(),
            vertices: verts,
            indices: inds,
            material,
            skin: skin_out,
            colors: colors_out,
            levels: Vec::new(),
        });
        Ok(Some(model.primitives.len() - 1))
    }

    fn place_instances(
        &self,
        file: &gltf::Gltf,
        meshes: &[Vec<usize>],
        model: &mut Model3D,
    ) -> Result<(), AssetError> {
        let l = self.limits;
        let scene = if let Some(index) = self.scene {
            Some(
                file.scenes()
                    .nth(index)
                    .ok_or_else(|| error("selected scene is missing"))?,
            )
        } else {
            file.default_scene().or_else(|| file.scenes().next())
        };
        if let Some(scene) = scene {
            let mut stack: Vec<_> = scene
                .nodes()
                .map(|n| (n, IDENTITY, Vec::<usize>::new()))
                .collect();
            // Reverse roots/children so extracted draws retain the authored order.
            stack.reverse();
            while let Some((node, parent, mut ancestors)) = stack.pop() {
                if ancestors.len() >= l.max_depth || ancestors.contains(&node.index()) {
                    return Err(error("node graph is cyclic or exceeds depth budget"));
                }
                let transform = multiply_matrices(parent, node.transform().matrix());
                if transform.iter().flatten().any(|v| !v.is_finite())
                    || transform[0][3] != 0.
                    || transform[1][3] != 0.
                    || transform[2][3] != 0.
                    || transform[3][3] != 1.
                {
                    return Err(error("invalid node transform"));
                }
                if let Some(mesh) = node.mesh() {
                    for primitive in &meshes[mesh.index()] {
                        if model.instances.len() >= l.max_instances {
                            return Err(budget("model instance budget exceeded"));
                        }
                        model.instances.push(ModelInstance {
                            node: node.index(),
                            name: node.name().unwrap_or("node").into(),
                            primitive: *primitive,
                            transform,
                            skin: node.skin().map(|skin| skin.index()),
                        });
                    }
                }
                ancestors.push(node.index());
                let children: Vec<_> = node.children().collect();
                for child in children.into_iter().rev() {
                    stack.push((child, transform, ancestors.clone()));
                }
            }
        }
        Ok(())
    }

    fn import_nodes(
        &self,
        file: &gltf::Gltf,
        meshes: &[Vec<usize>],
        model: &mut Model3D,
    ) -> Result<(), AssetError> {
        let count = file.nodes().len();
        let mut parents = vec![None; count];
        for node in file.nodes() {
            for child in node.children() {
                parents[child.index()] = Some(node.index());
            }
        }
        for node in file.nodes() {
            let (translation, rotation, scale) = node.transform().decomposed();
            if !translation
                .iter()
                .chain(&rotation)
                .chain(&scale)
                .all(|v| v.is_finite())
            {
                return Err(error("invalid node transform"));
            }
            model.nodes.push(ModelNode {
                name: node
                    .name()
                    .map_or_else(|| format!("node{}", node.index()), str::to_owned),
                parent: parents[node.index()],
                children: node.children().map(|child| child.index()).collect(),
                translation,
                rotation,
                scale,
                world: IDENTITY,
                primitives: node
                    .mesh()
                    .and_then(|mesh| meshes.get(mesh.index()).cloned())
                    .unwrap_or_default(),
                skin: node.skin().map(|skin| skin.index()),
            });
        }
        let world = model.world_transforms(|_| None);
        for (node, world) in model.nodes.iter_mut().zip(world) {
            node.world = world;
        }
        Ok(())
    }

    fn import_skins(
        &self,
        file: &gltf::Gltf,
        buffers: &[Vec<u8>],
        model: &mut Model3D,
    ) -> Result<(), AssetError> {
        for skin in file.skins() {
            let joints: Vec<usize> = skin.joints().map(|joint| joint.index()).collect();
            if joints.is_empty() || joints.len() > self.limits.max_joints {
                return Err(budget("skin joint count is empty or exceeds budget"));
            }
            if let Some(a) = skin.inverse_bind_matrices() {
                let what = "inverse bind matrices";
                check_type(&a, what, &[DataType::F32], &[Dimensions::Mat4])?;
            }
            let reader = skin.reader(|b| Some(buffers[b.index()].as_slice()));
            let inverse: Vec<[[f32; 4]; 4]> = match reader.read_inverse_bind_matrices() {
                Some(matrices) => matrices.collect(),
                None => vec![IDENTITY; joints.len()],
            };
            if inverse.len() != joints.len()
                || inverse.iter().flatten().flatten().any(|v| !v.is_finite())
            {
                return Err(error(
                    "inverse bind matrices must match joints and be finite",
                ));
            }
            model.skins.push(ModelSkin {
                name: skin
                    .name()
                    .map_or_else(|| format!("skin{}", skin.index()), str::to_owned),
                joints,
                inverse_bind_matrices: inverse,
                skeleton: skin.skeleton().map(|node| node.index()),
            });
        }
        for instance in &model.instances {
            let (Some(skin), Some(weights)) = (
                instance.skin,
                model.primitives[instance.primitive].skin.as_ref(),
            ) else {
                continue;
            };
            let joints = model.skins[skin].joints.len();
            if weights
                .joints
                .iter()
                .flatten()
                .any(|joint| usize::from(*joint) >= joints)
            {
                return Err(error("vertex joint index exceeds its skin's joints"));
            }
        }
        Ok(())
    }

    fn import_animations(
        &self,
        file: &gltf::Gltf,
        buffers: &[Vec<u8>],
        model: &mut Model3D,
    ) -> Result<(), AssetError> {
        use gltf::animation::{Interpolation, Property, util::ReadOutputs};
        let mut keys = 0usize;
        let mut skipped_morph = 0usize;
        for animation in file.animations() {
            let mut channels = Vec::new();
            let mut duration = 0f32;
            for channel in animation.channels() {
                let target = match channel.target().property() {
                    Property::Translation => ModelChannelTarget::Translation,
                    Property::Rotation => ModelChannelTarget::Rotation,
                    Property::Scale => ModelChannelTarget::Scale,
                    Property::MorphTargetWeights => {
                        skipped_morph += 1;
                        continue;
                    }
                };
                let interpolation = match channel.sampler().interpolation() {
                    Interpolation::Step => ModelInterpolation::Step,
                    Interpolation::Linear => ModelInterpolation::Linear,
                    Interpolation::CubicSpline => ModelInterpolation::CubicSpline,
                };
                let sampler = channel.sampler();
                let what = "animation times";
                check_type(
                    &sampler.input(),
                    what,
                    &[DataType::F32],
                    &[Dimensions::Scalar],
                )?;
                let (types, dimensions) = if target == ModelChannelTarget::Rotation {
                    let types: &[_] = &[
                        DataType::F32,
                        DataType::I8,
                        DataType::U8,
                        DataType::I16,
                        DataType::U16,
                    ];
                    (types, Dimensions::Vec4)
                } else {
                    (&[DataType::F32][..], Dimensions::Vec3)
                };
                check_type(&sampler.output(), "animation values", types, &[dimensions])?;
                let reader = channel.reader(|b| Some(buffers[b.index()].as_slice()));
                let times: Vec<f32> = reader
                    .read_inputs()
                    .ok_or_else(|| error("animation sampler has no input times"))?
                    .collect();
                let values: Vec<[f32; 4]> = match reader
                    .read_outputs()
                    .ok_or_else(|| error("animation sampler has no output values"))?
                {
                    ReadOutputs::Translations(values) | ReadOutputs::Scales(values) => {
                        values.map(|[x, y, z]| [x, y, z, 0.]).collect()
                    }
                    ReadOutputs::Rotations(values) => values.into_f32().collect(),
                    ReadOutputs::MorphTargetWeights(_) => continue,
                };
                let per_key = if interpolation == ModelInterpolation::CubicSpline {
                    3
                } else {
                    1
                };
                keys = keys.saturating_add(times.len());
                if keys > self.limits.max_keyframes {
                    return Err(budget("animation keyframe budget exceeded"));
                }
                if times.is_empty()
                    || values.len() != times.len() * per_key
                    || times.iter().any(|t| !t.is_finite() || *t < 0.)
                    || times.windows(2).any(|w| w[1] < w[0])
                    || values.iter().flatten().any(|v| !v.is_finite())
                {
                    return Err(error(
                        "animation channel times must be finite, non-negative and ordered with matching values",
                    ));
                }
                duration = duration.max(*times.last().unwrap());
                channels.push(ModelChannel {
                    node: channel.target().node().index(),
                    target,
                    interpolation,
                    times,
                    values,
                });
            }
            model.animations.push(ModelAnimation {
                name: animation
                    .name()
                    .map_or_else(|| format!("animation{}", animation.index()), str::to_owned),
                channels,
                duration,
            });
        }
        if skipped_morph > 0 {
            model.warnings.push(format!(
                "{skipped_morph} morph-target weight channels skipped: morph targets are unsupported"
            ));
        }
        Ok(())
    }
}

/// Every node has one parent, and no path is longer than `max_depth`.
fn check_graph(file: &gltf::Gltf, max_depth: usize) -> Result<(), AssetError> {
    let mut parents = vec![0usize; file.nodes().len()];
    for node in file.nodes() {
        for child in node.children() {
            parents[child.index()] += 1;
            if parents[child.index()] > 1 {
                return Err(error("node has multiple parents"));
            }
        }
    }
    let mut finished = vec![false; file.nodes().len()];
    for node in file.nodes() {
        let mut check = vec![(node, Vec::<usize>::new())];
        while let Some((node, mut ancestors)) = check.pop() {
            if ancestors.contains(&node.index()) || ancestors.len() >= max_depth {
                return Err(error("node graph is cyclic or exceeds depth budget"));
            }
            if finished[node.index()] {
                continue;
            }
            finished[node.index()] = true;
            ancestors.push(node.index());
            for child in node.children() {
                check.push((child, ancestors.clone()));
            }
        }
    }
    Ok(())
}

fn read_buffers(
    file: &gltf::Gltf,
    c: &LoadContext<'_>,
    max_bytes: usize,
) -> Result<Vec<Vec<u8>>, AssetError> {
    let mut buffers = Vec::new();
    let mut total = 0usize;
    for buffer in file.buffers() {
        let remaining = max_bytes.saturating_sub(total);
        if buffer.length() > remaining {
            return Err(budget("model buffer byte budget exceeded"));
        }
        let bytes = match buffer.source() {
            gltf::buffer::Source::Bin => file
                .blob
                .as_ref()
                .ok_or_else(|| error("missing GLB binary chunk"))?
                .clone(),
            gltf::buffer::Source::Uri(uri) => read_uri(c, uri, remaining)?,
        };
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| budget("buffer byte overflow"))?;
        if total > max_bytes || bytes.len() < buffer.length() {
            return Err(error("buffer is truncated or exceeds budget"));
        }
        buffers.push(bytes);
    }
    Ok(buffers)
}

fn check_accessors(
    file: &gltf::Gltf,
    buffers: &[Vec<u8>],
    lenient: bool,
) -> Result<(), AssetError> {
    // Validate ranges before the gltf utility readers see any bytes. Sparse
    // accessors are explicitly rejected rather than relying on unchecked reads.
    for view in file.views() {
        let end = view
            .offset()
            .checked_add(view.length())
            .ok_or_else(|| error("buffer view overflow"))?;
        if end > file.buffers().nth(view.buffer().index()).unwrap().length()
            || end > buffers[view.buffer().index()].len()
        {
            return Err(error("buffer view is outside its buffer"));
        }
    }
    // A lenient load may skip accessors it can't read, but not use them.
    let used = accessors_read(file);
    for accessor in file.accessors() {
        if lenient && !used.contains(&accessor.index()) {
            continue;
        }
        if accessor.sparse().is_some() {
            return Err(error(
                "sparse accessors are not supported by the static loader",
            ));
        }
        let view = accessor
            .view()
            .ok_or_else(|| error("accessor has no buffer view"))?;
        let stride = view.stride().unwrap_or(accessor.size());
        if stride < accessor.size() {
            return Err(error("accessor stride is smaller than an element"));
        }
        let end = accessor
            .count()
            .checked_sub(1)
            .ok_or_else(|| error("accessor is empty"))?
            .checked_mul(stride)
            .and_then(|n| n.checked_add(accessor.offset()))
            .and_then(|n| n.checked_add(accessor.size()))
            .ok_or_else(|| error("accessor range overflow"))?;
        if end > view.length() {
            return Err(error("accessor is outside its buffer view"));
        }
    }
    Ok(())
}

fn read_textures(file: &gltf::Gltf) -> Vec<ModelTexture> {
    let mut textures = Vec::new();
    for texture in file.textures() {
        use gltf::texture::{MagFilter, MinFilter, WrappingMode};
        let sampler = texture.sampler();
        let (min, mip) = match sampler
            .min_filter()
            .unwrap_or(MinFilter::LinearMipmapLinear)
        {
            MinFilter::Nearest => (TextureFilter::Nearest, None),
            MinFilter::Linear => (TextureFilter::Linear, None),
            MinFilter::NearestMipmapNearest => {
                (TextureFilter::Nearest, Some(TextureFilter::Nearest))
            }
            MinFilter::LinearMipmapNearest => (TextureFilter::Linear, Some(TextureFilter::Nearest)),
            MinFilter::NearestMipmapLinear => (TextureFilter::Nearest, Some(TextureFilter::Linear)),
            MinFilter::LinearMipmapLinear => (TextureFilter::Linear, Some(TextureFilter::Linear)),
        };
        let wrap = |v| match v {
            WrappingMode::ClampToEdge => TextureWrap::Clamp,
            WrappingMode::Repeat => TextureWrap::Repeat,
            WrappingMode::MirroredRepeat => TextureWrap::Mirror,
        };
        textures.push(ModelTexture {
            image: texture.source().index(),
            sampler: ModelSampler {
                min,
                mag: if sampler.mag_filter() == Some(MagFilter::Nearest) {
                    TextureFilter::Nearest
                } else {
                    TextureFilter::Linear
                },
                mip,
                wrap_u: wrap(sampler.wrap_s()),
                wrap_v: wrap(sampler.wrap_t()),
            },
        });
    }
    textures
}

/// The accessors an import reads: everything but morph targets.
fn accessors_read(file: &gltf::Gltf) -> std::collections::HashSet<usize> {
    let mut used = std::collections::HashSet::new();
    for primitive in file.meshes().flat_map(|m| m.primitives()) {
        used.extend(primitive.attributes().map(|(_, a)| a.index()));
        used.extend(primitive.indices().map(|a| a.index()));
    }
    used.extend(
        file.skins()
            .filter_map(|s| s.inverse_bind_matrices())
            .map(|a| a.index()),
    );
    for channel in file.animations().flat_map(|a| a.channels()) {
        if channel.target().property() != gltf::animation::Property::MorphTargetWeights {
            used.insert(channel.sampler().input().index());
            used.insert(channel.sampler().output().index());
        }
    }
    used
}

/// The readers of the gltf crate panic on a type that the attribute can't have.
fn check_type(
    accessor: &gltf::Accessor<'_>,
    what: &str,
    types: &[DataType],
    dimensions: &[Dimensions],
) -> Result<(), AssetError> {
    if types.contains(&accessor.data_type()) && dimensions.contains(&accessor.dimensions()) {
        Ok(())
    } else {
        Err(error(format!("{what}: unsupported accessor type")))
    }
}

fn read_skin_weights<'a, 's, F>(
    reader: &gltf::mesh::Reader<'a, 's, F>,
    primitive: &gltf::Primitive<'_>,
    count: usize,
    lenient: bool,
) -> Result<Option<ModelSkinWeights>, AssetError>
where
    F: Clone + Fn(gltf::Buffer<'a>) -> Option<&'s [u8]>,
{
    let joints = primitive.get(&gltf::Semantic::Joints(0));
    let weights = primitive.get(&gltf::Semantic::Weights(0));
    if joints.is_none() && weights.is_none() {
        return Ok(None);
    }
    if let Some(a) = joints {
        let types = [DataType::U8, DataType::U16];
        check_type(&a, "JOINTS_0", &types, &[Dimensions::Vec4])?;
    }
    if let Some(a) = weights {
        let types = [DataType::F32, DataType::U8, DataType::U16];
        check_type(&a, "WEIGHTS_0", &types, &[Dimensions::Vec4])?;
    }
    // The first four influences are the strongest in every common exporter.
    if primitive.get(&gltf::Semantic::Joints(1)).is_some() && !lenient {
        return Err(error(
            "more than four joint influences per vertex are unsupported",
        ));
    }
    let joints: Vec<[u16; 4]> = reader
        .read_joints(0)
        .ok_or_else(|| error("skinned primitive needs JOINTS_0 and WEIGHTS_0"))?
        .into_u16()
        .collect();
    let mut weights: Vec<[f32; 4]> = reader
        .read_weights(0)
        .ok_or_else(|| error("skinned primitive needs JOINTS_0 and WEIGHTS_0"))?
        .into_f32()
        .collect();
    if joints.len() != count || weights.len() != count {
        return Err(error("JOINTS_0/WEIGHTS_0 must match POSITION count"));
    }
    for weight in &mut weights {
        if weight.iter().any(|w| !w.is_finite() || *w < 0.) {
            return Err(error("skin weights must be finite and non-negative"));
        }
        let sum: f32 = weight.iter().sum();
        if sum <= f32::EPSILON {
            if lenient {
                *weight = [1., 0., 0., 0.];
                continue;
            }
            return Err(error("every skinned vertex needs a positive weight"));
        }
        for w in weight.iter_mut() {
            *w /= sum;
        }
    }
    Ok(Some(ModelSkinWeights { joints, weights }))
}

fn read_uri(c: &LoadContext<'_>, uri: &str, max: usize) -> Result<Vec<u8>, AssetError> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (kind, encoded) = data
            .split_once(',')
            .ok_or_else(|| error("invalid data URI"))?;
        if !kind.ends_with(";base64") {
            return Err(error("only base64 data URIs are supported"));
        }
        if encoded.len()
            > max
                .saturating_add(2)
                .saturating_div(3)
                .saturating_mul(4)
                .saturating_add(4)
        {
            return Err(budget("data URI exceeds byte budget"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| error(e.to_string()))?;
        if bytes.len() > max {
            return Err(budget("data URI exceeds byte budget"));
        }
        Ok(bytes)
    } else {
        let path = percent_encoding::percent_decode_str(uri)
            .decode_utf8()
            .map_err(|e| error(e.to_string()))?;
        c.read_relative(&path, max).map(|(_, b)| b)
    }
}
