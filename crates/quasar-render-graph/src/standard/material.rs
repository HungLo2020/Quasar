//! What meshes are made of: reads [`Material`]s and their pictures.
use super::models::RETRY;
use crate::pipeline::read_picture;
use quasar_assets::model::{MipColor, ModelImage, ModelSampler};
use quasar_components::render::Mesh;
use quasar_components::{Material, MaterialFile};
use quasar_frame::Gpu;
use quasar_render_3d::{
    ColorSpace, EmissiveMap, FinishMap, LitMaterial, NormalMap, ShadingModel, SurfaceMaterial,
    SurfaceRenderState3D, UploadedTexture, chosen_light, classic_shine, finish_image,
};
use quasar_systems::drafts;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};
use vulkanic_gal::TextureView;

/// Most bytes a picture takes with its smaller copies.
const MOST: usize = 512 * 1024 * 1024;

/// A picture on the GPU, and what its colors are on average.
struct Picture {
    texture: UploadedTexture,
    mean: [f32; 3],
    /// The same as light.
    light: [f32; 3],
}

/// What was read, or when that failed.
type Read<T> = Result<T, Instant>;

fn due<T>(known: Option<&Read<T>>) -> bool {
    match known {
        None => true,
        Some(Ok(_)) => false,
        Some(Err(at)) => at.elapsed() >= RETRY,
    }
}

struct File {
    read: MaterialFile,
    changed: Option<SystemTime>,
    /// The draft it was read from, and how often drafts had changed.
    draft: u64,
    drafts: u64,
    looked: Instant,
}

/// The materials of a part's meshes, read when they are first drawn. Files
/// are read again when they change.
pub(super) struct Materials {
    root: PathBuf,
    files: HashMap<String, File>,
    /// By path, and whether they are bumps.
    pictures: HashMap<(String, bool), Read<Picture>>,
    /// Openness, roughness and metal, by their paths.
    finishes: HashMap<[String; 3], Read<Picture>>,
    /// What went wrong, by the file it was in.
    pub problems: Vec<String>,
}

fn upload(
    gpu: &Gpu,
    surface: &mut SurfaceRenderState3D,
    image: &ModelImage,
    color: MipColor,
) -> Result<Picture, String> {
    let texture = UploadedTexture::upload(gpu, image, ModelSampler::default(), color, MOST)
        .map_err(|e| e.to_string())?;
    let bumps = color == MipColor::Normal;
    surface
        .set_texture_sampler(gpu, texture.view(), texture.sampler(), bumps)
        .map_err(|e| e.to_string())?;
    Ok(Picture {
        texture,
        mean: average(&image.rgba, |c| c),
        light: average(&image.rgba, chosen_light),
    })
}

/// What `of` makes of the colors of a picture, on average.
fn average(rgba: &[u8], of: impl Fn([f32; 3]) -> [f32; 3]) -> [f32; 3] {
    // A few of the pixels are plenty.
    let pixels = rgba.as_chunks::<4>().0;
    let step = (pixels.len() / 4096).max(1);
    let mut sum = [0f32; 3];
    for [r, g, b, _] in pixels.iter().step_by(step) {
        let color = of([r, g, b].map(|c| f32::from(*c) / 255.0));
        for (sum, c) in sum.iter_mut().zip(color) {
            *sum += c;
        }
    }
    let count = pixels.len().div_ceil(step).max(1) as f32;
    sum.map(|s| s / count)
}

/// The light a picture gives back on average, of the light it gets.
pub(super) fn average_light(rgba: &[u8]) -> [f32; 3] {
    average(rgba, chosen_light)
}

/// `v`, or `other` where it isn't a number, from `least` to `most`.
fn within(v: f32, other: f32, least: f32, most: f32) -> f32 {
    if v.is_finite() { v } else { other }.clamp(least, most)
}

impl Materials {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            files: HashMap::new(),
            pictures: HashMap::new(),
            finishes: HashMap::new(),
            problems: Vec::new(),
        }
    }

    fn note<T>(&mut self, path: &str, result: Result<T, String>) -> Read<T> {
        let own = format!("{path}: ");
        let result = result.map_err(|e| {
            let root = format!("{}: ", self.root.join(path).display());
            let problem = own.clone() + e.strip_prefix(&root).unwrap_or(&e);
            // Said once, not at each try.
            if !self.problems.contains(&problem) {
                eprintln!("standard renderer: {problem}");
            }
            problem
        });
        self.problems.retain(|p| !p.starts_with(&own));
        result.map_err(|problem| {
            self.problems.push(problem);
            Instant::now()
        })
    }

    /// The material `m` is, with what its file says.
    pub fn resolve(&mut self, m: &Material) -> MaterialFile {
        if m.file.is_empty() {
            return MaterialFile {
                material: m.clone(),
                ..Default::default()
            };
        }
        let drafts = drafts::changes();
        let known = self.files.get(&m.file);
        if let Some(file) = known.filter(|f| f.drafts == drafts && f.looked.elapsed() < RETRY) {
            return file.read.clone();
        }
        let path = self.root.join(&m.file);
        let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let draft = drafts::version(&path);
        if let Some(file) = self.files.get_mut(&m.file)
            && (file.changed, file.draft) == (changed, draft)
            && (changed.is_some() || draft > 0)
        {
            (file.looked, file.drafts) = (Instant::now(), drafts);
            return file.read.clone();
        }
        let read = drafts::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<MaterialFile>(&t).map_err(|e| e.to_string()));
        let read = match self.note(&m.file, read) {
            Ok(read) => read,
            // While someone writes it, as it was.
            Err(_) => known_or_plain(self.files.get(&m.file)),
        };
        let file = File {
            read: read.clone(),
            changed,
            draft,
            drafts,
            looked: Instant::now(),
        };
        self.files.insert(m.file.clone(), file);
        read
    }

    fn need(&mut self, gpu: &Gpu, surface: &mut SurfaceRenderState3D, path: &str, bumps: bool) {
        let key = (path.to_owned(), bumps);
        if path.is_empty() || !due(self.pictures.get(&key)) {
            return;
        }
        let color = if bumps {
            MipColor::Normal
        } else {
            MipColor::Srgb
        };
        let read = read_picture(&self.root.join(path)).and_then(|(width, height, rgba)| {
            let image = ModelImage {
                width,
                height,
                rgba,
            };
            upload(gpu, surface, &image, color)
        });
        let read = self.note(path, read);
        self.pictures.insert(key, read);
    }

    /// Reads the pictures `m` needs, with `texture` for its color.
    pub fn load(
        &mut self,
        gpu: &Gpu,
        surface: &mut SurfaceRenderState3D,
        m: &Material,
        texture: &str,
    ) {
        self.need(gpu, surface, texture, false);
        self.need(gpu, surface, &m.glow_map, false);
        self.need(gpu, surface, &m.normal_map, true);
        let key = finish_key(m);
        if key.iter().all(String::is_empty) || !due(self.finishes.get(&key)) {
            return;
        }
        let mut complete = true;
        let mut images: Vec<(&str, ModelImage)> = Vec::new();
        for path in key.iter().filter(|p| !p.is_empty()) {
            if images.iter().any(|(p, _)| *p == path) {
                continue;
            }
            let read = read_picture(&self.root.join(path));
            match self.note(path, read) {
                Ok((width, height, rgba)) => images.push((
                    path,
                    ModelImage {
                        width,
                        height,
                        rgba,
                    },
                )),
                Err(_) => complete = false,
            }
        }
        let of = |path: &String| {
            let mut images = images.iter();
            images.find(|(p, _)| p == path).map(|(_, image)| image)
        };
        let [occlusion, roughness, metal] = [&key[0], &key[1], &key[2]].map(of);
        let read = match finish_image(occlusion, roughness, metal).filter(|_| complete) {
            Some(image) => {
                let name = key.iter().find(|p| !p.is_empty()).cloned();
                let read = upload(gpu, surface, &image, MipColor::Linear);
                self.note(&name.unwrap_or_default(), read)
            }
            None => Err(Instant::now()),
        };
        self.finishes.insert(key, read);
    }

    fn picture(&self, path: &str, bumps: bool) -> Option<&TextureView> {
        let picture = self.pictures.get(&(path.to_owned(), bumps))?.as_ref();
        picture.ok().map(|p| p.texture.view())
    }

    /// The picture of a mesh's color, read by [`Self::load`].
    pub fn color(&self, path: &str) -> Option<&TextureView> {
        self.picture(path, false)
    }

    /// The light that the picture at `path` gives back on average: all of it
    /// without one.
    pub fn light(&self, path: &str) -> [f32; 3] {
        let picture = self.pictures.get(&(path.to_owned(), false));
        let picture = picture.and_then(|p| p.as_ref().ok());
        picture.map_or([1.0; 3], |p| p.light)
    }

    /// Makes `to` of the material `m`. `color` is that of the mesh, as light
    /// if the scene is `realistic`.
    pub fn apply(&self, to: &mut SurfaceMaterial, m: &Material, color: [f32; 3], realistic: bool) {
        let finish = self.finishes.get(&finish_key(m));
        let finish = finish.and_then(|f| f.as_ref().ok());
        let metal = within(m.metal, 0.0, 0.0, 1.0);
        let roughness = within(m.roughness, 0.6, 0.0, 1.0);
        let lit = &mut to.lit;
        if m.cutout > 0.0 {
            lit.alpha_cutoff = m.cutout.min(1.0);
        }
        if lit.shading == ShadingModel::Unlit {
            return;
        }
        if realistic {
            lit.shading = ShadingModel::Realistic;
            (lit.metallic, lit.roughness) = (metal, roughness);
            to.finish_map = finish.map(|f| FinishMap {
                texture_view: f.texture.view().clone(),
                occlusion: 1.0,
            });
        } else {
            let [_, rough, metallic] = finish.map_or([1.0; 3], |f| f.mean);
            (lit.specular, lit.shininess) =
                classic_shine(color, metal * metallic, roughness * rough);
        }
        if let Some(view) = self.picture(&m.normal_map, true) {
            to.normal_map = Some(NormalMap {
                strength: within(m.normal_strength, 1.0, 0.0, 8.0),
                ..NormalMap::new(view)
            });
        }
        if let Some(view) = self.picture(&m.glow_map, false) {
            to.emissive_map = Some(EmissiveMap {
                srgb: realistic,
                ..EmissiveMap::new(view)
            });
        }
    }

    pub fn clear(&mut self) {
        self.files.clear();
        self.pictures.clear();
        self.finishes.clear();
    }
}

fn known_or_plain(file: Option<&File>) -> MaterialFile {
    file.map_or_else(MaterialFile::default, |f| f.read.clone())
}

fn finish_key(m: &Material) -> [String; 3] {
    [&m.occlusion_map, &m.roughness_map, &m.metal_map].map(String::clone)
}

/// How often the pictures of a material repeat, as numbers that make sense.
pub(super) fn tiles(m: &Material) -> [f32; 2] {
    m.tiles.map(|t| within(t, 1.0, -1.0e4, 1.0e4))
}

/// Makes a material whose colors are as people chose them one for a scene
/// with `Lighting3d`. One that is light already, like those of glTF models,
/// stays.
pub(super) fn as_light(lit: &mut LitMaterial, map: Option<&mut EmissiveMap>) {
    if lit.texture_color_space == ColorSpace::Srgb {
        return;
    }
    lit.texture_color_space = ColorSpace::Srgb;
    let [r, g, b, a] = lit.base.tint;
    let [r, g, b] = chosen_light([r, g, b]);
    lit.base.tint = [r, g, b, a];
    lit.emissive = chosen_light(lit.emissive);
    if let Some(map) = map {
        map.srgb = true;
    }
}

/// The color of a mesh that a model is multiplied with.
pub(super) fn tint_of(mesh: &Mesh, more: [f32; 4], realistic: bool) -> [f32; 4] {
    let [r, g, b, a]: [f32; 4] = std::array::from_fn(|i| (mesh.color[i] * more[i]).max(0.0));
    if realistic {
        let [r, g, b] = chosen_light([r, g, b]);
        return [r, g, b, a];
    }
    [r, g, b, a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_numbers_make_a_sensible_material() {
        let m = Material {
            tiles: [f32::NAN, 1.0e9],
            ..Default::default()
        };
        assert_eq!(tiles(&m), [1.0, 1.0e4]);
        assert_eq!(within(f32::NAN, 0.6, 0.0, 1.0), 0.6);
        assert_eq!(within(7.0, 0.6, 0.0, 1.0), 1.0);
    }

    #[test]
    fn files_are_read_again_when_they_change() {
        let root = std::env::temp_dir().join(format!("materials-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("oak.material.json");
        std::fs::write(&path, r#"{ "roughness": 0.9, "color": [1, 0.5, 0.2, 1] }"#).unwrap();
        let mut materials = Materials::new(root.clone());
        let oak = Material::file("oak.material.json");
        let read = materials.resolve(&oak);
        assert_eq!((read.material.roughness, read.color[1]), (0.9, 0.5));
        // Half written: it stays as it was, and says so.
        let later = SystemTime::now() + RETRY;
        let write = |text: &str, at: SystemTime| {
            std::fs::write(&path, text).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(at).unwrap();
        };
        write(r#"{ "roughness": "#, later);
        let again = |m: &mut Materials| {
            m.files.get_mut("oak.material.json").unwrap().looked = Instant::now() - RETRY;
            m.resolve(&oak).material.roughness
        };
        assert_eq!(again(&mut materials), 0.9);
        assert_eq!(materials.problems.len(), 1, "{:?}", materials.problems);
        write(r#"{ "roughness": 0.3 }"#, later + RETRY);
        assert_eq!(again(&mut materials), 0.3);
        assert!(materials.problems.is_empty());
        // An editor's unsaved changes show at once.
        drafts::set(&path, Some(br#"{ "roughness": 0.1 }"#.to_vec()));
        assert_eq!(materials.resolve(&oak).material.roughness, 0.1);
        drafts::set(&path, None);
        assert_eq!(materials.resolve(&oak).material.roughness, 0.3);
        let _ = std::fs::remove_dir_all(root);
    }
}
