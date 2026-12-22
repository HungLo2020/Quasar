//! The built-in part `objects`: meshes, models and text.
use super::bounced::{self, Sorted};
use super::material::{self, Materials, as_light, average_light, tint_of};
use super::models::{self, Models};
use super::{SceneModel, SeeThrough, StandardFrame, StandardPart, Step, StepContext};
use crate::pipeline::read_picture;
use quasar_components::MaterialFile;
use quasar_components::render::Shape;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4 as GMat4, Vec3};
use quasar_render_3d::{
    BlendMode, BounceThing, LitMaterial, MAX_INSTANCES, Mat4, Material, MaterialConversion,
    Mesh as GpuMesh, MeshData, MeshFacePolicy, PassOptions, ShadingModel, ShadowCaster,
    SkinnedCrowd, SkinningPass, SubmissionConfig, SurfaceDraw3D, SurfaceMaterial,
    SurfaceRenderState3D, UploadedModel,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use vulkanic_gal::CommandBuffer;

/// A texture the feature uploaded.
pub(super) struct Image {
    _texture: vulkanic_gal::Texture,
    pub view: vulkanic_gal::TextureView,
    pub size: (u32, u32),
}

impl Image {
    pub fn new(gpu: &Gpu, label: &str, size: (u32, u32), rgba: &[u8]) -> GraphicsResult<Self> {
        let (texture, view) = quasar_frame::rgba8_texture(gpu, label, size.0, size.1, rgba)?;
        Ok(Self {
            _texture: texture,
            view,
            size,
        })
    }
}

/// Pictures read from the asset folder the first time they are drawn.
pub(super) struct Pictures {
    root: PathBuf,
    /// By path, and whether they are smoothed.
    pictures: HashMap<(String, bool), Result<Image, Instant>>,
    pub problems: Vec<String>,
}

impl Pictures {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            pictures: HashMap::new(),
            problems: Vec::new(),
        }
    }

    /// Reads a picture unless it was. One that failed is tried again after
    /// a while.
    pub fn need(&mut self, gpu: &Gpu, path: &str, smooth: bool) {
        let key = (path.to_owned(), smooth);
        match self.pictures.get(&key) {
            Some(Err(at)) if at.elapsed() >= models::RETRY => {}
            Some(_) => return,
            None => {}
        }
        let own = format!("{path}: ");
        let loaded = read_picture(&self.root.join(path)).and_then(|(w, h, rgba)| {
            Image::new(gpu, path, (w, h), &rgba).map_err(|e| own.clone() + &e.to_string())
        });
        self.problems.retain(|p| !p.starts_with(&own));
        let picture = loaded.map_err(|e| {
            if !self.pictures.contains_key(&key) {
                eprintln!("standard renderer: {e}");
            }
            self.problems.push(own + &e);
            Instant::now()
        });
        self.pictures.insert(key, picture);
    }

    pub fn get(&self, path: &str, smooth: bool) -> Option<&Image> {
        self.pictures.get(&(path.to_owned(), smooth))?.as_ref().ok()
    }

    pub fn all(&self) -> impl Iterator<Item = (&vulkanic_gal::TextureView, bool)> {
        self.pictures
            .iter()
            .filter_map(|((_, smooth), p)| Some((&p.as_ref().ok()?.view, *smooth)))
    }

    pub fn clear(&mut self) {
        self.pictures.clear();
    }
}

/// Text is rasterized at this many pixels per line.
const TEXT_PX: f32 = 64.0;

/// Rasterizes one line of text, white with coverage alpha.
fn rasterize_text(
    engine: &mut quasar_text::TextEngine,
    raster: &mut quasar_text::GlyphRasterizer,
    text: &str,
) -> Option<(u32, u32, Vec<u8>)> {
    let style = quasar_text::TextStyle::new(TEXT_PX);
    let layout = engine.layout(text, &style, None).ok()?;
    let (w, h) = (
        layout.width().ceil() as i64 + 2,
        layout.height().ceil() as i64 + 2,
    );
    if w <= 2 || h <= 2 {
        return None;
    }
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for glyph in layout.glyphs() {
        let Some(r) = raster.rasterize(engine, glyph) else {
            continue;
        };
        let gx = glyph.x.round() as i64 + r.left as i64 + 1;
        let gy = glyph.baseline.round() as i64 - r.top as i64 + 1;
        for y in 0..r.height as i64 {
            for x in 0..r.width as i64 {
                let (px, py) = (gx + x, gy + y);
                if px < 0 || py < 0 || px >= w || py >= h {
                    continue;
                }
                let i = (y * r.width as i64 + x) as usize;
                let a = if r.color {
                    r.data[i * 4 + 3]
                } else {
                    r.data[i]
                };
                let at = ((py * w + px) * 4) as usize;
                let old = rgba[at + 3];
                rgba[at..at + 4].copy_from_slice(&[255, 255, 255, old.max(a)]);
            }
        }
    }
    Some((w as u32, h as u32, rgba))
}

fn shape_data(shape: &Shape) -> Option<MeshData> {
    Some(match shape {
        Shape::Cube => MeshData::cuboid([0.5; 3]),
        Shape::Sphere => MeshData::sphere(0.5, 16, 24),
        Shape::Cylinder => MeshData::cylinder(0.5, 0.5, 24),
        Shape::Plane => MeshData::plane(0.5, 0.5, 1),
        Shape::Quad => MeshData::plane(0.5, 0.5, 1).transformed(Mat4::from_glam(
            GMat4::from_rotation_x(std::f32::consts::FRAC_PI_2),
        )),
        Shape::Model(_) => return None,
    })
}

/// One thing to draw this frame.
pub(super) struct Placed {
    pub mesh: GpuMesh,
    pub model: Mat4,
    pub material: SurfaceMaterial,
    pub casts_shadow: bool,
    /// A ball or the like that nobody sees from inside.
    pub closed: bool,
}

impl Placed {
    /// Whether `at` is inside of it, and it is closed.
    fn encloses(&self, at: Vec3) -> bool {
        let inside = self.model.to_glam().inverse().transform_point3(at);
        self.closed && inside.abs().cmplt(Vec3::splat(0.5)).all()
    }

    pub fn draw(&self) -> SurfaceDraw3D<'_> {
        SurfaceDraw3D {
            mesh: &self.mesh,
            model: self.model,
            material: self.material.clone(),
        }
    }
}

/// Draws a [`StandardFrame`]'s meshes and texts.
pub(super) struct Objects {
    root: PathBuf,
    surface: SurfaceRenderState3D,
    solid: Vec<Placed>,
    see_through: Vec<(SeeThrough, Placed)>,
    shapes: HashMap<String, GpuMesh>,
    /// The shapes that light bounces off, and what it does now.
    sorted_shapes: HashMap<String, Sorted>,
    bounces: Vec<BounceThing>,
    /// Text: a double-sided quad.
    card: GpuMesh,
    white: Image,
    images: HashMap<String, Option<Image>>,
    materials: Materials,
    /// Whether models have the materials of a scene with `Lighting3d`.
    realistic: bool,
    library: Models,
    models: HashMap<String, Option<DrawnModel>>,
    skinning: Option<SkinningPass>,
    texts: HashMap<String, Option<Image>>,
    fonts: Option<(quasar_text::TextEngine, quasar_text::GlyphRasterizer)>,
    /// Files that did not load, and when: each is tried again every
    /// second, so a file added or fixed later shows up.
    failed: HashMap<String, Instant>,
    /// Problems loading assets, printed once each.
    own_problems: Vec<String>,
    /// These, and those with materials.
    problems: Vec<String>,
}

const NO_CLIP: &str = "has no animation called";

/// Says that the model at `path` has no clip called `clip`.
fn no_clip(path: &str, clip: &str, model: &SceneModel) -> String {
    let names: Vec<_> = model.clips().map(|(n, _)| format!("{n:?}")).collect();
    if names.is_empty() {
        return format!("{path} {NO_CLIP} {clip:?}: it has no animations");
    }
    format!("{path} {NO_CLIP} {clip:?}; it has {}", names.join(", "))
}

/// A model on the GPU.
struct DrawnModel {
    scene: Arc<SceneModel>,
    uploaded: UploadedModel,
    /// Skinned parts, by model instance: a posed copy for each entity.
    crowds: HashMap<usize, SkinnedCrowd>,
    /// What light bounces off, by primitive, once it is needed.
    sorted: HashMap<usize, Sorted>,
    /// The light that its pictures give back on average.
    lights: HashMap<usize, [f32; 3]>,
}

/// One part of a model, for an entity.
struct ModelDraw<'a> {
    draw: SurfaceDraw3D<'a>,
    primitive: usize,
    skinned: bool,
}

impl DrawnModel {
    /// Records the skinning for entities in the poses `poses`.
    fn skin(
        &mut self,
        gpu: &Gpu,
        pass: &mut SkinningPass,
        poses: &[Vec<[[f32; 4]; 4]>],
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let data = self.scene.data();
        let mut encoder = None;
        for (i, instance) in data.instances.iter().enumerate() {
            let Some(skin) = instance.skin.and_then(|s| data.skins.get(s)) else {
                continue;
            };
            let part = &data.primitives[instance.primitive];
            if part.skin.is_none() || poses.is_empty() {
                continue;
            }
            let crowd = match self.crowds.remove(&i) {
                Some(crowd) if crowd.capacity() >= poses.len() => crowd,
                old => {
                    if let Some(mut old) = old {
                        old.release(gpu)?;
                    }
                    let material = &data.materials[part.material];
                    let mut placed = part.clone();
                    for v in &mut placed.vertices {
                        v.uv = material.base_uv.apply(v.uv);
                    }
                    let mut crowd = SkinnedCrowd::from_model_primitive(
                        gpu,
                        &placed,
                        skin.joints.len(),
                        poses.len().next_power_of_two(),
                    )?;
                    crowd.set_face_policy(if material.double_sided {
                        MeshFacePolicy::DoubleSided
                    } else {
                        MeshFacePolicy::SingleSided
                    });
                    if let Some((min, max)) = self.scene.skin_bounds() {
                        crowd.set_local_bounds(min, max)?;
                    }
                    crowd
                }
            };
            let crowd = self.crowds.entry(i).or_insert(crowd);
            let palettes: Vec<Vec<Mat4>> = poses
                .iter()
                .map(|p| skin.joint_matrices(p).into_iter().map(Mat4).collect())
                .collect();
            let palettes: Vec<&[Mat4]> = palettes.iter().map(Vec::as_slice).collect();
            let encoder = encoder.get_or_insert_with(|| gpu.encoder("skinned models"));
            pass.record_crowd(gpu, encoder, crowd, &palettes)?;
        }
        Ok(encoder.map(|e| e.finish()))
    }

    /// Gets the parts ready that light bounces off.
    fn sort(&mut self) {
        let data = self.scene.data();
        for instance in data.instances.iter().filter(|i| i.skin.is_none()) {
            let part = &data.primitives[instance.primitive];
            self.sorted.entry(instance.primitive).or_insert_with(|| {
                let corners = part.vertices.iter().map(|v| v.position).collect();
                Sorted::new(corners, part.indices.clone())
            });
            let material = &data.materials[part.material];
            for picture in [material.base_texture, material.emissive_texture] {
                let Some(picture) = picture else { continue };
                let Some(image) = data
                    .textures
                    .get(picture)
                    .and_then(|t| data.images.get(t.image))
                else {
                    continue;
                };
                self.lights
                    .entry(picture)
                    .or_insert_with(|| average_light(&image.rgba));
            }
        }
    }

    /// The light that the color and the glow of a part give back on average.
    fn light(&self, primitive: usize) -> [[f32; 3]; 2] {
        let data = self.scene.data();
        let part = &data.primitives[primitive];
        let material = &data.materials[part.material];
        [material.base_texture, material.emissive_texture].map(|picture| {
            let light = picture.and_then(|p| self.lights.get(&p));
            light.copied().unwrap_or([1.0; 3])
        })
    }

    /// The draws of the entity in slot `slot` of the last [`Self::skin`],
    /// posed as `pose`.
    fn draws(&self, slot: usize, root: Mat4, pose: &[[[f32; 4]; 4]]) -> Vec<ModelDraw<'_>> {
        let instances = &self.scene.data().instances;
        let draw = |(i, instance): (usize, &quasar_assets::model::ModelInstance)| {
            let primitive = instance.primitive;
            let whole = |draw, skinned| ModelDraw {
                draw,
                primitive,
                skinned,
            };
            if let Some(crowd) = self.crowds.get(&i) {
                // The joints already place it in the model.
                let mut draw = self.uploaded.primitive_draw(instance.primitive, root)?;
                draw.mesh = crowd.instance(slot);
                return Some(whole(draw, true));
            }
            let node = pose.get(instance.node).copied();
            let local = Mat4(node.unwrap_or(instance.transform));
            let draw = self.uploaded.primitive_draw(primitive, root * local)?;
            Some(whole(draw, false))
        };
        instances.iter().enumerate().filter_map(draw).collect()
    }
}

impl Objects {
    /// Shares its model files with the game's world.
    pub fn new(gpu: &Gpu, root: PathBuf, library: Models) -> GraphicsResult<Self> {
        let quad = MeshData::plane(0.5, 0.5, 1).transformed(Mat4::from_glam(
            GMat4::from_rotation_x(std::f32::consts::FRAC_PI_2),
        ));
        let mut card = GpuMesh::upload(gpu, &quad.vertices, &quad.indices)?;
        card.set_face_policy(MeshFacePolicy::DoubleSided);
        Ok(Self {
            materials: Materials::new(root.clone()),
            realistic: false,
            root,
            surface: surface(gpu)?,
            solid: Vec::new(),
            see_through: Vec::new(),
            shapes: HashMap::new(),
            sorted_shapes: HashMap::new(),
            bounces: Vec::new(),
            card,
            white: Image::new(gpu, "standard white", (1, 1), &[255; 4])?,
            images: HashMap::new(),
            library,
            models: HashMap::new(),
            skinning: None,
            texts: HashMap::new(),
            fonts: None,
            failed: HashMap::new(),
            own_problems: Vec::new(),
            problems: Vec::new(),
        })
    }

    fn problem(&mut self, message: String) {
        if !self.own_problems.contains(&message) {
            eprintln!("standard renderer: {message}");
            self.own_problems.push(message);
        }
    }

    /// Whether to load the file at `path`: not loaded yet, or it failed a
    /// while ago.
    fn due(&self, path: &str, seen: bool) -> bool {
        !seen
            || self
                .failed
                .get(path)
                .is_some_and(|t| t.elapsed() >= models::RETRY)
    }

    /// Notes how loading `path` went, passing on what loaded.
    fn loaded<T>(&mut self, path: &str, result: Result<T, String>) -> Option<T> {
        let own = format!("{path}: ");
        match result {
            Ok(t) => {
                if self.failed.remove(path).is_some() {
                    self.own_problems.retain(|p| !p.starts_with(&own));
                }
                Some(t)
            }
            Err(e) => {
                let message = own.clone() + &e;
                if !self.own_problems.contains(&message) {
                    self.own_problems.retain(|p| !p.starts_with(&own));
                    self.problem(message);
                }
                self.failed.insert(path.to_owned(), Instant::now());
                None
            }
        }
    }

    fn shape_key(shape: &Shape, tiles: [f32; 2]) -> String {
        format!("{shape:?} {tiles:?}")
    }

    /// Forgets the models, whose materials depend on how the scene is lit.
    fn drop_models(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for (_, model) in self.models.drain() {
            if let Some(mut m) = model {
                for (_, mut crowd) in m.crowds.drain() {
                    crowd.release(gpu)?;
                }
                m.uploaded.release(gpu)?;
            }
        }
        Ok(())
    }

    fn ensure_shape(&mut self, gpu: &Gpu, shape: &Shape, tiles: [f32; 2]) -> GraphicsResult<()> {
        let key = Self::shape_key(shape, tiles);
        if self.shapes.contains_key(&key) {
            return Ok(());
        }
        if let Some(mut data) = shape_data(shape) {
            for v in &mut data.vertices {
                v.uv = [v.uv[0] * tiles[0], v.uv[1] * tiles[1]];
            }
            let mut mesh = GpuMesh::upload(gpu, &data.vertices, &data.indices)?;
            if matches!(shape, Shape::Plane | Shape::Quad) {
                mesh.set_face_policy(MeshFacePolicy::DoubleSided);
            }
            self.shapes.insert(key, mesh);
        }
        Ok(())
    }

    fn ensure_image(&mut self, gpu: &Gpu, path: &str) {
        if path.is_empty() || !self.due(path, self.images.contains_key(path)) {
            return;
        }
        let file = self.root.join(path);
        let read = read_picture(&file).map_err(|e| {
            let full = format!("{}: ", file.display());
            e.strip_prefix(&full).unwrap_or(&e).to_owned()
        });
        let image = read.and_then(|(w, h, rgba)| {
            let (texture, view) =
                quasar_frame::rgba8_texture(gpu, path, w, h, &rgba).map_err(|e| e.to_string())?;
            Ok(Image {
                _texture: texture,
                view,
                size: (w, h),
            })
        });
        let image = self.loaded(path, image);
        self.images.insert(path.to_owned(), image);
    }

    fn ensure_model(&mut self, gpu: &Gpu, path: &str) {
        if !self.due(path, self.models.contains_key(path)) {
            return;
        }
        let found = self.library.get(path);
        if let (Ok(scene), Some(Some(drawn))) = (&found, self.models.get(path))
            && Arc::ptr_eq(scene, &drawn.scene)
        {
            // It still lacks a picture.
            self.failed.insert(path.to_owned(), Instant::now());
            return;
        }
        let model = found.and_then(|scene| {
            let uploaded = UploadedModel::upload(
                gpu,
                scene.data(),
                quasar_render_3d::ModelUploadOptions {
                    material_conversion: if self.realistic {
                        MaterialConversion::Realistic
                    } else {
                        MaterialConversion::ClassicApproximation
                    },
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
            uploaded
                .bind_samplers(gpu, &mut self.surface)
                .map_err(|e| e.to_string())?;
            Ok(DrawnModel {
                scene,
                uploaded,
                crowds: HashMap::new(),
                sorted: HashMap::new(),
                lights: HashMap::new(),
            })
        });
        let model = self.loaded(path, model);
        if let Some(lacks) = model.as_ref().and_then(|m| m.scene.missing()) {
            let _ = self.loaded::<()>(path, Err(lacks));
        }
        self.models.insert(path.to_owned(), model);
    }

    fn ensure_text(&mut self, gpu: &Gpu, text: &str) {
        if text.is_empty() || self.texts.contains_key(text) {
            return;
        }
        if self.fonts.is_none() {
            match quasar_systems::ui::UiFont::default().engine() {
                Ok(engine) => self.fonts = Some((engine, quasar_text::GlyphRasterizer::new())),
                Err(e) => {
                    self.problem(format!("text font: {e}"));
                    self.texts.insert(text.to_owned(), None);
                    return;
                }
            }
        }
        let (engine, raster) = self.fonts.as_mut().expect("just made");
        let image = rasterize_text(engine, raster, text).and_then(|(w, h, rgba)| {
            quasar_frame::rgba8_texture(gpu, "text", w, h, &rgba)
                .ok()
                .map(|(texture, view)| Image {
                    _texture: texture,
                    view,
                    size: (w, h),
                })
        });
        // Keep the cache bounded for games with changing text.
        if self.texts.len() > 512 {
            self.texts.clear();
        }
        self.texts.insert(text.to_owned(), image);
    }
}

/// The light that bounces off something solid with `material`, whose pictures
/// give back `pictures`: that of its color and that of its glow.
fn bounce(
    sorted: &Sorted,
    model: Mat4,
    material: &SurfaceMaterial,
    pictures: [[f32; 3]; 2],
    double_sided: bool,
    shadows: bool,
) -> Option<BounceThing> {
    let lit = &material.lit;
    if lit.base.transparent || lit.shading == ShadingModel::Unlit || lit.alpha_cutoff > 0.0 {
        return None;
    }
    let [r, g, b, _] = lit.base.tint;
    let times = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| a[i] * b[i]);
    Some(BounceThing {
        mesh: sorted.get()?.clone(),
        place: bounced::place(&model.0),
        color: times([r, g, b], pictures[0]),
        glow: times(lit.emissive, pictures[1]),
        double_sided,
        shadows,
    })
}

/// The pass that draws a part's meshes.
pub(super) fn surface(gpu: &Gpu) -> GraphicsResult<SurfaceRenderState3D> {
    SurfaceRenderState3D::with_submission(
        gpu,
        super::MAX_LIGHTS,
        16,
        SubmissionConfig {
            instancing: true,
            frustum_culling: true,
            max_instances: MAX_INSTANCES,
        },
    )
}

/// The material of something no light shines on.
pub(super) fn unlit(base: Material) -> SurfaceMaterial {
    let mut lit = LitMaterial::textured(&base.texture_view);
    lit.base = base;
    lit.shading = ShadingModel::Unlit;
    let mut material: SurfaceMaterial = lit.into();
    material.receives_shadows = false;
    material
}

impl Objects {
    /// Loads what `frame` needs and lists what to draw.
    fn arrange(&mut self, frame: &StandardFrame, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let gpu = ctx.gpu;
        self.solid.clear();
        self.see_through.clear();
        self.bounces.clear();
        let bounces = ctx.bounces();
        let realistic = ctx.realistic().is_some();
        if realistic != self.realistic {
            self.drop_models(gpu)?;
            self.realistic = realistic;
        }
        // What has a material, or is lit as in the world, gets pictures that
        // repeat and stay calm in the distance.
        let mut looks = Vec::with_capacity(frame.meshes.len());
        for m in &frame.meshes {
            let look = match &m.material {
                Some(material) => Some(self.materials.resolve(material)),
                None => realistic.then(MaterialFile::default),
            };
            let texture = match &look {
                Some(look) if m.mesh.texture.is_empty() => look.texture.clone(),
                _ => m.mesh.texture.clone(),
            };
            match (&m.mesh.shape, &look) {
                (Shape::Model(path), _) => self.ensure_model(gpu, path),
                (shape, None) => self.ensure_shape(gpu, shape, [1.0; 2])?,
                (shape, Some(look)) => {
                    self.ensure_shape(gpu, shape, material::tiles(&look.material))?;
                }
            }
            if let Some(look) = &look {
                self.materials
                    .load(gpu, &mut self.surface, &look.material, &texture);
            } else if !texture.is_empty() {
                self.ensure_image(gpu, &texture);
            }
            if bounces {
                match &m.mesh.shape {
                    Shape::Model(path) => {
                        if let Some(Some(model)) = self.models.get_mut(path)
                            && model.sorted.is_empty()
                        {
                            model.sort();
                        }
                    }
                    shape => {
                        _ = self
                            .sorted_shapes
                            .entry(format!("{shape:?}"))
                            .or_insert_with(|| {
                                let data = shape_data(shape).unwrap_or_default();
                                let corners = data.vertices.iter().map(|v| v.position).collect();
                                Sorted::new(corners, data.indices)
                            })
                    }
                }
            }
            looks.push((look, texture));
        }
        for t in &frame.texts {
            self.ensure_text(gpu, &t.text.text);
        }
        // Poses: each entity gets a slot among those with the same model.
        let mut poses: HashMap<&str, Vec<Vec<[[f32; 4]; 4]>>> = HashMap::new();
        let mut unknown = Vec::new();
        let mut slots = Vec::with_capacity(frame.meshes.len());
        for m in &frame.meshes {
            let model = match &m.mesh.shape {
                Shape::Model(path) => self.models.get(path).and_then(Option::as_ref),
                _ => None,
            };
            let (Shape::Model(path), Some(model)) = (&m.mesh.shape, model) else {
                slots.push(0);
                continue;
            };
            if let Some(a) = &m.animation
                && model.scene.duration(&a.clip).is_none()
            {
                unknown.push(no_clip(path, &a.clip, &model.scene));
            }
            let of_model = poses.entry(path).or_default();
            slots.push(of_model.len());
            of_model.push(if model.scene.is_posable() {
                model.scene.pose(m.animation.as_ref())
            } else {
                Vec::new()
            });
        }
        self.own_problems
            .retain(|p| !p.contains(NO_CLIP) || unknown.contains(p));
        for message in unknown {
            self.problem(message);
        }
        for (path, poses) in &poses {
            let Some(Some(model)) = self.models.get_mut(*path) else {
                continue;
            };
            if model.scene.data().skins.is_empty() {
                continue;
            }
            if self.skinning.is_none() {
                self.skinning = Some(SkinningPass::new(gpu)?);
            }
            let pass = self.skinning.as_mut().expect("just made");
            if let Some(commands) = model.skin(gpu, pass, poses)? {
                ctx.submit(commands);
            }
        }

        let texture = |path: &str| -> &vulkanic_gal::TextureView {
            self.images
                .get(path)
                .and_then(Option::as_ref)
                .map_or(&self.white.view, |i| &i.view)
        };
        let mut placed: Vec<Placed> = Vec::new();
        for ((m, slot), (look, picture)) in frame.meshes.iter().zip(&slots).zip(&looks) {
            // What the entity's own material says, for models.
            let own = look.as_ref().filter(|_| m.material.is_some());
            let more = look.as_ref().map_or([1.0; 4], |l| l.color);
            let world = Mat4(m.world);
            match &m.mesh.shape {
                Shape::Model(path) => {
                    let Some(Some(model)) = self.models.get(path) else {
                        continue;
                    };
                    let pose = &poses[path.as_str()][*slot];
                    for part in model.draws(*slot, world, pose) {
                        let d = part.draw;
                        let mut material = d.material;
                        // A model keeps its materials.
                        if m.mesh.unlit {
                            material.lit.shading = ShadingModel::Unlit;
                        }
                        let tint = tint_of(&m.mesh, more, realistic);
                        for (c, k) in material.lit.base.tint.iter_mut().zip(tint) {
                            *c *= k;
                        }
                        if let Some(own) = own {
                            let [r, g, b, _] = material.lit.base.tint;
                            self.materials.apply(
                                &mut material,
                                &own.material,
                                [r, g, b],
                                realistic,
                            );
                        }
                        material.receives_shadows = m.mesh.shadows;
                        if let Some(sorted) = model.sorted.get(&part.primitive)
                            && bounces
                            && !part.skinned
                        {
                            let [color, mut glow] = model.light(part.primitive);
                            if let Some(own) = own.filter(|o| !o.material.glow_map.is_empty()) {
                                glow = self.materials.light(&own.material.glow_map);
                            }
                            let two = d.mesh.face_policy() != MeshFacePolicy::SingleSided;
                            self.bounces.extend(bounce(
                                sorted,
                                d.model,
                                &material,
                                [color, glow],
                                two,
                                m.mesh.shadows,
                            ));
                        }
                        placed.push(Placed {
                            mesh: d.mesh.clone(),
                            model: d.model,
                            material,
                            casts_shadow: m.mesh.shadows,
                            closed: false,
                        });
                    }
                }
                shape => {
                    let tiles = look
                        .as_ref()
                        .map_or([1.0; 2], |l| material::tiles(&l.material));
                    let Some(mesh) = self.shapes.get(&Self::shape_key(shape, tiles)) else {
                        continue;
                    };
                    let color: [f32; 4] = std::array::from_fn(|i| m.mesh.color[i] * more[i]);
                    let mut base = Material::textured(match look {
                        Some(_) => {
                            let picture = self.materials.color(picture);
                            picture.unwrap_or(&self.white.view)
                        }
                        None => texture(picture),
                    });
                    base.transparent = color[3] < 1.0;
                    base.tint = color;
                    let mut material = if m.mesh.unlit {
                        unlit(base)
                    } else {
                        base.tint = color.map(|c| c.max(0.0));
                        base.tint[3] = color[3].clamp(0.0, 1.0);
                        let mut lit = LitMaterial::textured(&base.texture_view);
                        lit.base = base;
                        lit.emissive = m.mesh.emissive.map(|c| c.max(0.0));
                        if let Some(look) = look {
                            for (c, more) in lit.emissive.iter_mut().zip(look.emissive) {
                                *c += more.max(0.0);
                            }
                        }
                        let mut material: SurfaceMaterial = lit.into();
                        material.receives_shadows = m.mesh.shadows;
                        material
                    };
                    if let Some(look) = look {
                        let [r, g, b, _] = color;
                        let to = &mut material;
                        self.materials
                            .apply(to, &look.material, [r, g, b], realistic);
                    }
                    if let Some(sorted) = self.sorted_shapes.get(&format!("{shape:?}"))
                        && bounces
                    {
                        let mut lit = material.clone();
                        as_light(&mut lit.lit, lit.emissive_map.as_mut());
                        let glow = look.as_ref().map_or("", |l| &l.material.glow_map);
                        self.bounces.extend(bounce(
                            sorted,
                            world,
                            &lit,
                            [picture.as_str(), glow].map(|p| self.materials.light(p)),
                            matches!(shape, Shape::Plane | Shape::Quad),
                            m.mesh.shadows,
                        ));
                    }
                    placed.push(Placed {
                        mesh: mesh.clone(),
                        model: world,
                        material,
                        casts_shadow: m.mesh.shadows && !m.mesh.unlit,
                        closed: !matches!(shape, Shape::Plane | Shape::Quad),
                    });
                }
            }
        }
        for p in placed {
            if p.material.lit.base.transparent {
                let (min, max) = p.mesh.local_bounds();
                let middle = (Vec3::from(min) + Vec3::from(max)) / 2.0;
                let distance = ctx
                    .view
                    .distance(p.model.to_glam().transform_point3(middle));
                let at = SeeThrough { layer: 0, distance };
                self.see_through.push((at, p));
            } else {
                self.solid.push(p);
            }
        }

        // Text: cards that let what is behind them through.
        let card = |world: &[[f32; 4]; 4], local: GMat4, tint, image: &_, layer| {
            let world = GMat4::from_cols_array_2d(world);
            let at = SeeThrough {
                layer,
                distance: ctx.view.distance(world.w_axis.truncate()),
            };
            let placed = Placed {
                mesh: self.card.clone(),
                model: Mat4::from_glam(world * local),
                material: unlit(Material {
                    tint,
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(image)
                }),
                casts_shadow: false,
                closed: false,
            };
            (at, placed)
        };
        for t in &frame.texts {
            let Some(Some(image)) = self.texts.get(&t.text.text) else {
                continue;
            };
            let h = t.text.size.max(0.001);
            let w = h * image.size.0 as f32 / image.size.1.max(1) as f32;
            // Anchored at its left end, centred vertically.
            let local = GMat4::from_translation(Vec3::new(w / 2.0, 0.0, 0.0))
                * GMat4::from_scale(Vec3::new(w, h, 1.0));
            self.see_through
                .push(card(&t.world, local, t.text.color, &image.view, i32::MAX));
        }
        Ok(())
    }
}

/// Draws `draws` over what is in the frame's target. They are all light
/// ([`BlendMode::Additive`]) or none is.
pub(super) fn draw(
    surface: &mut SurfaceRenderState3D,
    draws: &[SurfaceDraw3D<'_>],
    ctx: &mut StepContext<'_>,
) -> GraphicsResult<()> {
    if draws.is_empty() {
        return Ok(());
    }
    let mut fog = ctx.fog();
    if let Some(fog) = &mut fog
        && draws[0].material.blend == Some(BlendMode::Additive)
    {
        // Fog hides light; it doesn't add its own to it.
        fog.color = [0.0; 3];
        fog.scattering = 0.0;
    }
    surface.set_fog(fog)?;
    let light: Vec<_> = ctx.realistic().map_or(Vec::new(), |_| {
        let draws = draws.iter().map(|d| {
            let mut material = d.material.clone();
            as_light(&mut material.lit, material.emissive_map.as_mut());
            SurfaceDraw3D {
                mesh: d.mesh,
                model: d.model,
                material,
            }
        });
        draws.collect()
    });
    let draws = if light.is_empty() { draws } else { &light };
    let prepared = surface.prepare(
        ctx.gpu,
        ctx.target,
        ctx.view.lit_camera(),
        ctx.lighting(),
        draws,
        ctx.shadows,
        PassOptions::load(),
    )?;
    let stats = prepared.stats;
    ctx.count(stats.draws as u64, stats.uniform_upload_bytes as u64);
    ctx.submit(prepared.commands);
    Ok(())
}

impl StandardPart for Objects {
    fn name(&self) -> &str {
        "objects"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        match step {
            Step::Prepare => {
                let empty = StandardFrame::default();
                self.arrange(ctx.snapshot.get().unwrap_or(&empty), ctx)?;
                let all = || self.own_problems.iter().chain(&self.materials.problems);
                if !all().eq(&self.problems) {
                    self.problems = all().cloned().collect();
                }
                Ok(())
            }
            Step::Solid | Step::Reflections => {
                // What a probe stands in would hide the room from it.
                let hides = |p: &&Placed| step == Step::Reflections && p.encloses(ctx.view.eye);
                let shown = self.solid.iter().filter(|p| !hides(p));
                let draws: Vec<_> = shown.map(Placed::draw).collect();
                draw(&mut self.surface, &draws, ctx)
            }
            _ => Ok(()),
        }
    }

    fn is_loading(&self) -> bool {
        let models = self.models.values().flatten();
        models
            .flat_map(|m| m.sorted.values())
            .any(|s| s.get().is_none())
    }

    fn bounces(&self) -> Vec<BounceThing> {
        self.bounces.clone()
    }

    fn shadow_casters(&self) -> Vec<ShadowCaster<'_>> {
        let casters = self.solid.iter().filter(|p| p.casts_shadow);
        casters.map(|p| p.draw().shadow_caster()).collect()
    }

    fn see_through(&self, _view: &super::SceneView) -> Vec<SeeThrough> {
        self.see_through.iter().map(|(at, _)| *at).collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let draws: Vec<_> = items
            .iter()
            .map(|&i| self.see_through[i].1.draw())
            .collect();
        draw(&mut self.surface, &draws, ctx)
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.solid.clear();
        self.see_through.clear();
        self.bounces.clear();
        for (_, mut mesh) in self.shapes.drain() {
            mesh.release(gpu)?;
        }
        self.card.release(gpu)?;
        self.drop_models(gpu)?;
        self.materials.clear();
        self.images.clear();
        self.texts.clear();
        self.surface.release(gpu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_one_unit_large() {
        for shape in [
            Shape::Cube,
            Shape::Sphere,
            Shape::Cylinder,
            Shape::Plane,
            Shape::Quad,
        ] {
            let (min, max) = shape_data(&shape).unwrap().bounds().unwrap();
            for i in 0..3 {
                let flat = matches!((&shape, i), (Shape::Plane, 1) | (Shape::Quad, 2));
                let half = if flat { 0.0 } else { 0.5 };
                assert!((min[i] + half).abs() < 1e-4, "{shape:?}: {min:?}");
                assert!((max[i] - half).abs() < 1e-4, "{shape:?}: {max:?}");
            }
        }
    }
}
