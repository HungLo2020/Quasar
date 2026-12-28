//! glTF models, stored the way the game uses them.
use crate::textures::{Effort, Packing, TextureSettings, TextureUse, pack};
use crate::{Job, Processor};
use quasar_assets::model::{
    LevelOptions, Model3D, ModelImage, ModelTexture, OptimizeOptions, finish_image,
};
use quasar_assets::{AssetPath, GltfLoader};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The settings of [`Models`], in a rule under `model`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelSettings {
    /// How far a corner may move, in the units of the model, so that the file
    /// gets smaller. 0 keeps them where they are.
    pub position_error: f32,
    /// Make simpler versions for far away. Without them the game makes none
    /// either.
    pub levels: bool,
    /// The most levels of a part, each with half of the triangles of the one
    /// before.
    pub most_levels: usize,
    /// Parts with fewer triangles than this get no levels.
    pub least_triangles: usize,
    /// The most that the surface of a level may be off, as a share of the
    /// part's size.
    pub most_error: f32,
    /// How its own pictures are packed.
    pub packing: Packing,
    pub effort: Effort,
}

impl Default for ModelSettings {
    fn default() -> Self {
        let levels = LevelOptions::default();
        Self {
            position_error: 0.0,
            levels: true,
            most_levels: levels.most,
            least_triangles: levels.least_triangles,
            most_error: levels.most_error,
            packing: Packing::Auto,
            effort: Effort::Balanced,
        }
    }
}

/// Makes models that load fast of glTF files (`.glb` and `.gltf`): vertices
/// joined and ordered for graphics cards, simpler versions for far away, and
/// their pictures packed.
pub struct Models;

impl Processor for Models {
    type Settings = ModelSettings;
    const NAME: &'static str = "model";
    const VERSION: u32 = 1;

    fn takes(&self, path: &AssetPath) -> bool {
        let path = path.as_str().to_ascii_lowercase();
        path.ends_with(".glb") || path.ends_with(".gltf")
    }

    fn process(&self, job: &mut Job<'_>, settings: &ModelSettings) -> Result<(), String> {
        let path = job.path().as_str();
        if Model3D::is_packed(job.source()) {
            job.keep();
            return Ok(());
        }
        let wrong = |e: quasar_assets::AssetError| e.message().to_owned();
        let read = Model3D::read(job.files(), path);
        let mut model = match read {
            Ok(model) => model.into_inner().ok_or("something else holds it")?,
            // One that has only clips for other models.
            Err(e) => match Model3D::read_clips(job.files(), path) {
                Ok(clips) if !clips.animations.is_empty() => {
                    clips.into_inner().ok_or("something else holds it")?
                }
                _ => return Err(wrong(e)),
            },
        };
        for (file, why) in &model.missing_images {
            job.note(format!("the picture {file} is missing: {why}"));
        }
        let is_known = |w: &&String| !w.starts_with("PBR data is retained");
        let warnings: Vec<_> = model.warnings.iter().filter(is_known).cloned().collect();
        warnings.into_iter().for_each(|w| job.note(w));
        for file in model.dependencies.clone() {
            if file.as_str().ends_with(".bin") {
                job.absorb(file.to_string());
            }
        }
        // It is all in one file now.
        model.dependencies.clear();

        let levels = LevelOptions {
            most: settings.most_levels,
            least_triangles: settings.least_triangles,
            most_error: settings.most_error,
        };
        model.optimize(&OptimizeOptions {
            position_error: settings.position_error,
            levels: settings.levels.then_some(levels),
        });
        model.has_levels = true;
        pack_pictures(&mut model, job, settings)?;
        let file = model.pack().map_err(wrong)?;
        // What is packed has to be what the game reads.
        let limits = GltfLoader::default().limits;
        Model3D::unpack(&file, &limits, false).map_err(wrong)?;
        job.put(file);
        Ok(())
    }
}

/// Packs each picture for what the materials use it for. One that is used for
/// several things is stored once for each.
fn pack_pictures(
    model: &mut Model3D,
    job: &mut Job<'_>,
    settings: &ModelSettings,
) -> Result<(), String> {
    let mut images: Vec<ModelImage> = Vec::new();
    let mut made: BTreeMap<(Vec<Option<usize>>, u8), usize> = BTreeMap::new();
    let mut textures: Vec<ModelTexture> = Vec::new();
    let mut materials = std::mem::take(&mut model.materials);
    let mut add = |from: Vec<Option<usize>>, is_for: TextureUse| -> Result<_, String> {
        let Some(first) = from.iter().flatten().next().copied() else {
            return Ok(None);
        };
        let sampler = model.textures[first].sampler;
        // The same picture may repeat in one texture and not in another.
        let of = |t: &Option<usize>| t.map(|t| model.textures[t].image);
        let key = (from.iter().map(of).collect(), is_for as u8);
        let image = match made.get(&key) {
            Some(image) => *image,
            None => {
                let picture = |t: &Option<usize>| t.map(|t| &model.images[model.textures[t].image]);
                let own;
                let whole = match (is_for, &from[..]) {
                    (TextureUse::Numbers, [open, metal]) => {
                        let (open, metal) = (picture(open), picture(metal));
                        own = finish_image(open, metal, metal).ok_or("a picture has no size")?;
                        &own
                    }
                    _ => &model.images[model.textures[first].image],
                };
                let how = TextureSettings {
                    r#use: is_for,
                    packing: settings.packing,
                    effort: settings.effort,
                    smaller_copies: sampler.mip.is_some(),
                    ..TextureSettings::default()
                };
                let (packed, note) = pack(whole, &how, job.target())?;
                if let Some(note) = note {
                    job.note(note);
                }
                images.push(packed.into());
                made.insert(key, images.len() - 1);
                images.len() - 1
            }
        };
        let own = ModelTexture { image, sampler };
        let same = textures
            .iter()
            .position(|t| t.image == own.image && t.sampler == own.sampler);
        Ok(Some(same.unwrap_or_else(|| {
            textures.push(own);
            textures.len() - 1
        })))
    };
    for m in &mut materials {
        m.base_texture = add(vec![m.base_texture], TextureUse::Color)?;
        m.emissive_texture = add(vec![m.emissive_texture], TextureUse::Color)?;
        m.normal_texture = add(vec![m.normal_texture], TextureUse::Bumps)?;
        // One picture for both, so that a card can read it as it is. What the
        // material had none of changes nothing in it.
        let finish = vec![m.occlusion_texture, m.metallic_roughness_texture];
        let finish = add(finish, TextureUse::Numbers)?;
        (m.occlusion_texture, m.metallic_roughness_texture) = (finish, finish);
    }
    (model.materials, model.images, model.textures) = (materials, images, textures);
    Ok(())
}
