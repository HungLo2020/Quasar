//! The built-in part `objects`: meshes, models and text.
use super::bounced::{self, Sorted};
use super::glass::{Behind, Glass};
use super::material::{self, Materials, as_light, average_light, tint_of};
use super::pictures::{Image, Pictures, Problems};
use super::rest::Still;
use super::{
    LookFrame, MeshItem, SceneModel, SeeThrough, StandardFrame, StandardPart, Step, StepContext,
};
use quasar_assets::AssetFiles;
use quasar_components::MaterialFile;
use quasar_components::render::Shape;
use quasar_ecs::prelude::Entity;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::{
    BlendMode, BounceThing, LitMaterial, MAX_INSTANCES, MAX_SHADOW_MAPS, Material,
    MaterialConversion, Mesh as GpuMesh, MeshData, MeshFacePolicy, Moved, MovedShape, PassOptions,
    PictureScale, ShadingModel, ShadowCaster, SkinnedCrowd, SkinningPass, SubmissionConfig,
    SurfaceDraw3D, SurfaceMaterial, SurfaceRenderState3D, UploadedModel, pick_level,
};
use quasar_systems::models::{self, Models, PoseChanges};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::Discriminant;
use std::sync::Arc;
use std::time::Instant;
use vulkanic_gal::CommandEncoder;

/// Text is rasterized at this many pixels per line.
const TEXT_PX: f32 = 64.0;
/// Most texts, and shapes with their own tiling, that are kept in case they
/// are drawn again.
const KEPT: usize = 512;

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
        let [x, baseline] = glyph.pixel().map(i64::from);
        let gx = x + r.left as i64 + 1;
        let gy = baseline - r.top as i64 + 1;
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

/// A built-in shape and how often its picture repeats.
pub(super) type ShapeKey = (Discriminant<Shape>, [u32; 2]);

pub(super) fn shape_key(shape: &Shape, tiles: [f32; 2]) -> ShapeKey {
    (std::mem::discriminant(shape), tiles.map(f32::to_bits))
}

pub(super) fn is_flat(shape: &Shape) -> bool {
    matches!(shape, Shape::Plane | Shape::Quad)
}

/// Makes room in a cache that is full: only what is `used` stays.
fn make_room<K: Eq + std::hash::Hash, V>(cache: &mut HashMap<K, V>, used: impl Fn(&K) -> bool) {
    if cache.len() > KEPT {
        cache.retain(|k, _| used(k));
    }
}

fn shape_data(shape: &Shape) -> Option<MeshData> {
    Some(match shape {
        Shape::Cube => MeshData::cuboid([0.5; 3]),
        Shape::Sphere => MeshData::sphere(0.5, 16, 24),
        Shape::Cylinder => MeshData::cylinder(0.5, 0.5, 24),
        Shape::Plane => MeshData::plane(0.5, 0.5, 1),
        Shape::Quad => MeshData::plane(0.5, 0.5, 1)
            .transformed(Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        Shape::Model(_) => return None,
    })
}

/// One thing to draw this frame.
pub(super) struct Placed {
    pub mesh: GpuMesh,
    pub model: Mat4,
    pub material: SurfaceMaterial,
    pub casts_shadow: bool,
    /// Another number for each pose.
    pub pose: u64,
    /// A ball or the like that nobody sees from inside.
    pub closed: bool,
    /// Where it was in the last frame, if somewhere else or in another pose.
    pub before: Option<Before>,
}

/// Something see-through.
struct Veil {
    layer: i32,
    /// What its distance is measured to.
    middle: Vec3,
    thing: Placed,
    /// The sides of it that are drawn, if not only those in front.
    sides: MeshFacePolicy,
}

/// Where something was in the last frame, and in which pose.
pub(super) struct Before {
    model: Mat4,
    posed: Option<GpuMesh>,
}

impl Placed {
    /// Whether `at` is inside of it, and it is closed.
    fn encloses(&self, at: Vec3) -> bool {
        let inside = self.model.inverse().transform_point3(at);
        self.closed && inside.abs().cmplt(Vec3::splat(0.5)).all()
    }

    /// Whether it shows what is behind it, bent or blurred.
    pub fn is_glass(&self) -> bool {
        let lit = &self.material.lit;
        lit.shading == ShadingModel::Realistic && lit.transmission > 0.0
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
    surface: SurfaceRenderState3D,
    solid: Vec<Placed>,
    /// What was solid in the last frame, by entity and part, if frames are
    /// added up.
    pub(super) last: HashMap<(Entity, usize), (GpuMesh, Mat4)>,
    see_through: Vec<Veil>,
    /// What rests, on the graphics card.
    pub(super) still: Still,
    glass: Glass,
    shapes: HashMap<ShapeKey, GpuMesh>,
    /// The shapes that light bounces off, and what it does now.
    sorted_shapes: HashMap<Discriminant<Shape>, Sorted>,
    bounces: Vec<BounceThing>,
    /// Text: a double-sided quad.
    card: GpuMesh,
    white: Image,
    pictures: Pictures,
    materials: Materials,
    /// Whether models have the materials of a scene with `Lighting3d`.
    pub(super) realistic: bool,
    library: Models,
    /// The models drawn so far.
    models: HashMap<String, Known>,
    /// Which simpler version of a part was drawn in the last frame, and which
    /// of the models that a model file names, if it was not the first.
    levels: HashMap<(Entity, usize), usize>,
    far: HashMap<Entity, usize>,
    skinning: Option<SkinningPass>,
    /// Nothing for one without any letters to see.
    texts: HashMap<String, Result<Option<Image>, String>>,
    fonts: Option<(quasar_text::TextEngine, quasar_text::GlyphRasterizer)>,
    /// Those with models and text.
    own_problems: Problems,
    /// These, and those with materials and pictures.
    problems: Vec<String>,
}

/// Says that the model at `path` has no clip called `clip`.
fn no_clip(path: &str, clip: &str, model: &SceneModel) -> String {
    let names: Vec<_> = model.clips().map(|(n, _)| format!("{n:?}")).collect();
    if names.is_empty() {
        return format!("{path} has no animation called {clip:?}: it has no animations");
    }
    format!(
        "{path} has no animation called {clip:?}; it has {}",
        names.join(", ")
    )
}

/// What is known of a model file.
struct Known {
    model: Option<DrawnModel>,
    /// What is wrong with it.
    problem: Option<String>,
    /// When the library was last asked for it.
    asked: Instant,
}

/// A model on the GPU.
pub(super) struct DrawnModel {
    scene: Arc<SceneModel>,
    uploaded: UploadedModel,
    /// Skinned parts, by model instance: a posed copy for each entity.
    crowds: HashMap<usize, SkinnedCrowd>,
    /// What light bounces off, by primitive, once it is needed.
    sorted: HashMap<usize, Sorted>,
    /// The light that its pictures give back on average.
    lights: HashMap<usize, [f32; 3]>,
    /// The middle and the radius of the room it takes.
    room: (Vec3, f32),
    /// How much larger the bones make each skinned part, by model instance.
    skin_scales: HashMap<usize, f32>,
}

/// The longest axis of a matrix.
pub(super) fn scale_of(m: Mat4) -> f32 {
    let axes = [m.x_axis, m.y_axis, m.z_axis].map(|a| a.truncate().length());
    axes.into_iter().fold(0.0, f32::max)
}

impl DrawnModel {
    fn new(scene: Arc<SceneModel>, uploaded: UploadedModel) -> Self {
        let bounds = scene.skin_bounds().or_else(|| uploaded.bounds());
        let (min, max) = bounds.unwrap_or_default();
        let (min, max) = (Vec3::from(min), Vec3::from(max));
        let data = scene.data();
        let mut skin_scales = HashMap::new();
        if data.primitives.iter().any(|p| !p.levels.is_empty()) {
            let rest = scene.pose(None);
            for (i, instance) in data.instances.iter().enumerate() {
                if let Some(skin) = instance.skin.and_then(|s| data.skins.get(s)) {
                    let bones = skin.joint_matrices(&rest);
                    let scales = bones.iter().map(|b| scale_of(Mat4::from_cols_array_2d(b)));
                    skin_scales.insert(i, scales.fold(0.0, f32::max));
                }
            }
        }
        Self {
            room: ((min + max) / 2.0, (max - min).length() / 2.0),
            scene,
            uploaded,
            crowds: HashMap::new(),
            sorted: HashMap::new(),
            lights: HashMap::new(),
            skin_scales,
        }
    }

    /// The part `draw` as simple as nobody can tell. `level` was drawn in the
    /// last frame, and becomes the one that it is now.
    fn simplified(
        &self,
        part: &ModelDraw<'_>,
        picture: &PictureScale,
        most: f32,
        level: &mut usize,
    ) -> GpuMesh {
        let mesh = part.draw.mesh;
        let errors = self.uploaded.level_errors(part.primitive);
        if errors.is_empty() {
            *level = 0;
            return mesh.clone();
        }
        let bones = self
            .skin_scales
            .get(&part.instance)
            .filter(|_| part.skinned);
        let pixels = picture.pixels_of(mesh, &part.draw.model) * bones.unwrap_or(&1.0);
        *level = pick_level(errors, pixels, most, *level);
        match self.uploaded.level(part.primitive, *level) {
            Some(simple) if *level > 0 => mesh.with_triangles_of(simple),
            _ => mesh.clone(),
        }
    }

    pub fn scene(&self) -> &Arc<SceneModel> {
        &self.scene
    }

    /// How many parts are ready for light to bounce off.
    pub fn bounces(&self) -> usize {
        self.sorted.values().filter(|s| s.get().is_some()).count()
    }

    /// Whether it looks the same from everywhere, as long as it isn't
    /// animated.
    pub fn can_rest(&self) -> bool {
        self.scene.data().skins.is_empty() && self.scene.far().is_empty()
    }

    /// The simpler versions of `part`, `most` of them, and how far they are
    /// off.
    pub fn levels(&self, part: &ModelDraw<'_>, most: usize) -> Vec<(GpuMesh, f32)> {
        let errors = self.uploaded.level_errors(part.primitive);
        let levels = (1..).zip(errors).take(most);
        let level = |(i, error): (usize, &f32)| {
            let simple = self.uploaded.level(part.primitive, i)?;
            Some((part.draw.mesh.with_triangles_of(simple), *error))
        };
        levels.map_while(level).collect()
    }

    fn release(mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for crowd in self.crowds.values_mut() {
            crowd.release(gpu)?;
        }
        self.uploaded.release(gpu)
    }
}

/// One part of a model, for an entity.
pub(super) struct ModelDraw<'a> {
    pub draw: SurfaceDraw3D<'a>,
    instance: usize,
    primitive: usize,
    skinned: bool,
}

impl DrawnModel {
    /// Records the skinning for entities in the poses `poses`, which more
    /// than their clips may have `changed`. Makes `encoder`
    /// if it needs one.
    fn skin(
        &mut self,
        gpu: &Gpu,
        pass: &mut SkinningPass,
        poses: &[Vec<[[f32; 4]; 4]>],
        changed: &[bool],
        keep_before: bool,
        encoder: &mut Option<CommandEncoder>,
    ) -> GraphicsResult<()> {
        let data = self.scene.data();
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
                    crowd
                }
            };
            let crowd = self.crowds.entry(i).or_insert(crowd);
            for (slot, (pose, changed)) in poses.iter().zip(changed).enumerate() {
                // What moves bones itself can take them out of the room that
                // the clips need.
                let bounds = match changed {
                    true => self.scene.skin_bounds_in(pose),
                    false => self.scene.skin_bounds(),
                };
                if let Some((min, max)) = bounds {
                    crowd.set_local_bounds_of(slot, min, max)?;
                }
            }
            let palettes: Vec<Vec<Mat4>> = poses
                .iter()
                .map(|p| {
                    skin.joint_matrices(p)
                        .iter()
                        .map(Mat4::from_cols_array_2d)
                        .collect()
                })
                .collect();
            let palettes: Vec<&[Mat4]> = palettes.iter().map(Vec::as_slice).collect();
            if keep_before {
                crowd.keep_before(gpu);
            }
            let encoder = encoder.get_or_insert_with(|| gpu.encoder("skinned models"));
            pass.record_crowd(gpu, encoder, crowd, &palettes)?;
        }
        Ok(())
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
                    .or_insert_with(|| average_light(&image.sample()));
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
    pub fn draws(&self, slot: usize, root: Mat4, pose: &[[[f32; 4]; 4]]) -> Vec<ModelDraw<'_>> {
        let instances = &self.scene.data().instances;
        let draw = |(i, instance): (usize, &quasar_assets::model::ModelInstance)| {
            let primitive = instance.primitive;
            let whole = |draw, skinned| ModelDraw {
                draw,
                instance: i,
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
            let local = Mat4::from_cols_array_2d(&node.unwrap_or(instance.transform));
            let draw = self.uploaded.primitive_draw(primitive, root * local)?;
            Some(whole(draw, false))
        };
        instances.iter().enumerate().filter_map(draw).collect()
    }
}

impl Objects {
    /// Shares its model files with the game's world.
    pub fn new(gpu: &Gpu, files: AssetFiles, library: Models) -> GraphicsResult<Self> {
        let quad = MeshData::plane(0.5, 0.5, 1)
            .transformed(Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2));
        let mut card = GpuMesh::upload(gpu, &quad.vertices, &quad.indices)?;
        card.set_face_policy(MeshFacePolicy::DoubleSided);
        Ok(Self {
            materials: Materials::new(files.clone()),
            realistic: false,
            surface: surface(gpu)?,
            solid: Vec::new(),
            last: HashMap::new(),
            see_through: Vec::new(),
            still: Still::default(),
            glass: Glass::default(),
            shapes: HashMap::new(),
            sorted_shapes: HashMap::new(),
            bounces: Vec::new(),
            card,
            white: Image::new(gpu, "standard white", (1, 1), &[255; 4])?,
            pictures: Pictures::new(files),
            library,
            models: HashMap::new(),
            levels: HashMap::new(),
            far: HashMap::new(),
            skinning: None,
            texts: HashMap::new(),
            fonts: None,
            own_problems: Problems::default(),
            problems: Vec::new(),
        })
    }

    /// Forgets the models, whose materials depend on how the scene is lit.
    fn drop_models(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for (_, known) in self.models.drain() {
            if let Some(model) = known.model {
                model.release(gpu)?;
            }
        }
        Ok(())
    }

    fn ensure_shape(&mut self, gpu: &Gpu, shape: &Shape, tiles: [f32; 2]) -> GraphicsResult<()> {
        let key = shape_key(shape, tiles);
        if self.shapes.contains_key(&key) {
            return Ok(());
        }
        if let Some(mut data) = shape_data(shape) {
            for v in &mut data.vertices {
                v.uv = [v.uv[0] * tiles[0], v.uv[1] * tiles[1]];
            }
            let mut mesh = GpuMesh::upload(gpu, &data.vertices, &data.indices)?;
            if is_flat(shape) {
                mesh.set_face_policy(MeshFacePolicy::DoubleSided);
            }
            self.shapes.insert(key, mesh);
        }
        Ok(())
    }

    fn ensure_model(&mut self, gpu: &Gpu, path: &str) -> GraphicsResult<()> {
        if let Some(known) = self.models.get_mut(path)
            && known.asked.elapsed() < models::RETRY
        {
            return Ok(());
        }
        let found = self.library.get(path);
        if let Some(known) = self.models.get_mut(path) {
            known.asked = Instant::now();
            let is = |drawn: &DrawnModel| {
                let same = |m| Arc::ptr_eq(m, &drawn.scene);
                found.as_ref().is_ok_and(same)
            };
            if known.model.as_ref().is_some_and(is) {
                return Ok(());
            }
            if let Some(problem) = known.problem.take() {
                self.own_problems.retain(|p| p != problem);
            }
            if let Some(old) = known.model.take() {
                old.release(gpu)?;
            }
        }
        if let Ok(scene) = &found {
            for what in scene.data().left_out() {
                eprintln!("model: {path}: {what}");
            }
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
            Ok(DrawnModel::new(scene, uploaded))
        });
        let problem = match &model {
            Ok(model) => model.scene.missing(),
            Err(e) => Some(e.clone()),
        };
        let known = Known {
            model: model.ok(),
            problem: problem.map(|e| format!("{path}: {e}")),
            asked: Instant::now(),
        };
        self.models.insert(path.to_owned(), known);
        Ok(())
    }

    /// Gets ready what `m` is drawn with. Returns its look, if it isn't that of
    /// a mesh by itself, and the picture of its color.
    pub(super) fn need(
        &mut self,
        gpu: &Gpu,
        m: &MeshItem,
    ) -> GraphicsResult<(Option<MaterialFile>, String)> {
        let look = match &m.material {
            Some(material) => Some(self.materials.resolve(material)),
            None => self.realistic.then(MaterialFile::default),
        };
        let texture = match &look {
            Some(look) if m.mesh.texture.is_empty() => look.texture.clone(),
            _ => m.mesh.texture.clone(),
        };
        match &m.mesh.shape {
            Shape::Model(path) => {
                self.ensure_model(gpu, path)?;
                let known = self.models.get(path);
                if let Some(problem) = known.and_then(|k| k.problem.as_ref()) {
                    self.own_problems.keep(problem);
                }
            }
            shape => {
                let tiles = look.as_ref().map(|l| material::tiles(&l.material));
                self.ensure_shape(gpu, shape, tiles.unwrap_or([1.0; 2]))?;
            }
        }
        if let Some(look) = &look {
            (self.materials).load(gpu, &mut self.surface, &look.material, &texture);
        } else if !texture.is_empty() {
            self.pictures.need(gpu, &texture, true);
        }
        Ok((look, texture))
    }

    /// Gets ready what light bounces off: `shape`, or the model at `path`.
    pub(super) fn sort(&mut self, shape: &Shape, path: &str) {
        if matches!(shape, Shape::Model(_)) {
            let model = self.models.get_mut(path).and_then(|k| k.model.as_mut());
            if let Some(model) = model.filter(|m| m.sorted.is_empty()) {
                model.sort();
            }
            return;
        }
        let sorted = self.sorted_shapes.entry(std::mem::discriminant(shape));
        sorted.or_insert_with(|| {
            let data = shape_data(shape).unwrap_or_default();
            let corners = data.vertices.iter().map(|v| v.position).collect();
            Sorted::new(corners, data.indices)
        });
    }

    /// The picture of what has none.
    pub(super) fn white(&self) -> &vulkanic_gal::TextureView {
        &self.white.view
    }

    /// The model at `path` if it can be drawn.
    pub(super) fn model(&self, path: &str) -> Option<&DrawnModel> {
        self.models.get(path)?.model.as_ref()
    }

    /// What the part of a model with `material` is drawn with for `m`, which
    /// has the look `look`.
    pub(super) fn material_of_part(
        &self,
        m: &MeshItem,
        look: Option<&MaterialFile>,
        mut material: SurfaceMaterial,
    ) -> SurfaceMaterial {
        // A model keeps its materials.
        if m.mesh.unlit {
            material.lit.shading = ShadingModel::Unlit;
        }
        let more = look.map_or([1.0; 4], |l| l.color);
        let tint = tint_of(&m.mesh, more, self.realistic);
        for (c, k) in material.lit.base.tint.iter_mut().zip(tint) {
            *c *= k;
        }
        if let Some(own) = look.filter(|_| m.material.is_some()) {
            let [r, g, b, _] = material.lit.base.tint;
            (self.materials).apply(&mut material, &own.material, [r, g, b], self.realistic);
        }
        material.receives_shadows = m.mesh.shadows;
        material
    }

    /// What light does that hits `part` with `material`.
    pub(super) fn bounce_of_part(
        &self,
        m: &MeshItem,
        look: Option<&MaterialFile>,
        model: &DrawnModel,
        part: &ModelDraw<'_>,
        material: &SurfaceMaterial,
    ) -> Option<BounceThing> {
        let sorted = model
            .sorted
            .get(&part.primitive)
            .filter(|_| !part.skinned)?;
        let [color, mut glow] = model.light(part.primitive);
        let own = look.filter(|_| m.material.is_some());
        if let Some(own) = own.filter(|o| !o.material.glow_map.is_empty()) {
            glow = self.materials.light(&own.material.glow_map);
        }
        let two = part.draw.mesh.face_policy() != MeshFacePolicy::SingleSided;
        let place = part.draw.model;
        bounce(sorted, place, material, [color, glow], two, m.mesh.shadows)
    }

    /// The shape of `m` and what it is drawn with. `image` is the picture of
    /// its color.
    pub(super) fn shape_of(
        &self,
        m: &MeshItem,
        look: Option<&MaterialFile>,
        image: &str,
    ) -> Option<(GpuMesh, SurfaceMaterial)> {
        let tiles = look.map_or([1.0; 2], |l| material::tiles(&l.material));
        let mesh = self.shapes.get(&shape_key(&m.mesh.shape, tiles))?.clone();
        let more = look.map_or([1.0; 4], |l| l.color);
        let color: [f32; 4] = std::array::from_fn(|i| m.mesh.color[i] * more[i]);
        let picture = match look {
            Some(_) => self.materials.color(image),
            None => self.pictures.get(image, true).map(|i| &i.view),
        };
        let mut base = Material::textured(picture.unwrap_or(&self.white.view));
        base.transparent = color[3] < 1.0;
        base.depth_write = !base.transparent;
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
            (self.materials).apply(&mut material, &look.material, [r, g, b], self.realistic);
        }
        Some((mesh, material))
    }

    /// What light does that hits the shape of `m` with `material`.
    pub(super) fn bounce_of_shape(
        &self,
        m: &MeshItem,
        look: Option<&MaterialFile>,
        image: &str,
        material: &SurfaceMaterial,
    ) -> Option<BounceThing> {
        let shape = &m.mesh.shape;
        let sorted = self.sorted_shapes.get(&std::mem::discriminant(shape))?;
        let mut lit = material.clone();
        as_light(&mut lit.lit, lit.emissive_map.as_mut());
        let glow = look.map_or("", |l| &l.material.glow_map);
        let pictures = [image, glow].map(|p| self.materials.light(p));
        let two = is_flat(shape);
        bounce(sorted, m.world, &lit, pictures, two, m.mesh.shadows)
    }

    /// Which of the models at `path` and those that its file names is right for
    /// its size in the picture.
    fn path_for<'p>(
        &mut self,
        gpu: &Gpu,
        thing: &MeshItem,
        path: &'p str,
        picture: &PictureScale,
        before: &HashMap<Entity, usize>,
    ) -> GraphicsResult<Cow<'p, str>> {
        /// How much larger it may get before a finer one is drawn again.
        const SLACK: f32 = 1.1;
        fn drawn<'m>(models: &'m HashMap<String, Known>, path: &str) -> Option<&'m DrawnModel> {
            models.get(path)?.model.as_ref()
        }
        let first = drawn(&self.models, path).filter(|m| !m.scene.far().is_empty());
        let Some(first) = first else {
            return Ok(path.into());
        };
        let (scene, (middle, radius)) = (first.scene.clone(), first.room);
        let middle = thing.world.transform_point3(middle);
        let share = picture.share(middle, radius * scale_of(thing.world));
        let before = before.get(&thing.entity).copied().unwrap_or(0);
        let mut chosen = 0;
        for (i, far) in (1..).zip(scene.far()) {
            let below = if i <= before {
                far.below * SLACK
            } else {
                far.below
            };
            if share < below {
                chosen = i;
            }
        }
        // All of them, so that none is missing when it is needed.
        for far in scene.far() {
            self.ensure_model(gpu, &far.model)?;
            let known = self.models.get(&far.model);
            if let Some(problem) = known.and_then(|k| k.problem.as_ref()) {
                self.own_problems.keep(problem);
            }
        }
        // One that can't be read is left out.
        while chosen > 0 && drawn(&self.models, &scene.far()[chosen - 1].model).is_none() {
            chosen -= 1;
        }
        if chosen == 0 {
            return Ok(path.into());
        }
        self.far.insert(thing.entity, chosen);
        Ok(scene.far()[chosen - 1].model.clone().into())
    }

    fn ensure_text(&mut self, gpu: &Gpu, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(known) = self.texts.get(text) {
            if let Err(e) = known {
                self.own_problems.keep(e);
            }
            return;
        }
        if self.fonts.is_none() {
            match quasar_systems::ui::UiFont::default().engine() {
                Ok(engine) => self.fonts = Some((engine, quasar_text::GlyphRasterizer::new())),
                Err(e) => {
                    self.own_problems.add(format!("text font: {e}"));
                    self.texts.insert(text.to_owned(), Ok(None));
                    return;
                }
            }
        }
        let (engine, raster) = self.fonts.as_mut().expect("just made");
        let image = rasterize_text(engine, raster, text)
            .map(|(w, h, rgba)| Image::new(gpu, "text", (w, h), &rgba))
            .transpose()
            .map_err(|e| {
                let start: String = text.chars().take(40).collect();
                format!("the text {start:?} can't be drawn: {e}")
            });
        if let Err(e) = &image {
            self.own_problems.keep(e);
        }
        self.texts.insert(text.to_owned(), image);
    }
}

/// Another number for each pose.
fn pose_number(bones: &[[[f32; 4]; 4]]) -> u64 {
    let mut number = DefaultHasher::new();
    for bone in bones {
        bone.map(|c| c.map(f32::to_bits)).hash(&mut number);
    }
    number.finish()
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
        place: bounced::place(model),
        color: times([r, g, b], pictures[0]),
        glow: times(lit.emissive, pictures[1]),
        double_sided,
        shadows,
    })
}

/// `mesh` with the room that the shader of its material needs.
fn reaching(mesh: GpuMesh, material: &SurfaceMaterial) -> GpuMesh {
    let reach = material.shader.as_ref().map_or(0.0, |s| s.shader().reach());
    if reach > 0.0 {
        return mesh.reaching(reach);
    }
    mesh
}

/// The pass that draws a part's meshes.
pub(super) fn surface(gpu: &Gpu) -> GraphicsResult<SurfaceRenderState3D> {
    SurfaceRenderState3D::with_submission(
        gpu,
        super::MAX_LIGHTS,
        MAX_SHADOW_MAPS,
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
        self.glass.start();
        self.bounces.clear();
        self.own_problems.sweep();
        self.pictures.problems.sweep();
        self.materials.start();
        self.materials.cameras = ctx.camera_pictures().shown();
        self.pictures.cameras = self.materials.cameras.clone();
        self.surface.set_time(frame.time);
        let bounces = ctx.bounces();
        let adds_up = ctx.adds_up();
        let realistic = ctx.realistic().is_some();
        if realistic != self.realistic {
            self.drop_models(gpu)?;
            self.realistic = realistic;
        }
        self.keep_still(gpu, &frame.still, bounces, adds_up)?;
        let loose = self.still.loose.clone();
        let meshes: Vec<&MeshItem> = (loose.iter().map(|m| &**m)).chain(&frame.meshes).collect();
        // What has a material, or is lit as in the world, gets pictures that
        // repeat and stay calm in the distance.
        let mut looks = Vec::with_capacity(meshes.len());
        // The model of each, which may be another one far away.
        let mut paths: Vec<Cow<'_, str>> = Vec::with_capacity(meshes.len());
        let mut shapes = HashSet::new();
        let picture = PictureScale::new(ctx.view.steady, ctx.view.eye, ctx.target.height);
        let detail = ctx.snapshot.get::<LookFrame>().map(|f| f.detail);
        let detail = detail.unwrap_or_default().0;
        let far_before = std::mem::take(&mut self.far);
        for m in &meshes {
            paths.push("".into());
            let (look, texture) = self.need(gpu, m)?;
            match &m.mesh.shape {
                Shape::Model(path) => {
                    let path = self.path_for(gpu, m, path, &picture, &far_before)?;
                    *paths.last_mut().expect("just added") = path;
                }
                shape => {
                    let tiles = look.as_ref().map(|l| material::tiles(&l.material));
                    shapes.insert(shape_key(shape, tiles.unwrap_or([1.0; 2])));
                }
            }
            if bounces {
                self.sort(&m.mesh.shape, &paths[paths.len() - 1]);
            }
            looks.push((look, texture));
        }
        self.still.add_shapes(&mut shapes);
        make_room(&mut self.shapes, |key| shapes.contains(key));
        for t in &frame.texts {
            self.ensure_text(gpu, &t.text.text);
        }
        if self.texts.len() > KEPT {
            let used: HashSet<&str> = frame.texts.iter().map(|t| t.text.text.as_str()).collect();
            make_room(&mut self.texts, |text| used.contains(text.as_str()));
        }
        // Poses: each entity gets a slot among those with the same model.
        let mut poses: HashMap<&str, Vec<Vec<[[f32; 4]; 4]>>> = HashMap::new();
        let mut changed: HashMap<&str, Vec<bool>> = HashMap::new();
        let mut slots = Vec::with_capacity(meshes.len());
        for (m, path) in meshes.iter().zip(&paths) {
            let path: &str = path;
            let Some(model) = self.models.get(path).and_then(|k| k.model.as_ref()) else {
                slots.push(0);
                continue;
            };
            let Shape::Model(near) = &m.mesh.shape else {
                slots.push(0);
                continue;
            };
            // What moves bones means those of the first model.
            let is_far = near != path;
            let none = PoseChanges::default();
            let near = self.models.get(near).and_then(|k| k.model.as_ref());
            let fits = !is_far || near.is_some_and(|n| n.scene.has_same_bones(&model.scene));
            let changes = if fits { &m.changes } else { &none };
            if let Some(a) = &m.animation
                && !(is_far && model.scene.clips().next().is_none())
                && a.clips().all(|c| model.scene.duration(c.clip).is_none())
            {
                self.own_problems
                    .keep(&no_clip(path, a.main_clip(), &model.scene));
            }
            let of_model = poses.entry(path).or_default();
            slots.push(of_model.len());
            changed
                .entry(path)
                .or_default()
                .push(!changes.steps.is_empty());
            of_model.push(if model.scene.is_posable() {
                model.scene.changed_pose(m.animation.as_ref(), changes)
            } else {
                Vec::new()
            });
        }
        let mut encoder = None;
        for (path, poses) in &poses {
            let Some(model) = self.models.get_mut(*path).and_then(|k| k.model.as_mut()) else {
                continue;
            };
            if model.scene.data().skins.is_empty() {
                continue;
            }
            if self.skinning.is_none() {
                self.skinning = Some(SkinningPass::new(gpu)?);
            }
            let pass = self.skinning.as_mut().expect("just made");
            model.skin(gpu, pass, poses, &changed[path], adds_up, &mut encoder)?;
        }
        if let (Some(mut encoder), Some(pass)) = (encoder, &mut self.skinning) {
            pass.finish(&mut encoder);
            ctx.submit(encoder.finish());
        }

        let mut placed: Vec<(i32, Placed)> = Vec::new();
        let last = std::mem::take(&mut self.last);
        let levels = std::mem::take(&mut self.levels);
        let things = meshes.iter().zip(&paths).zip(&slots).zip(&looks);
        for (((m, path), slot), (look, image)) in things {
            let look = look.as_ref();
            match &m.mesh.shape {
                Shape::Model(_) => {
                    let path: &str = path;
                    let Some(model) = self.models.get(path).and_then(|k| k.model.as_ref()) else {
                        continue;
                    };
                    let pose = &poses[path][*slot];
                    let number = pose_number(pose);
                    for (i, part) in model.draws(*slot, m.world, pose).into_iter().enumerate() {
                        let mut level = levels.get(&(m.entity, i)).copied().unwrap_or(0);
                        let mut mesh = model.simplified(&part, &picture, detail, &mut level);
                        if level > 0 {
                            self.levels.insert((m.entity, i), level);
                        }
                        let material = part.draw.material.clone();
                        let material = self.material_of_part(m, look, material);
                        if bounces {
                            let light = self.bounce_of_part(m, look, model, &part, &material);
                            self.bounces.extend(light);
                        }
                        let d = part.draw;
                        let before = adds_up.then(|| {
                            let was = last.get(&(m.entity, i))?;
                            let posed = model.crowds.values().find_map(|c| c.before(&was.0));
                            before(was, &mesh, d.model, posed)
                        });
                        if adds_up {
                            let now = (mesh.clone(), d.model);
                            self.last.insert((m.entity, i), now);
                        }
                        mesh = reaching(mesh, &material);
                        if material.lit.base.transparent && !realistic {
                            // Its material may have been solid before.
                            mesh.set_opaque_alpha(false);
                        }
                        placed.push((
                            m.mesh.layer,
                            Placed {
                                before: before.flatten(),
                                mesh,
                                model: d.model,
                                material,
                                casts_shadow: m.mesh.shadows,
                                pose: if part.skinned { number } else { 0 },
                                closed: false,
                            },
                        ));
                    }
                }
                shape => {
                    let Some((mesh, material)) = self.shape_of(m, look, image) else {
                        continue;
                    };
                    if bounces {
                        let light = self.bounce_of_shape(m, look, image, &material);
                        self.bounces.extend(light);
                    }
                    let was = last.get(&(m.entity, 0));
                    let was = was.and_then(|was| before(was, &mesh, m.world, None));
                    if adds_up {
                        self.last.insert((m.entity, 0), (mesh.clone(), m.world));
                    }
                    placed.push((
                        m.mesh.layer,
                        Placed {
                            before: was,
                            mesh: reaching(mesh, &material),
                            model: m.world,
                            material,
                            casts_shadow: m.mesh.shadows && !m.mesh.unlit,
                            pose: 0,
                            closed: !is_flat(shape),
                        },
                    ));
                }
            }
        }
        for (layer, p) in placed {
            if p.material.lit.base.transparent {
                let (min, max) = p.mesh.local_bounds();
                let middle = (Vec3::from(min) + Vec3::from(max)) / 2.0;
                self.see_through.push(Veil {
                    layer,
                    middle: p.model.transform_point3(middle),
                    sides: p.mesh.face_policy(),
                    thing: p,
                });
            } else {
                self.solid.push(p);
            }
        }

        // Text: cards that let what is behind them through.
        let card = |world: Mat4, local: Mat4, tint, image: &_, layer| {
            let placed = Placed {
                before: None,
                mesh: self.card.clone(),
                model: (world * local),
                material: unlit(Material {
                    tint,
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(image)
                }),
                casts_shadow: false,
                pose: 0,
                closed: false,
            };
            Veil {
                layer,
                middle: world.w_axis.truncate(),
                sides: placed.mesh.face_policy(),
                thing: placed,
            }
        };
        for t in &frame.texts {
            let Some(Ok(Some(image))) = self.texts.get(&t.text.text) else {
                continue;
            };
            let h = t.text.size.max(0.001);
            let w = h * image.size.0 as f32 / image.size.1.max(1) as f32;
            // Anchored at its left end, centred vertically.
            let local = Mat4::from_translation(Vec3::new(w / 2.0, 0.0, 0.0))
                * Mat4::from_scale(Vec3::new(w, h, 1.0));
            self.see_through
                .push(card(t.world, local, t.text.color, &image.view, i32::MAX));
        }
        if self.glass.is_done() {
            self.surface.set_behind(None);
        }
        Ok(())
    }

    /// Gets what is see-through ready for a camera.
    fn look(&mut self, ctx: &StepContext<'_>) {
        for Veil { thing, sides, .. } in &mut self.see_through {
            // The far side would shine through the near one.
            let outside = thing.closed && !thing.encloses(ctx.view.eye);
            let sides = match outside {
                true => MeshFacePolicy::SingleSided,
                false => *sides,
            };
            thing.mesh.set_face_policy(sides);
        }
        if !ctx.is_picture() {
            self.glass.look();
            for veil in &self.see_through {
                self.glass.expect(&veil.thing, &ctx.view.view_projection);
            }
        }
    }
}

/// Where a thing was that `was` there in the last frame, unless it is still
/// the same. `posed` is its last pose if it has bones.
fn before(
    was: &(GpuMesh, Mat4),
    mesh: &GpuMesh,
    model: Mat4,
    posed: Option<GpuMesh>,
) -> Option<Before> {
    let same = posed.is_some() || was.0.has_same_vertices(mesh);
    (same && (posed.is_some() || was.1 != model)).then_some(Before {
        model: was.1,
        posed,
    })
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
        fog.sunward = None;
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
    ctx.count_triangles(stats.triangles as u64);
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
                let all = || {
                    let own = self.own_problems.iter();
                    own.chain(&*self.materials.problems)
                        .chain(&*self.pictures.problems)
                };
                if !all().eq(&self.problems) {
                    self.problems = all().cloned().collect();
                }
                Ok(())
            }
            Step::View => {
                self.look(ctx);
                Ok(())
            }
            Step::Shadows => self.still.shadows(ctx),
            Step::Solid | Step::Reflections => {
                // What a probe stands in would hide the room from it.
                let hides = |p: &&Placed| step == Step::Reflections && p.encloses(ctx.view.eye);
                let shown = self.solid.iter().filter(|p| !hides(p));
                let draws: Vec<_> = shown.map(Placed::draw).collect();
                draw(&mut self.surface, &draws, ctx)?;
                self.still.draw(&mut self.surface, step, ctx)
            }
            _ => Ok(()),
        }
    }

    fn is_loading(&self) -> bool {
        let models = self.models.values().filter_map(|k| k.model.as_ref());
        models
            .flat_map(|m| m.sorted.values())
            .any(|s| s.get().is_none())
    }

    fn bounces(&self) -> Vec<BounceThing> {
        self.still.bounces().chain(&self.bounces).cloned().collect()
    }

    fn casts_shadows(&self) -> bool {
        self.still.casts_shadows()
    }

    fn shadow_stamp(&self, view_projection: Mat4, _: &super::SceneView) -> Option<u64> {
        Some(self.still.stamp(view_projection))
    }

    fn shadow_casters(&self) -> Vec<ShadowCaster<'_>> {
        let casters = self.solid.iter().filter(|p| p.casts_shadow);
        let casters = casters.map(|p| ShadowCaster {
            revision: p.pose,
            ..p.draw().shadow_caster()
        });
        casters.collect()
    }

    fn moved(&self) -> Vec<Moved<'_>> {
        let moved = self.solid.iter().filter_map(|p| {
            let before = p.before.as_ref()?;
            Some(Moved {
                shape: MovedShape::Mesh {
                    mesh: &p.mesh,
                    posed: before.posed.as_ref(),
                },
                model: p.model,
                before: before.model,
            })
        });
        moved.collect()
    }

    fn see_through(&self, view: &super::SceneView) -> Vec<SeeThrough> {
        let at = |veil: &Veil| SeeThrough {
            layer: veil.layer,
            distance: view.distance(veil.middle),
        };
        self.see_through.iter().map(at).collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let things: Vec<&Placed> = items.iter().map(|i| &self.see_through[*i].thing).collect();
        if ctx.is_picture() {
            // The copies of what is behind glass are the frame's.
            self.surface.set_behind(None);
            let draws: Vec<_> = things.iter().map(|p| p.draw()).collect();
            return draw(&mut self.surface, &draws, ctx);
        }
        let parts = self.glass.split(&things, &ctx.view.view_projection);
        for (part, behind) in parts {
            if behind == Behind::Copy {
                self.glass.copy(ctx)?;
            }
            let picture = self.glass.picture().filter(|_| behind != Behind::Blend);
            self.surface.set_behind(picture);
            let draws: Vec<_> = things[part].iter().map(|p| p.draw()).collect();
            draw(&mut self.surface, &draws, ctx)?;
        }
        Ok(())
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.solid.clear();
        self.last.clear();
        self.see_through.clear();
        self.still = Still::default();
        self.glass = Glass::default();
        self.bounces.clear();
        for (_, mut mesh) in self.shapes.drain() {
            mesh.release(gpu)?;
        }
        self.card.release(gpu)?;
        self.drop_models(gpu)?;
        self.materials.clear();
        self.pictures.clear();
        self.texts.clear();
        self.surface.release(gpu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_cache_keeps_what_is_drawn_now() {
        let mut cache: HashMap<usize, ()> = (0..KEPT).map(|i| (i, ())).collect();
        make_room(&mut cache, |i| *i < 3);
        assert_eq!(cache.len(), KEPT);
        cache.insert(KEPT, ());
        make_room(&mut cache, |i| *i < 3 || *i == KEPT);
        assert_eq!(cache.len(), 4);
        assert!(cache.contains_key(&KEPT));
    }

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
