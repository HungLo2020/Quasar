//! What meshes are made of: reads [`Material`]s and their pictures.
use super::cameras;
use super::pictures::{Problems, read_image};
use quasar_assets::model::{MipColor, ModelImage, ModelSampler};
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::render::Mesh;
use quasar_components::{Material, MaterialFile, ParameterValue};
use quasar_frame::Gpu;
use quasar_render_3d::{
    ColorSpace, CompiledShader, EmissiveMap, FinishMap, LitMaterial, MaterialShader, NormalMap,
    ShaderMaterial, ShadingModel, SurfaceMaterial, SurfaceRenderState3D, UploadedTexture,
    chosen_light, classic_shine, finish_image, glass_opacity,
};
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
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

/// A shader with the settings of a material.
struct Shaded {
    path: String,
    parameters: BTreeMap<String, ParameterValue>,
    /// Which version of the shader's file it is.
    revision: u64,
    /// What the shader's pictures were.
    pictures: Vec<Option<TextureView>>,
    shader: ShaderMaterial,
    /// What is wrong with the settings.
    problems: Vec<String>,
    is_used: bool,
}

/// The materials of a part's meshes, read when they are first drawn. Files
/// are read again when they change.
pub(super) struct Materials {
    root: AssetFiles,
    files: AssetCache<MaterialFile>,
    /// What the files last said when they could be read.
    good: HashMap<String, MaterialFile>,
    /// Those for colors, and those that are bumps.
    pictures: [AssetCache<Picture>; 2],
    /// Openness, roughness and metal, by [`finish_key`].
    finishes: AssetCache<Picture>,
    shaders: AssetCache<CompiledShader>,
    /// What the files of shaders last were without mistakes, and their
    /// revisions.
    good_shaders: HashMap<String, (CompiledShader, u64)>,
    /// By [`shader_key`].
    shaded: HashMap<u64, Shaded>,
    /// The pictures that cameras draw.
    pub cameras: cameras::Shown,
    pub problems: Problems,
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
    let sample = image.sample();
    Ok(Picture {
        texture,
        mean: average(&sample, |c| c),
        light: average(&sample, chosen_light),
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
    pub fn new(root: AssetFiles) -> Self {
        Self {
            root,
            files: AssetCache::default(),
            good: HashMap::new(),
            pictures: [AssetCache::lasting(), AssetCache::lasting()],
            finishes: AssetCache::lasting(),
            shaders: AssetCache::default(),
            good_shaders: HashMap::new(),
            shaded: HashMap::new(),
            cameras: Default::default(),
            problems: Problems::default(),
        }
    }

    /// Call it before each frame's [`Self::load`]s.
    pub fn start(&mut self) {
        self.problems.sweep();
        self.shaded.retain(|_, s| std::mem::take(&mut s.is_used));
    }

    /// The material `m` is, with what its file says.
    pub fn resolve(&mut self, m: &Material) -> MaterialFile {
        if m.file.is_empty() {
            return MaterialFile {
                material: m.clone(),
                ..Default::default()
            };
        }
        let found = self.files.get(&self.root, &m.file, |files, path| {
            let text = files.read_text(path).map_err(|e| e.message().to_owned())?;
            serde_json::from_str::<MaterialFile>(&text).map_err(|e| e.to_string())
        });
        if found.is_new || found.content.is_err() {
            self.problems.note(&m.file, found.content);
            if let Ok(read) = found.content {
                self.good.insert(m.file.clone(), read.clone());
            }
        }
        // A file that is broken, perhaps half written, keeps its last content.
        self.good.get(&m.file).cloned().unwrap_or_default()
    }

    fn need(&mut self, gpu: &Gpu, surface: &mut SurfaceRenderState3D, path: &str, bumps: bool) {
        if path.is_empty() {
            return;
        }
        if let Some(name) = cameras::name_of(path) {
            if !self.cameras.contains_key(name) {
                self.problems.keep(&cameras::missing(path));
            }
            return;
        }
        let color = if bumps {
            MipColor::Normal
        } else {
            MipColor::Srgb
        };
        let pictures = &mut self.pictures[usize::from(bumps)];
        let old = pictures.peek(path).map(|p| p.texture.view().clone());
        let found = pictures.get(&self.root, path, |files, path| {
            upload(gpu, surface, &read_image(files, path)?, color)
        });
        if let (true, Some(old)) = (found.is_new, old) {
            surface.remove_texture_sampler(&old);
        }
        if found.is_new || found.content.is_err() {
            self.problems.note(path, found.content);
        }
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
        self.load_shader(gpu, surface, m);
        let Some(key) = finish_key(m) else {
            return;
        };
        let old = self.finishes.peek(&key).map(|p| p.texture.view().clone());
        // What went wrong is a line for each picture.
        let found = self.finishes.get(&self.root, &key, |files, _| {
            let paths = [&m.occlusion_map, &m.roughness_map, &m.metal_map];
            // The same picture is often all three.
            let mut images = HashMap::new();
            for path in paths.into_iter().filter(|p| !p.is_empty()) {
                images
                    .entry(path)
                    .or_insert_with(|| read_image(files, path));
            }
            let wrong = |(path, read): (&&String, &Result<_, String>)| {
                let e = read.as_ref().err()?;
                Some(format!("{path}: {e}"))
            };
            let wrong: Vec<_> = images.iter().filter_map(wrong).collect();
            if !wrong.is_empty() {
                return Err(wrong.join("\n"));
            }
            let [occlusion, roughness, metal] =
                paths.map(|path| images.get(path).and_then(|image| image.as_ref().ok()));
            let first = paths.into_iter().find(|p| !p.is_empty());
            finish_image(occlusion, roughness, metal)
                .ok_or_else(|| "has no size".to_owned())
                .and_then(|image| upload(gpu, surface, &image, MipColor::Linear))
                .map_err(|e| format!("{}: {e}", first.map_or("", |p| p)))
        });
        if let (true, Some(old)) = (found.is_new, old) {
            surface.remove_texture_sampler(&old);
        }
        if let Err(wrong) = found.content {
            wrong.lines().for_each(|e| self.problems.keep(e));
        }
    }

    /// Reads the shader of `m`, and gives it its settings.
    fn load_shader(&mut self, gpu: &Gpu, surface: &mut SurfaceRenderState3D, m: &Material) {
        if m.shader.is_empty() {
            return;
        }
        let found = self.shaders.get(&self.root, &m.shader, |files, path| {
            let mut read = |path: &str| files.read_text(path).map_err(|e| e.message().to_owned());
            let text = quasar_shader_graph::source_of(path, &mut read)?;
            let shader = MaterialShader::new(&text).map_err(|e| e.to_string())?;
            shader.compile(gpu).map_err(|e| e.to_string())
        });
        if found.is_new || found.content.is_err() {
            self.problems.note(&m.shader, found.content);
            if let Ok(shader) = found.content {
                let good = (shader.clone(), found.revision);
                self.good_shaders.insert(m.shader.clone(), good);
            }
        }
        // One with mistakes, perhaps half written, stays as it was.
        let Some((shader, revision)) = self.good_shaders.get(&m.shader).cloned() else {
            return;
        };
        for value in m.parameters.values() {
            if let ParameterValue::Picture(path) = value {
                self.need(gpu, surface, path, false);
            }
        }
        let view = |name: &String| match m.parameters.get(name) {
            Some(ParameterValue::Picture(path)) => self.color(path).cloned(),
            _ => None,
        };
        let names = shader.shader().textures();
        let pictures: Vec<_> = names.iter().map(view).collect();
        let key = shader_key(m);
        let is_same = |s: &Shaded| {
            s.revision == revision
                && s.path == m.shader
                && s.parameters == m.parameters
                && s.pictures == pictures
        };
        if !self.shaded.get(&key).is_some_and(is_same) {
            let (numbers, problems) = settings(shader.shader(), m);
            let numbers: Vec<_> = numbers.iter().map(|(n, v)| (*n, &v[..])).collect();
            let given = names.iter().zip(&pictures);
            let given: Vec<_> = given
                .filter_map(|(name, view)| Some((name.as_str(), view.as_ref()?)))
                .collect();
            let shader = match shader.with(gpu, &numbers, &given) {
                Ok(shader) => shader,
                Err(e) => return self.problems.keep(&format!("{}: {e}", m.shader)),
            };
            let shaded = Shaded {
                path: m.shader.clone(),
                parameters: m.parameters.clone(),
                revision,
                pictures,
                shader,
                problems,
                is_used: true,
            };
            self.shaded.insert(key, shaded);
        }
        if let Some(shaded) = self.shaded.get_mut(&key) {
            shaded.is_used = true;
            shaded.problems.iter().for_each(|p| self.problems.keep(p));
        }
    }

    fn picture(&self, path: &str, bumps: bool) -> Option<&TextureView> {
        if let Some(name) = cameras::name_of(path) {
            return self.cameras.get(name).map(|image| &image.view);
        }
        let picture = self.pictures[usize::from(bumps)].peek(path)?;
        Some(picture.texture.view())
    }

    /// The picture of a mesh's color, read by [`Self::load`].
    pub fn color(&self, path: &str) -> Option<&TextureView> {
        self.picture(path, false)
    }

    /// The light that the picture at `path` gives back on average: all of it
    /// without one.
    pub fn light(&self, path: &str) -> [f32; 3] {
        let picture = self.pictures[0].peek(path);
        picture.map_or([1.0; 3], |p| p.light)
    }

    /// Makes `to` of the material `m`. `color` is that of the mesh, as light
    /// if the scene is `realistic`.
    pub fn apply(&self, to: &mut SurfaceMaterial, m: &Material, color: [f32; 3], realistic: bool) {
        let finish = finish_key(m).and_then(|key| self.finishes.peek(&key));
        let metal = within(m.metal, 0.0, 0.0, 1.0);
        let roughness = within(m.roughness, 0.6, 0.0, 1.0);
        let transmission = within(m.transmission, 0.0, 0.0, 1.0);
        let lit = &mut to.lit;
        if !m.shader.is_empty()
            && let Some(shaded) = self.shaded.get(&shader_key(m))
        {
            if shaded.shader.shader().is_see_through() {
                (lit.base.transparent, lit.base.depth_write) = (true, false);
            }
            to.shader = Some(shaded.shader.clone());
        }
        if m.cutout > 0.0 {
            lit.alpha_cutoff = m.cutout.min(1.0);
        }
        if lit.shading == ShadingModel::Unlit {
            return;
        }
        if realistic {
            lit.shading = ShadingModel::Realistic;
            (lit.metallic, lit.roughness) = (metal, roughness);
            if transmission > 0.0 {
                let thickness = within(m.thickness, 0.0, 0.0, 1.0e4);
                lit.let_through(transmission, thickness, within(m.refraction, 1.5, 1.0, 4.0));
            }
            to.finish_map = finish.map(|f| FinishMap {
                texture_view: f.texture.view().clone(),
                occlusion: 1.0,
            });
        } else {
            let [_, rough, metallic] = finish.map_or([1.0; 3], |f| f.mean);
            (lit.specular, lit.shininess) =
                classic_shine(color, metal * metallic, roughness * rough);
            if transmission > 0.0 {
                lit.base.tint[3] *= glass_opacity(transmission, color);
                (lit.base.transparent, lit.base.depth_write) = (true, false);
            }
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
        self.pictures.iter_mut().for_each(AssetCache::clear);
        self.finishes.clear();
        self.shaders.clear();
        self.good_shaders.clear();
        self.shaded.clear();
    }
}

/// Names a shader with its settings.
fn shader_key(m: &Material) -> u64 {
    let mut key = DefaultHasher::new();
    m.shader.hash(&mut key);
    for (name, value) in &m.parameters {
        name.hash(&mut key);
        match value {
            ParameterValue::Switch(on) => on.hash(&mut key),
            ParameterValue::Number(v) => v.to_bits().hash(&mut key),
            ParameterValue::Numbers(all) => all.iter().for_each(|v| v.to_bits().hash(&mut key)),
            ParameterValue::Picture(path) => path.hash(&mut key),
        }
    }
    key.finish()
}

/// The settings of `m` that are numbers and fit its `shader`, and what is
/// wrong with the others.
fn settings<'m>(
    shader: &MaterialShader,
    m: &'m Material,
) -> (Vec<(&'m str, Vec<f32>)>, Vec<String>) {
    let (mut numbers, mut problems) = (Vec::new(), Vec::new());
    for (name, value) in &m.parameters {
        let values = match value {
            ParameterValue::Switch(on) => vec![f32::from(*on)],
            ParameterValue::Number(v) => vec![*v],
            ParameterValue::Numbers(all) => all.clone(),
            ParameterValue::Picture(_) => {
                if let Err(e) = shader.check_texture(name) {
                    problems.push(format!("{}: {e}", m.shader));
                }
                continue;
            }
        };
        match shader.check_parameter(name, &values) {
            Ok(()) => numbers.push((name.as_str(), values)),
            Err(e) => problems.push(format!("{}: {e}", m.shader)),
        }
    }
    (numbers, problems)
}

/// Names the pictures of how open, rough and metal `m` is, if it has any.
fn finish_key(m: &Material) -> Option<String> {
    let maps = [&m.occlusion_map, &m.roughness_map, &m.metal_map];
    let any = maps.iter().any(|path| !path.is_empty());
    any.then(|| maps.map(String::as_str).join("\n"))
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
        let mut materials = Materials::new(AssetFiles::folder(&root));
        let oak = Material::file("oak.material.json");
        let read = materials.resolve(&oak);
        assert_eq!((read.material.roughness, read.color[1]), (0.9, 0.5));
        // Half written: it stays as it was, and says so.
        let write = |text: &str| {
            std::fs::write(&path, text).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1100));
        };
        write(r#"{ "roughness": "#);
        assert_eq!(materials.resolve(&oak).material.roughness, 0.9);
        assert_eq!(materials.problems.len(), 1, "{:?}", &*materials.problems);
        write(r#"{ "roughness": 0.3 }"#);
        assert_eq!(materials.resolve(&oak).material.roughness, 0.3);
        assert!(materials.problems.is_empty());
        // An editor's unsaved changes show at once.
        quasar_assets::drafts::set(&path, Some(br#"{ "roughness": 0.1 }"#.to_vec()));
        assert_eq!(materials.resolve(&oak).material.roughness, 0.1);
        quasar_assets::drafts::set(&path, None);
        assert_eq!(materials.resolve(&oak).material.roughness, 0.3);
        let _ = std::fs::remove_dir_all(root);
    }
}
