//! Models from `quasar-assets` on the GPU.
use super::*;
pub use quasar_assets::model::finish_image;
use quasar_assets::model::*;
use quasar_frame::{TextureDesc, TextureRegion, write_texels};
use quasar_math::{Mat4, Vec3};
use quasar_pictures::{PackedFormat, PackedPicture};
pub struct UploadedTexture {
    texture: Texture,
    view: TextureView,
    sampler: Sampler,
    pub upload_bytes: usize,
    pub mip_levels: u32,
}
impl UploadedTexture {
    pub fn upload(
        gpu: &Gpu,
        image: &ModelImage,
        sampler: ModelSampler,
        color: MipColor,
        max_bytes: usize,
    ) -> GraphicsResult<Self> {
        let plain = TextureFormat::Rgba8Unorm;
        let (texture, bytes) = match &image.pixels {
            ModelPixels::Rgba(_) => {
                let levels = image.mip_chain(color, sampler.mip.is_some(), max_bytes);
                let levels = levels.map_err(error)?;
                let levels: Vec<_> = levels.iter().map(ModelImage::rgba).collect();
                upload_levels(gpu, plain, &levels, image, max_bytes)?
            }
            ModelPixels::Packed(packed) => match card_format(gpu, packed) {
                Some(format) => upload_levels(gpu, format, packed.levels(), image, max_bytes)?,
                None => {
                    let levels = 0..packed.levels().len();
                    let levels: Vec<_> = levels.map(|n| packed.unpack(n).rgba).collect();
                    upload_levels(gpu, plain, &levels, image, max_bytes)?
                }
            },
        };
        let filter = |f| match f {
            TextureFilter::Nearest => FilterMode::Nearest,
            TextureFilter::Linear => FilterMode::Linear,
        };
        let wrap = |w| match w {
            TextureWrap::Clamp => AddressMode::ClampToEdge,
            TextureWrap::Repeat => AddressMode::Repeat,
            TextureWrap::Mirror => AddressMode::MirrorRepeat,
        };
        let smooth = [Some(sampler.min), Some(sampler.mag), sampler.mip];
        let made = gpu.device.create_sampler(&SamplerDescriptor {
            label: Some("model sampler"),
            min_filter: filter(sampler.min),
            mag_filter: filter(sampler.mag),
            mipmap_filter: match sampler.mip {
                Some(TextureFilter::Linear) => MipmapFilterMode::Linear,
                _ => MipmapFilterMode::Nearest,
            },
            lod_max_clamp: if sampler.mip.is_some() { 32. } else { 0. },
            address_mode_u: wrap(sampler.wrap_u),
            address_mode_v: wrap(sampler.wrap_v),
            // Floors stay sharp into the distance.
            anisotropy_clamp: if smooth == [Some(TextureFilter::Linear); 3] {
                8
            } else {
                1
            },
            ..Default::default()
        });
        Ok(Self {
            view: texture.create_view(&Default::default()),
            mip_levels: texture.mip_level_count(),
            texture,
            sampler: made,
            upload_bytes: bytes,
        })
    }
    pub fn view(&self) -> &TextureView {
        &self.view
    }
    pub fn sampler(&self) -> &Sampler {
        &self.sampler
    }
    pub fn texture(&self) -> &Texture {
        &self.texture
    }
    pub fn release(self, _gpu: &Gpu) -> GraphicsResult<()> {
        Ok(())
    }
}
/// The format in which this card reads the picture as it is, if it can. Colors
/// are decoded in the shader, so the format says nothing about them.
fn card_format(gpu: &Gpu, packed: &PackedPicture) -> Option<TextureFormat> {
    let format = match packed.format() {
        PackedFormat::Rgba8 => return Some(TextureFormat::Rgba8Unorm),
        PackedFormat::Bc1 => TextureFormat::Bc1RgbaUnorm,
        PackedFormat::Bc3 => TextureFormat::Bc3RgbaUnorm,
        PackedFormat::Bc4 => TextureFormat::Bc4RUnorm,
        PackedFormat::Bc5 => TextureFormat::Bc5RgUnorm,
        PackedFormat::Bc7 => TextureFormat::Bc7RgbaUnorm,
    };
    // wgpu takes only whole blocks for the full size.
    let whole = packed.width() % 4 == 0 && packed.height() % 4 == 0;
    let can = gpu
        .device
        .features()
        .contains(Features::TEXTURE_COMPRESSION_BC);
    (whole && can).then_some(format)
}
fn upload_levels(
    gpu: &Gpu,
    format: TextureFormat,
    levels: &[impl AsRef<[u8]>],
    image: &ModelImage,
    max_bytes: usize,
) -> GraphicsResult<(Texture, usize)> {
    let bytes = levels.iter().map(|l| l.as_ref().len()).sum();
    if bytes > max_bytes {
        return Err(error("model texture budget exceeded"));
    }
    let texture = TextureDesc::new("model texture", format, (image.width, image.height))
        .levels(levels.len() as u32)
        .create(&gpu.device)?;
    for (mip, level) in (0..).zip(levels) {
        let region = TextureRegion::level(&texture, mip);
        write_texels(gpu, &texture, &region, level.as_ref())?;
    }
    Ok((texture, bytes))
}
/// How glTF's metallic/roughness materials are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialConversion {
    /// Only unlit materials load.
    RejectPbr,
    /// Classic shading that comes near: metal-roughness maps count with their
    /// average, and occlusion maps and maps placed differently from the base
    /// texture are left out.
    ClassicApproximation,
    /// [`ShadingModel::Realistic`] with all maps, for scenes in linear light
    /// (`Lighting::decode_colors`). Maps placed differently from the base
    /// texture are left out.
    Realistic,
}
/// The nearest classic shading to a realistic material: the color and the
/// strength of its highlight.
pub fn classic_shine(color: [f32; 3], metallic: f32, roughness: f32) -> ([f32; 3], f32) {
    (
        color.map(|c| 0.04 * (1. - metallic) + c * metallic),
        (2. / roughness.max(0.05).powi(4) - 2.).clamp(1., 8192.),
    )
}
#[derive(Clone, Copy, Debug)]
pub struct ModelUploadOptions {
    pub max_texture_bytes: usize,
    pub max_mesh_bytes: usize,
    pub material_conversion: MaterialConversion,
}
impl Default for ModelUploadOptions {
    fn default() -> Self {
        Self {
            max_texture_bytes: 128 * 1024 * 1024,
            max_mesh_bytes: 128 * 1024 * 1024,
            material_conversion: MaterialConversion::RejectPbr,
        }
    }
}
struct Primitive {
    mesh: Mesh,
    /// Simpler versions of it, and how far each is off.
    levels: Vec<Mesh>,
    errors: Vec<f32>,
    material: SurfaceMaterial,
}
/// Errors about anything in `m` that classic shading can't show exactly.
fn reject_pbr(m: &ModelMaterial) -> GraphicsResult<()> {
    if m.normal_texture.is_some() && m.normal_scale > 8. {
        return Err(error(
            "normal-map strength exceeds the surface shader's limit",
        ));
    }
    if !m.unlit {
        return Err(error(
            "choose ClassicApproximation explicitly to render PBR model materials",
        ));
    }
    if m.metallic_roughness_texture.is_some() || m.occlusion_texture.is_some() {
        return Err(error(
            "classic materials do not support PBR metal-roughness/occlusion texture maps",
        ));
    }
    if m.normal_texture.is_some() && m.normal_uv != m.base_uv {
        return Err(error("base and normal texture UV transforms must agree"));
    }
    // Emissive maps share the base texture's UVs.
    if m.emissive_texture.is_some() && m.emissive_uv != m.base_uv {
        return Err(error("base and emissive texture UV transforms must agree"));
    }
    Ok(())
}
/// Metalness and roughness averaged over the material's texture (metalness
/// in blue, roughness in green), for a shader with one value of each.
fn average_metal(model: &Model3D, m: &ModelMaterial) -> (f32, f32) {
    let image = m
        .metallic_roughness_texture
        .and_then(|t| model.textures.get(t))
        .and_then(|t| model.images.get(t.image));
    let Some(sample) = image.map(ModelImage::sample).filter(|s| s.len() >= 4) else {
        return (m.metallic, m.roughness);
    };
    // A sparse sample is plenty for an average.
    let pixels = sample.as_chunks::<4>().0;
    let step = (pixels.len() / 4096).max(1);
    let (mut blue, mut green, mut n) = (0u64, 0u64, 0u64);
    for p in pixels.iter().step_by(step) {
        blue += u64::from(p[2]);
        green += u64::from(p[1]);
        n += 1;
    }
    let mean = |v: u64| v as f32 / (n as f32 * 255.);
    (m.metallic * mean(blue), m.roughness * mean(green))
}
/// One independent GPU generation. Upload a replacement first, then swap owners;
/// keep/release the old generation according to its command reservations.
pub struct UploadedModel {
    primitives: Vec<Primitive>,
    textures: Vec<UploadedTexture>,
    normal_textures: Vec<usize>,
    instances: Vec<ModelInstance>,
    pub texture_upload_bytes: usize,
    pub mesh_upload_bytes: usize,
}
impl UploadedModel {
    pub fn upload(gal: &Gpu, model: &Model3D, options: ModelUploadOptions) -> GraphicsResult<Self> {
        if model.primitives.is_empty() || model.materials.is_empty() {
            return Err(error("model has no geometry/materials"));
        }
        let mut mesh_bytes = 0usize;
        for p in &model.primitives {
            mesh_bytes = mesh_bytes
                .checked_add(
                    p.vertices
                        .len()
                        .checked_mul(48)
                        .and_then(|n| {
                            let levels = p.levels.iter().map(|l| l.indices.len());
                            let indices = p.indices.len() + levels.sum::<usize>();
                            n.checked_add(indices.checked_mul(4)?)
                        })
                        .ok_or_else(|| error("mesh byte overflow"))?,
                )
                .ok_or_else(|| error("mesh byte overflow"))?;
            if p.material >= model.materials.len() {
                return Err(error("invalid material index"));
            }
        }
        if mesh_bytes > options.max_mesh_bytes {
            return Err(error("model GPU mesh budget exceeded"));
        }
        let used: std::collections::BTreeSet<_> =
            model.primitives.iter().map(|p| p.material).collect();
        for (index, m) in model.materials.iter().enumerate() {
            if !used.contains(&index) {
                continue;
            }
            m.validate().map_err(|e| error(e.to_string()))?;
            // An approximation leaves out what classic shading has no place for.
            if options.material_conversion == MaterialConversion::RejectPbr {
                reject_pbr(m)?;
            }
            for t in [
                m.base_texture,
                m.normal_texture,
                m.emissive_texture,
                m.occlusion_texture,
                m.metallic_roughness_texture,
            ]
            .into_iter()
            .flatten()
            {
                if t >= model.textures.len() || model.textures[t].image >= model.images.len() {
                    return Err(error("invalid model texture/image index"));
                }
            }
        }
        if model.instances.iter().any(|i| {
            i.primitive >= model.primitives.len()
                || !Mat4::from_cols_array_2d(&i.transform).is_finite()
        }) {
            return Err(error("invalid model instance"));
        }
        let mut result = Self {
            primitives: Vec::new(),
            textures: Vec::new(),
            normal_textures: Vec::new(),
            instances: model.instances.clone(),
            texture_upload_bytes: 0,
            mesh_upload_bytes: mesh_bytes,
        };
        let realistic = options.material_conversion == MaterialConversion::Realistic;
        let uploaded = (|| {
            // By the pictures of openness and of metal and roughness.
            let mut finishes: BTreeMap<[Option<usize>; 2], usize> = BTreeMap::new();
            let mut images: BTreeMap<(usize, bool), usize> = BTreeMap::new();
            for (index, m) in model.materials.iter().enumerate() {
                if !used.contains(&index) {
                    continue;
                }
                // Emissive maps are colour data: uploaded like base textures.
                for (t, normal) in [
                    (m.base_texture, false),
                    (m.normal_texture, true),
                    (m.emissive_texture, false),
                ] {
                    if let Some(t) = t
                        && !images.contains_key(&(t, normal))
                    {
                        let texture = &model.textures[t];
                        let gpu = UploadedTexture::upload(
                            gal,
                            &model.images[texture.image],
                            texture.sampler,
                            if normal {
                                MipColor::Normal
                            } else {
                                MipColor::Srgb
                            },
                            options
                                .max_texture_bytes
                                .saturating_sub(result.texture_upload_bytes),
                        )?;
                        result.texture_upload_bytes += gpu.upload_bytes;
                        images.insert((t, normal), result.textures.len());
                        if normal {
                            result.normal_textures.push(result.textures.len());
                        }
                        result.textures.push(gpu);
                    }
                }
            }
            for m in used
                .iter()
                .map(|&i| &model.materials[i])
                .filter(|_| realistic)
            {
                let from = [m.occlusion_texture, m.metallic_roughness_texture];
                if finishes.contains_key(&from) || from == [None; 2] {
                    continue;
                }
                let [occlusion, metal] =
                    from.map(|t| t.map(|t| &model.images[model.textures[t].image]));
                let Some(image) = finish_image(occlusion, metal, metal) else {
                    continue;
                };
                let sampler = from.iter().flatten().next_back();
                let gpu = UploadedTexture::upload(
                    gal,
                    &image,
                    model.textures[*sampler.expect("one is there")].sampler,
                    MipColor::Linear,
                    options
                        .max_texture_bytes
                        .saturating_sub(result.texture_upload_bytes),
                )?;
                result.texture_upload_bytes += gpu.upload_bytes;
                finishes.insert(from, result.textures.len());
                result.textures.push(gpu);
            }
            let white = UploadedTexture::upload(
                gal,
                &ModelImage::new(1, 1, vec![255; 4]),
                // Other maps of a material without a picture go by it.
                ModelSampler::default(),
                MipColor::Linear,
                options
                    .max_texture_bytes
                    .saturating_sub(result.texture_upload_bytes),
            )?;
            let white_index = result.textures.len();
            result.texture_upload_bytes += white.upload_bytes;
            result.textures.push(white);
            for p in &model.primitives {
                let m = &model.materials[p.material];
                let view = m
                    .base_texture
                    .map_or(result.textures[white_index].view(), |t| {
                        result.textures[images[&(t, false)]].view()
                    });
                let mut lit = LitMaterial::textured(view);
                lit.base.tint = m.base_color;
                if m.alpha == ModelAlpha::Opaque {
                    lit.base.tint[3] = 1.;
                }
                lit.base.transparent = m.alpha == ModelAlpha::Blend;
                lit.base.depth_write = m.alpha != ModelAlpha::Blend;
                lit.alpha_cutoff = if m.alpha == ModelAlpha::Mask {
                    m.alpha_cutoff
                } else {
                    0.
                };
                lit.emissive = m.emissive;
                lit.shading = if m.unlit {
                    ShadingModel::Unlit
                } else if realistic {
                    ShadingModel::Realistic
                } else {
                    ShadingModel::BlinnPhong
                };
                lit.texture_color_space = ColorSpace::Srgb;
                if realistic {
                    lit.emissive = m.emissive.map(|c| c * m.emissive_strength);
                    (lit.metallic, lit.roughness) = (m.metallic, m.roughness);
                    if m.transmission > 0. && !m.unlit {
                        lit.let_through(m.transmission, m.thickness, m.refraction);
                    }
                } else {
                    let (metallic, roughness) = average_metal(model, m);
                    let [r, g, b, _] = m.base_color;
                    (lit.specular, lit.shininess) = classic_shine([r, g, b], metallic, roughness);
                    if m.transmission > 0. {
                        lit.base.tint[3] *= glass_opacity(m.transmission, [r, g, b]);
                        (lit.base.transparent, lit.base.depth_write) = (true, false);
                    }
                }
                let mut material = SurfaceMaterial::from(lit);
                let normal = m.normal_texture.filter(|_| m.normal_uv == m.base_uv);
                material.normal_map = normal.map(|t| NormalMap {
                    strength: m.normal_scale.min(8.),
                    ..NormalMap::new(result.textures[images[&(t, true)]].view())
                });
                // Colour textures upload as UNORM and decode in the shader,
                // like the base texture (`texture_color_space` sRGB).
                material.emissive_map = m
                    .emissive_texture
                    .filter(|_| m.emissive_uv == m.base_uv)
                    .map(|t| EmissiveMap::new(result.textures[images[&(t, false)]].view()));
                let finish = [m.occlusion_texture, m.metallic_roughness_texture];
                material.finish_map = finishes.get(&finish).map(|i| FinishMap {
                    texture_view: result.textures[*i].view().clone(),
                    occlusion: m.occlusion_strength,
                });
                let vertices: Vec<_> = p
                    .vertices
                    .iter()
                    .map(|v| Vertex {
                        position: v.position,
                        normal: v.normal,
                        uv: m.base_uv.apply(v.uv),
                    })
                    .collect();
                let mut mesh = match &p.colors {
                    Some(colors) => Mesh::upload_colored(gal, &vertices, colors, &p.indices)?,
                    None => Mesh::upload(gal, &vertices, &p.indices)?,
                };
                let seen_through = m.transmission > 0. && !realistic;
                mesh.set_opaque_alpha(m.alpha == ModelAlpha::Opaque && !seen_through);
                mesh.set_face_policy(if m.double_sided {
                    MeshFacePolicy::DoubleSided
                } else {
                    MeshFacePolicy::SingleSided
                });
                let levels = p.levels.iter();
                let levels = levels.map(|l| mesh.with_indices(gal, &l.indices));
                result.primitives.push(Primitive {
                    levels: levels.collect::<GraphicsResult<_>>()?,
                    errors: p.levels.iter().map(|l| l.error).collect(),
                    mesh,
                    material,
                });
            }
            Ok(())
        })();
        if let Err(e) = uploaded {
            let _ = result.release(gal);
            return Err(e);
        }
        Ok(result)
    }
    pub fn instances(&self) -> &[ModelInstance] {
        &self.instances
    }
    pub fn primitive_count(&self) -> usize {
        self.primitives.len()
    }
    /// Draw geometry directly, including models imported without a default scene.
    pub fn primitive_draw(&self, index: usize, model: Mat4) -> Option<SurfaceDraw3D<'_>> {
        let p = self.primitives.get(index)?;
        Some(SurfaceDraw3D {
            mesh: &p.mesh,
            model,
            material: p.material.clone(),
        })
    }
    /// How far each simpler version of a primitive is off, in its own units
    /// ([`ModelPrimitive::levels`]), for [`pick_level`].
    pub fn level_errors(&self, index: usize) -> &[f32] {
        self.primitives.get(index).map_or(&[], |p| &p.errors)
    }
    /// A version of a primitive: 0 is the whole one.
    pub fn level(&self, index: usize, level: usize) -> Option<&Mesh> {
        let p = self.primitives.get(index)?;
        match level.checked_sub(1) {
            Some(level) => p.levels.get(level),
            None => Some(&p.mesh),
        }
    }
    pub fn draw(&self, index: usize, root: Mat4) -> Option<SurfaceDraw3D<'_>> {
        let instance = self.instances.get(index)?;
        self.primitive_draw(
            instance.primitive,
            root * Mat4::from_cols_array_2d(&instance.transform),
        )
    }
    pub fn draws(&self, root: Mat4) -> Vec<SurfaceDraw3D<'_>> {
        (0..self.instances.len())
            .filter_map(|i| self.draw(i, root))
            .collect()
    }
    /// Install caller-owned samplers without giving the renderer ownership of this generation.
    pub fn bind_samplers(
        &self,
        gal: &Gpu,
        renderer: &mut SurfaceRenderState3D,
    ) -> GraphicsResult<()> {
        for (i, t) in self.textures.iter().enumerate() {
            renderer.set_texture_sampler(
                gal,
                t.view(),
                t.sampler(),
                self.normal_textures.contains(&i),
            )?;
        }
        Ok(())
    }
    pub fn bind_shadow_samplers(
        &self,
        gal: &Gpu,
        renderer: &mut ShadowRenderState3D,
    ) -> GraphicsResult<()> {
        for (i, t) in self.textures.iter().enumerate() {
            if !self.normal_textures.contains(&i) {
                renderer.set_texture_sampler(gal, t.view(), t.sampler())?;
            }
        }
        Ok(())
    }
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for i in &self.instances {
            let (a, b) = self.primitives[i.primitive].mesh.local_bounds();
            for bits in 0..8 {
                let p = Mat4::from_cols_array_2d(&i.transform).transform_point3(Vec3::new(
                    if bits & 1 == 0 { a[0] } else { b[0] },
                    if bits & 2 == 0 { a[1] } else { b[1] },
                    if bits & 4 == 0 { a[2] } else { b[2] },
                ));
                for axis in 0..3 {
                    min[axis] = min[axis].min(p[axis]);
                    max[axis] = max[axis].max(p[axis]);
                }
            }
        }
        min.iter()
            .chain(&max)
            .all(|v| v.is_finite())
            .then_some((min, max))
    }
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.primitives.clear();
        self.instances.clear();
        self.normal_textures.clear();
        self.textures.clear();
        Ok(())
    }
}
