//! The standard renderer (feature `standard`): draws the built-in
//! components of `quasar-components` ([`Camera`], [`Mesh`], [`Sprite`],
//! [`Light`], [`Text`] and the UI) with no game code, and moves
//! [`Animation`]s on.
//!
//! [`StandardRenderPlugin`] adds an `Extract` system that copies them into
//! a [`StandardFrame`] each frame, and a [`RenderSetup`] whose composer
//! holds [`StandardFeature`]. The game window ([`crate::runtime`] with
//! feature `window`), offscreen screenshots and the editor's viewport all
//! compose through that setup, so the editor shows what the game draws.
//! Games add their own features to the same composer with
//! [`StandardRenderPlugin::with_features`].
//!
//! Lit meshes and glTF models go through `quasar-render-3d`'s forward
//! surface pipeline (directional, point and spot lights, with shadows); unlit meshes,
//! sprites and text are drawn after them, transparent ones back to front.
//! Images and models are read from [`AssetRoot`] the first time they are
//! drawn and kept until the feature is released.
use crate::runtime::{Extracted, RenderGraphPlugin, RenderSetup};
use crate::{CameraOverride, Composer, FeatureContext, FeatureOutput, FeatureStats, RenderFeature};
use quasar_components::render::{
    Animation, AnimationState, Camera, Light, LightKind, Mesh, Projection, Shape, Sprite, Text,
};
use quasar_components::{DrawnTransforms, GlobalTransform, MotionSystems, SmoothMotion};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4 as GMat4, Vec3};
use quasar_render_3d::{
    Attenuation, BlendMode, ColorSpace, LightCookie, Lighting, LitCamera3D, LitMaterial,
    MAX_INSTANCES, Mat4, Material, Mesh as GpuMesh, MeshData, MeshFacePolicy, PassOptions,
    ShadingModel, SkinnedCrowd, SkinningPass, SubmissionConfig, SurfaceDraw3D,
    SurfaceRenderState3D, UploadedModel,
};
use quasar_runtime::{App, Extract, Frame, Plugin, WindowSize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use vulkanic_gal::CommandBuffer;

mod models;
mod particles;
mod shadows;
mod tilemap;
mod ui;

pub use models::{Models, SceneModel};
pub use particles::{ParticleFrame, ParticleItem, extract_particles};
pub use tilemap::{TileMapFrame, TileMapItem, extract_tile_maps};
pub use ui::{UI_ORDER, UiFeature, extract_ui};

pub use quasar_components::AssetRoot;

/// The chosen game camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraItem {
    pub camera: Camera,
    /// World transform (column-major).
    pub world: [[f32; 4]; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeshItem {
    pub mesh: Mesh,
    pub world: [[f32; 4]; 4],
    /// Where its animation is, for a model with an [`Animation`].
    pub animation: Option<AnimationState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpriteItem {
    pub sprite: Sprite,
    pub world: [[f32; 4]; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightItem {
    pub light: Light,
    pub position: [f32; 3],
    /// The direction light travels (the transform's -Z).
    pub direction: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextItem {
    pub text: Text,
    pub world: [[f32; 4]; 4],
}

/// What the standard renderer draws this frame (in the extracted
/// snapshot), in a stable order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StandardFrame {
    pub camera: Option<CameraItem>,
    pub meshes: Vec<MeshItem>,
    pub sprites: Vec<SpriteItem>,
    pub lights: Vec<LightItem>,
    pub texts: Vec<TextItem>,
}

fn cols(g: &GlobalTransform) -> [[f32; 4]; 4] {
    GMat4::from(g.0).to_cols_array_2d()
}

fn order(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> std::cmp::Ordering {
    a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
}

/// `Extract`: copies the built-in components into a [`StandardFrame`].
#[allow(clippy::type_complexity)]
pub fn extract_standard(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    cameras: Query<(Entity, &Camera, &GlobalTransform)>,
    meshes: Query<(
        Entity,
        &Mesh,
        &GlobalTransform,
        Option<(&Animation, &AnimationState)>,
    )>,
    sprites: Query<(Entity, &Sprite, &GlobalTransform)>,
    lights: Query<(Entity, &Light, &GlobalTransform)>,
    texts: Query<(Entity, &Text, &GlobalTransform)>,
) {
    // Between the last two ticks, for smooth movement.
    let at = |e: Entity, g: &GlobalTransform| match &drawn {
        Some(d) => d.get(e, g),
        None => *g,
    };
    let mut frame = StandardFrame {
        camera: cameras
            .iter()
            .filter(|(_, c, _)| c.active)
            .map(|(e, c, g)| CameraItem {
                camera: *c,
                world: cols(&at(e, g)),
            })
            .min_by(|a, b| {
                a.camera
                    .order
                    .cmp(&b.camera.order)
                    .then_with(|| order(&a.world, &b.world))
            }),
        meshes: meshes
            .iter()
            .map(|(e, m, g, animation)| MeshItem {
                mesh: m.clone(),
                world: cols(&at(e, g)),
                animation: animation.map(|(a, state)| {
                    if state.duration > 0.0 {
                        state.clone()
                    } else {
                        // Not started (an editor's scene): its first pose.
                        AnimationState::at(a.clip.clone(), 0.0)
                    }
                }),
            })
            .collect(),
        sprites: sprites
            .iter()
            .map(|(e, s, g)| SpriteItem {
                sprite: s.clone(),
                world: cols(&at(e, g)),
            })
            .collect(),
        lights: lights
            .iter()
            .map(|(e, l, g)| {
                let g = at(e, g);
                LightItem {
                    light: *l,
                    position: g.translation().to_array(),
                    direction: g
                        .0
                        .transform_vector3(Vec3::NEG_Z)
                        .normalize_or(Vec3::NEG_Y)
                        .to_array(),
                }
            })
            .collect(),
        texts: texts
            .iter()
            .map(|(e, t, g)| TextItem {
                text: t.clone(),
                world: cols(&at(e, g)),
            })
            .collect(),
    };
    // Query order is archetype order; draw in a stable order.
    frame.meshes.sort_by(|a, b| order(&a.world, &b.world));
    frame.sprites.sort_by(|a, b| order(&a.world, &b.world));
    frame.texts.sort_by(|a, b| order(&a.world, &b.world));
    frame.lights.sort_by(|a, b| {
        a.position
            .partial_cmp(&b.position)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.insert(frame);
}

/// Draws `app`'s game as it is now, as RGBA pixels, without a window: for
/// tests, tools and `--screenshot` options.
pub fn screenshot(app: &mut App, size: (u32, u32)) -> Result<Vec<u8>, String> {
    let text = |e: quasar_frame::GraphicsError| e.to_string();
    let world = app.world_mut();
    let setup = world.get_resource::<RenderSetup>().cloned();
    let setup = setup.ok_or("the game has no renderer")?;
    let gpu = Gpu::headless().map_err(text)?;
    let mut composer = setup.build(&gpu).map_err(text)?;
    let target = quasar_frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(text)?;
    // As it is, not on its way there; and the UI for this size.
    let smooth = world.remove_resource::<SmoothMotion>();
    let window = world.remove_resource::<WindowSize>();
    world.insert_resource(SmoothMotion(false));
    world.insert_resource(WindowSize {
        width: size.0,
        height: size.1,
        scale_factor: 1.0,
    });
    quasar_components::propagate_transforms(world);
    world.insert_resource(Extracted::default());
    world.run_schedule(Extract);
    let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
    world.remove_resource::<WindowSize>();
    if let Some(window) = window {
        world.insert_resource(window);
    }
    world.insert_resource(smooth.unwrap_or_default());
    let report = composer.render_offscreen(&gpu, &target, &snapshot.view());
    let report = report.map_err(text)?;
    composer.release(&gpu).map_err(text)?;
    target.release(&gpu).map_err(text)?;
    gpu.wait().map_err(text)?;
    Ok(report.rgba)
}

type FeatureFactory = Arc<dyn Fn(&Gpu, &mut Composer) -> GraphicsResult<()> + Send + Sync>;

/// Draws the built-in components: registers them (through
/// `ComponentsPlugin`), extracts them every frame and inserts a
/// [`RenderSetup`] with [`StandardFeature`] at order 0.
#[derive(Clone, Default)]
pub struct StandardRenderPlugin {
    extra: Option<FeatureFactory>,
}

impl StandardRenderPlugin {
    /// Also adds the game's own features to the composer (draw after the
    /// standard feature with an order above 0).
    pub fn with_features(
        add: impl Fn(&Gpu, &mut Composer) -> GraphicsResult<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            extra: Some(Arc::new(add)),
        }
    }
}

impl Plugin for StandardRenderPlugin {
    fn build(&self, app: &mut App) {
        if !app
            .world()
            .contains_resource::<quasar_reflect::TypeRegistry>()
            || !app
                .world()
                .contains_resource::<quasar_components::Sections>()
        {
            app.add_plugins(quasar_components::ComponentsPlugin::default());
        }
        let extra = self.extra.clone();
        app.add_plugins((RenderGraphPlugin, quasar_systems::ui::UiPlugin))
            .init_resource::<AssetRoot>()
            .add_systems(
                Extract,
                (
                    extract_standard.after(MotionSystems),
                    extract_tile_maps
                        .after(MotionSystems)
                        .after(quasar_systems::tilemap::TileMapSystems),
                    extract_particles.after(quasar_systems::particles::ParticleSystems),
                    extract_ui,
                ),
            );
        quasar_systems::tilemap::TileMapPlugin::ensure(app);
        quasar_systems::particles::ParticlePlugin::ensure(app);
        let root = app.world().resource::<AssetRoot>().0.clone();
        let models = Models::new(root.clone());
        app.insert_resource(models.clone())
            .add_systems(Frame, models::animate);
        app.insert_resource(RenderSetup::new(move |gpu| {
            let mut composer = Composer::new();
            composer.add(
                0,
                StandardFeature::with_models(gpu, root.clone(), models.clone())?,
            );
            composer.add(UI_ORDER, UiFeature::new(gpu, root.clone())?);
            if let Some(extra) = &extra {
                extra(gpu, &mut composer)?;
            }
            Ok(composer)
        }));
    }
}

/// The view and projection the frame is drawn with.
#[derive(Clone, Copy, Debug)]
struct View {
    view_projection: GMat4,
    eye: [f32; 3],
    clear: [f32; 4],
    ambient: [f32; 3],
    /// The camera's forward direction (for sorting transparent draws).
    forward: Vec3,
}

fn projection(p: Projection, aspect: f32) -> GMat4 {
    match p {
        Projection::Perspective { fov_y, near, far } => {
            let near = near.max(1e-4);
            Mat4::perspective(
                fov_y.clamp(1.0, 179.0).to_radians(),
                aspect.max(1e-4),
                near,
                far.max(near + 1e-3),
            )
        }
        Projection::Orthographic { height, near, far } => {
            let h = height.abs().max(1e-4) / 2.0;
            let w = h * aspect.max(1e-4);
            let near = near.max(0.0);
            Mat4::orthographic(-w, w, -h, h, near, far.max(near + 1e-3))
        }
    }
    .map_or(GMat4::IDENTITY, Mat4::to_glam)
}

fn view_of(
    snapshot: &crate::RenderSnapshot<'_>,
    frame: Option<&StandardFrame>,
    aspect: f32,
) -> View {
    let camera = frame.and_then(|f| f.camera);
    let camera = camera.map_or_else(Camera::default, |c| c.camera);
    let (clear, ambient) = (camera.clear_color, camera.ambient);
    if let Some(c) = CameraOverride::of(snapshot) {
        let inv = c.view.inverse();
        return View {
            view_projection: c.view_projection(),
            eye: c.eye.to_array(),
            clear,
            ambient,
            forward: inv.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
        };
    }
    if let Some(item) = frame.and_then(|f| f.camera) {
        let world = GMat4::from_cols_array_2d(&item.world);
        let view = world.inverse();
        return View {
            view_projection: projection(item.camera.projection, aspect) * view,
            eye: world.w_axis.truncate().to_array(),
            clear,
            ambient,
            forward: world
                .transform_vector3(Vec3::NEG_Z)
                .normalize_or(Vec3::NEG_Z),
        };
    }
    // No camera: look at the origin from above and in front.
    let eye = Vec3::new(6.0, 5.0, 8.0);
    let view = Mat4::look_at(eye.to_array(), [0.0; 3], [0.0, 1.0, 0.0])
        .map_or(GMat4::IDENTITY, Mat4::to_glam);
    View {
        view_projection: projection(Projection::default(), aspect) * view,
        eye: eye.to_array(),
        clear,
        ambient,
        forward: (-eye).normalize(),
    }
}

fn light_of(item: &LightItem) -> quasar_render_3d::Light {
    let l = item.light;
    let color = l.color.map(|c| c.max(0.0));
    let intensity = l.intensity.max(0.0);
    let range = l.range.max(0.01);
    match l.kind {
        LightKind::Directional => quasar_render_3d::Light::Directional {
            direction: item.direction,
            color,
            intensity,
        },
        LightKind::Point => quasar_render_3d::Light::Point {
            position: item.position,
            color,
            intensity,
            range,
            attenuation: Attenuation::Smooth,
        },
        LightKind::Spot => {
            let outer = (l.angle.clamp(1.0, 179.0) / 2.0).to_radians();
            quasar_render_3d::Light::Spot {
                position: item.position,
                direction: item.direction,
                color,
                intensity,
                range,
                inner_angle: outer * 0.8,
                outer_angle: outer,
                attenuation: Attenuation::Smooth,
                cookie: LightCookie::NONE,
            }
        }
    }
}

/// A texture the feature uploaded.
struct Image {
    _texture: vulkanic_gal::Texture,
    view: vulkanic_gal::TextureView,
    size: (u32, u32),
}

use crate::pipeline::read_png;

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

/// Draws a [`StandardFrame`] (see the [module docs](self)).
pub struct StandardFeature {
    root: PathBuf,
    lit: SurfaceRenderState3D,
    shadows: shadows::Shadows,
    /// Unlit meshes, sprites and text (a second pass).
    unlit: SurfaceRenderState3D,
    tiles: tilemap::TileMaps,
    particles: particles::ParticleMeshes,
    /// What a particle without a picture looks like.
    dot: Image,
    sharp: vulkanic_gal::Sampler,
    shapes: HashMap<String, GpuMesh>,
    /// Sprites and text: a double-sided quad.
    card: GpuMesh,
    white: Image,
    images: HashMap<String, Option<Image>>,
    library: Models,
    models: HashMap<String, Option<DrawnModel>>,
    skinning: Option<SkinningPass>,
    texts: HashMap<String, Option<Image>>,
    fonts: Option<(quasar_text::TextEngine, quasar_text::GlyphRasterizer)>,
    /// Files that did not load, and when: each is tried again every
    /// second, so a file added or fixed later shows up.
    failed: HashMap<String, Instant>,
    /// Problems loading assets, printed once each.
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

    /// The draws of the entity in slot `slot` of the last [`Self::skin`],
    /// posed as `pose`.
    fn draws(&self, slot: usize, root: Mat4, pose: &[[[f32; 4]; 4]]) -> Vec<SurfaceDraw3D<'_>> {
        let instances = &self.scene.data().instances;
        let draw = |(i, instance): (usize, &quasar_assets::model::ModelInstance)| {
            if let Some(crowd) = self.crowds.get(&i) {
                // The joints already place it in the model.
                let mut draw = self.uploaded.primitive_draw(instance.primitive, root)?;
                draw.mesh = crowd.instance(slot);
                return Some(draw);
            }
            let node = pose.get(instance.node).copied();
            let local = Mat4(node.unwrap_or(instance.transform));
            self.uploaded
                .primitive_draw(instance.primitive, root * local)
        };
        instances.iter().enumerate().filter_map(draw).collect()
    }
}

/// Most lights the lit pass takes.
const MAX_LIGHTS: usize = 32;

impl StandardFeature {
    pub fn new(gpu: &Gpu, root: PathBuf) -> GraphicsResult<Self> {
        let models = Models::new(root.clone());
        Self::with_models(gpu, root, models)
    }

    /// Shares its model files with the game's world.
    pub fn with_models(gpu: &Gpu, root: PathBuf, library: Models) -> GraphicsResult<Self> {
        let (texture, view) = quasar_frame::rgba8_texture(gpu, "standard white", 1, 1, &[255; 4])?;
        let (dot, dot_view) =
            quasar_frame::rgba8_texture(gpu, "standard dot", 64, 64, &particles::dot(64))?;
        let quad = MeshData::plane(0.5, 0.5, 1).transformed(Mat4::from_glam(
            GMat4::from_rotation_x(std::f32::consts::FRAC_PI_2),
        ));
        let mut card = GpuMesh::upload(gpu, &quad.vertices, &quad.indices)?;
        card.set_face_policy(MeshFacePolicy::DoubleSided);
        Ok(Self {
            root,
            lit: SurfaceRenderState3D::with_submission(
                gpu,
                MAX_LIGHTS,
                16,
                SubmissionConfig {
                    instancing: true,
                    frustum_culling: true,
                    max_instances: MAX_INSTANCES,
                },
            )?,
            shadows: shadows::Shadows::default(),
            unlit: SurfaceRenderState3D::new(gpu, 1, 0)?,
            tiles: tilemap::TileMaps::default(),
            particles: particles::ParticleMeshes::default(),
            dot: Image {
                _texture: dot,
                view: dot_view,
                size: (64, 64),
            },
            sharp: gpu.device.create_sampler(&vulkanic_gal::SamplerDescriptor {
                label: Some("sharp pixels"),
                ..Default::default()
            }),
            shapes: HashMap::new(),
            card,
            white: Image {
                _texture: texture,
                view,
                size: (1, 1),
            },
            images: HashMap::new(),
            library,
            models: HashMap::new(),
            skinning: None,
            texts: HashMap::new(),
            fonts: None,
            failed: HashMap::new(),
            problems: Vec::new(),
        })
    }

    fn problem(&mut self, message: String) {
        if !self.problems.contains(&message) {
            eprintln!("standard renderer: {message}");
            self.problems.push(message);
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
                    self.problems.retain(|p| !p.starts_with(&own));
                }
                Some(t)
            }
            Err(e) => {
                let message = own.clone() + &e;
                if !self.problems.contains(&message) {
                    self.problems.retain(|p| !p.starts_with(&own));
                    self.problem(message);
                }
                self.failed.insert(path.to_owned(), Instant::now());
                None
            }
        }
    }

    fn shape_key(shape: &Shape) -> String {
        format!("{shape:?}")
    }

    fn ensure_shape(&mut self, gpu: &Gpu, shape: &Shape) -> GraphicsResult<()> {
        let key = Self::shape_key(shape);
        if self.shapes.contains_key(&key) {
            return Ok(());
        }
        if let Some(data) = shape_data(shape) {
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
        let read = read_png(&file).map_err(|e| {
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
        let model = self.library.get(path).and_then(|scene| {
            let uploaded = UploadedModel::upload(
                gpu,
                scene.data(),
                quasar_render_3d::ModelUploadOptions {
                    material_conversion: quasar_render_3d::MaterialConversion::ClassicApproximation,
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
            uploaded
                .bind_samplers(gpu, &mut self.lit)
                .map_err(|e| e.to_string())?;
            Ok(DrawnModel {
                scene,
                uploaded,
                crowds: HashMap::new(),
            })
        });
        let model = self.loaded(path, model);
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

impl RenderFeature for StandardFeature {
    fn name(&self) -> &str {
        "standard"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let gpu = ctx.gpu;
        let empty = StandardFrame::default();
        let frame = ctx.snapshot.get::<StandardFrame>();
        let aspect = ctx.target.width as f32 / ctx.target.height.max(1) as f32;
        let view = view_of(ctx.snapshot, frame, aspect);
        let frame = frame.unwrap_or(&empty);
        // Load what this frame needs.
        for m in &frame.meshes {
            match &m.mesh.shape {
                Shape::Model(path) => self.ensure_model(gpu, path),
                shape => self.ensure_shape(gpu, shape)?,
            }
            if !m.mesh.texture.is_empty() {
                self.ensure_image(gpu, &m.mesh.texture);
            }
        }
        for s in &frame.sprites {
            self.ensure_image(gpu, &s.sprite.image);
        }
        for t in &frame.texts {
            self.ensure_text(gpu, &t.text.text);
        }
        if let Some(maps) = ctx.snapshot.get::<TileMapFrame>() {
            let to = view.view_projection;
            self.tiles.prepare(gpu, maps, &self.root, to, view.eye)?;
            for (picture, smooth) in self.tiles.pictures() {
                if !smooth {
                    self.unlit
                        .set_texture_sampler(gpu, picture, &self.sharp, false)?;
                }
            }
        }
        let effects = ctx.snapshot.get::<ParticleFrame>();
        self.particles
            .prepare(gpu, effects, view.view_projection, view.eye, view.forward)?;
        for item in effects.into_iter().flat_map(|e| &e.0) {
            self.ensure_image(gpu, &item.effect.image);
        }
        // Poses: each entity gets a slot among those with the same model.
        let mut commands = Vec::new();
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
        self.problems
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
            commands.extend(model.skin(gpu, pass, poses)?);
        }
        let texture = |path: &str| -> &vulkanic_gal::TextureView {
            self.images
                .get(path)
                .and_then(Option::as_ref)
                .map_or(&self.white.view, |i| &i.view)
        };
        // Lit meshes and models.
        let mut lit = Vec::new();
        let mut casters = Vec::new();
        for (m, slot) in frame.meshes.iter().zip(&slots) {
            // Unlit shapes are drawn below; a model keeps its materials.
            if m.mesh.unlit && !matches!(m.mesh.shape, Shape::Model(_)) {
                continue;
            }
            let world = Mat4(m.world);
            match &m.mesh.shape {
                Shape::Model(path) => {
                    if let Some(Some(model)) = self.models.get(path) {
                        let pose = &poses[path.as_str()][*slot];
                        for mut d in model.draws(*slot, world, pose) {
                            if m.mesh.unlit {
                                d.material.lit.shading = ShadingModel::Unlit;
                            }
                            let tint = &mut d.material.lit.base.tint;
                            for (c, k) in tint.iter_mut().zip(m.mesh.color) {
                                *c *= k;
                            }
                            d.material.receives_shadows = m.mesh.shadows;
                            if m.mesh.shadows && !d.material.lit.base.transparent {
                                casters.push(d.shadow_caster());
                            }
                            lit.push(d);
                        }
                    }
                }
                shape => {
                    let Some(mesh) = self.shapes.get(&Self::shape_key(shape)) else {
                        continue;
                    };
                    let mut material = LitMaterial::textured(texture(&m.mesh.texture));
                    material.base.tint = m.mesh.color.map(|c| c.max(0.0));
                    material.base.tint[3] = m.mesh.color[3].clamp(0.0, 1.0);
                    material.base.transparent = m.mesh.color[3] < 1.0;
                    material.emissive = m.mesh.emissive.map(|c| c.max(0.0));
                    let transparent = material.base.transparent;
                    let mut draw = SurfaceDraw3D {
                        mesh,
                        model: world,
                        material: material.into(),
                    };
                    draw.material.receives_shadows = m.mesh.shadows;
                    if m.mesh.shadows && !transparent {
                        casters.push(draw.shadow_caster());
                    }
                    lit.push(draw);
                }
            }
        }
        let default_light = [LightItem {
            light: Light::default(),
            position: [0.0; 3],
            direction: Vec3::new(-0.4, -0.9, -0.6).normalize().to_array(),
        }];
        // A scene without lights is still visible.
        let items = match frame.lights.as_slice() {
            [] => &default_light[..],
            lights => &lights[..lights.len().min(MAX_LIGHTS)],
        };
        let lights: Vec<quasar_render_3d::Light> = items.iter().map(light_of).collect();
        let camera = LitCamera3D {
            view_projection: Mat4::from_glam(view.view_projection),
            position: view.eye,
        };
        let mut stats = FeatureStats::default();
        let maps = if casters.is_empty() {
            Vec::new()
        } else {
            shadows::plan(items, &view)
        };
        let shadows = if maps.is_empty() {
            None
        } else {
            let prepared = self.shadows.prepare(gpu, &maps, &casters, |_| Ok(()))?;
            stats.draws += prepared.stats.draws as u64;
            stats.upload_bytes += prepared.stats.uniform_upload_bytes as u64;
            Some(prepared)
        };
        let prepared = self.lit.prepare(
            gpu,
            ctx.target,
            camera,
            Lighting {
                ambient: view.ambient,
                lights: &lights,
                output_color_space: ColorSpace::Linear,
            },
            &lit,
            shadows.as_ref().map(|s| s.binding()),
            PassOptions {
                clear_color: Some(view.clear),
                clear_depth: true,
            },
        )?;
        stats.draws += prepared.stats.draws as u64;
        stats.upload_bytes += prepared.stats.uniform_upload_bytes as u64;
        commands.extend(shadows.map(|s| s.commands));
        commands.push(prepared.commands);
        // Unlit meshes, sprites and text, transparent ones back to front.
        let depth = |world: &[[f32; 4]; 4]| {
            let p = Vec3::new(world[3][0], world[3][1], world[3][2]);
            (p - Vec3::from(view.eye)).dot(view.forward)
        };
        struct Unlit<'a> {
            mesh: &'a GpuMesh,
            model: Mat4,
            material: Material,
            blend: Option<BlendMode>,
            layer: i32,
            depth: f32,
        }
        let mut unlit: Vec<Unlit<'_>> = Vec::new();
        for m in frame.meshes.iter().filter(|m| m.mesh.unlit) {
            if let Some(mesh) = self.shapes.get(&Self::shape_key(&m.mesh.shape)) {
                unlit.push(Unlit {
                    mesh,
                    model: Mat4(m.world),
                    material: Material {
                        tint: m.mesh.color,
                        transparent: m.mesh.color[3] < 1.0,
                        ..Material::textured(texture(&m.mesh.texture))
                    },
                    blend: None,
                    layer: 0,
                    depth: depth(&m.world),
                });
            }
        }
        for s in &frame.sprites {
            let sp = &s.sprite;
            let scale = GMat4::from_scale(Vec3::new(
                sp.size[0] * if sp.flip_x { -1.0 } else { 1.0 },
                sp.size[1] * if sp.flip_y { -1.0 } else { 1.0 },
                1.0,
            ));
            unlit.push(Unlit {
                mesh: &self.card,
                model: Mat4::from_glam(GMat4::from_cols_array_2d(&s.world) * scale),
                material: Material {
                    tint: sp.tint,
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(texture(&sp.image))
                },
                blend: None,
                layer: sp.layer,
                depth: depth(&s.world),
            });
        }
        for t in self.tiles.draws(&self.white.view) {
            unlit.push(Unlit {
                mesh: t.mesh,
                depth: depth(&t.model.0),
                model: t.model,
                material: t.material,
                blend: None,
                layer: t.layer,
            });
        }
        for p in self.particles.draws() {
            let picture = if p.image.is_empty() {
                &self.dot.view
            } else {
                texture(p.image)
            };
            let mut place = [[0.0; 4]; 4];
            place[3][..3].copy_from_slice(&p.at);
            unlit.push(Unlit {
                mesh: p.mesh,
                model: Mat4::from_glam(GMat4::IDENTITY),
                material: Material {
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(picture)
                },
                blend: Some(p.blend),
                layer: p.layer,
                depth: depth(&place),
            });
        }
        for t in &frame.texts {
            let Some(Some(image)) = self.texts.get(&t.text.text) else {
                continue;
            };
            let h = t.text.size.max(0.001);
            let w = h * image.size.0 as f32 / image.size.1.max(1) as f32;
            // Anchored at its left end, centred vertically.
            let local = GMat4::from_translation(Vec3::new(w / 2.0, 0.0, 0.0))
                * GMat4::from_scale(Vec3::new(w, h, 1.0));
            unlit.push(Unlit {
                mesh: &self.card,
                model: Mat4::from_glam(GMat4::from_cols_array_2d(&t.world) * local),
                material: Material {
                    tint: t.text.color,
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(&image.view)
                },
                blend: None,
                layer: i32::MAX,
                depth: depth(&t.world),
            });
        }
        if !unlit.is_empty() {
            // Opaque first, then transparent by layer and back to front.
            unlit.sort_by(|a, b| {
                a.material
                    .transparent
                    .cmp(&b.material.transparent)
                    .then(a.layer.cmp(&b.layer))
                    .then(
                        b.depth
                            .partial_cmp(&a.depth)
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
            });
            let draws: Vec<SurfaceDraw3D<'_>> = unlit
                .iter()
                .map(|u| {
                    let mut lit = LitMaterial::textured(&u.material.texture_view);
                    lit.base = u.material.clone();
                    lit.shading = ShadingModel::Unlit;
                    let mut material: quasar_render_3d::SurfaceMaterial = lit.into();
                    material.receives_shadows = false;
                    material.blend = u.blend;
                    SurfaceDraw3D {
                        mesh: u.mesh,
                        model: u.model,
                        material,
                    }
                })
                .collect();
            let prepared = self.unlit.prepare(
                gpu,
                ctx.target,
                camera,
                Lighting {
                    ambient: [1.0; 3],
                    lights: &[],
                    output_color_space: ColorSpace::Linear,
                },
                &draws,
                None,
                PassOptions {
                    clear_color: None,
                    clear_depth: false,
                },
            )?;
            stats.draws += prepared.stats.draws as u64;
            stats.upload_bytes += prepared.stats.uniform_upload_bytes as u64;
            commands.push(prepared.commands);
        }
        Ok(FeatureOutput::new(commands).with_stats(stats))
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for (_, mut mesh) in self.shapes.drain() {
            mesh.release(gpu)?;
        }
        self.card.release(gpu)?;
        for (_, model) in self.models.drain() {
            if let Some(mut m) = model {
                for (_, mut crowd) in m.crowds.drain() {
                    crowd.release(gpu)?;
                }
                m.uploaded.release(gpu)?;
            }
        }
        self.tiles.release(gpu)?;
        self.particles.release(gpu)?;
        self.images.clear();
        self.texts.clear();
        self.lit.release(gpu)?;
        self.shadows.release(gpu)?;
        self.unlit.release(gpu)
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
