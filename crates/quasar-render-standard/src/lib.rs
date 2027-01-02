//! The standard renderer: draws the built-in
//! components of `quasar-components` ([`Camera`], [`Mesh`], [`Sprite`],
//! [`Light`], [`Text`] and the UI) with no game code, and moves
//! [`Animation`](quasar_components::Animation)s on.
//!
//! [`StandardRenderPlugin`] adds an `Extract` system that copies them into
//! a [`StandardFrame`] each frame, and a [`RenderSetup`] whose composer
//! holds [`StandardFeature`]. The game window ([`quasar_render_graph::runtime`] with
//! feature `window`), offscreen screenshots and the editor's viewport all
//! compose through that setup, so the editor shows what the game draws.
//!
//! A frame is drawn in named [`Step`]s: shadows, solid things, what goes
//! over them, see-through things far to near, and the finished picture.
//! Everything that draws is a [`StandardPart`] at those steps, with the
//! same lights, shadows and depth. A game adds its own, or replaces one of
//! Quasar's, in [`StandardParts`]. (Whole features after the frame go in
//! the composer: [`StandardRenderPlugin::with_features`].)
//!
//! What only some games draw has a feature of its own: `terrain` (also plants),
//! `sky` (also weather), `water`, `tilemap`, `particles`, `lights-2d` and
//! `voxel`. A scene with something that this build cannot draw says which one
//! it needs.
//!
//! Meshes and glTF models go through `quasar-render-3d`'s forward surface
//! pipeline (directional, point and spot lights, with shadows), as do
//! sprites and text.
//! Images and models are read from [`AssetRoot`] the first time they are
//! drawn and kept until the feature is released.
use quasar_components::multiplayer::{Elsewhere, SeenByOthers};
use quasar_components::render::{
    AnimationState, Camera, Light, LightKind, Mesh, PreviewEye, Projection, Sprite, Text,
};
use quasar_components::{
    BouncedLight, CameraPicture, DrawnTransforms, GlobalTransform, InLevel, Lighting3d, Material,
    MotionSystems, OutOfSight, Preloads, ReflectionProbe, SmoothMotion, ViewedLevel, Viewpoint,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::{Attenuation, LightCookie};
use quasar_render_graph::runtime::{Extracted, RenderGraphPlugin, RenderSetup};
use quasar_render_graph::{CameraOverride, Composer};
use quasar_runtime::{App, Extract, Plugin, WindowSize};
use quasar_systems::models::{DrawnPoses, PoseChanges};
#[cfg(feature = "sky")]
use quasar_systems::sky::SkyNow;
use quasar_systems::sprites::{SHEET, SpriteSheets};
use std::sync::Arc;

mod bounced;
mod cameras;
#[cfg(feature = "clipboard")]
mod clipboard;
#[cfg(any(feature = "particles", feature = "sky"))]
mod facing;
#[cfg(feature = "terrain")]
mod foliage;
mod frames;
mod glass;
#[cfg(feature = "lights-2d")]
mod light2d;
mod looks;
mod material;
mod objects;
mod occlusion;
mod pack;
#[cfg(feature = "particles")]
mod particles;
mod pictures;
mod probes;
mod rest;
mod screen;
mod shadows;
#[cfg(feature = "sky")]
mod sky;
mod sprites;
mod steps;
mod still;
mod surroundings;
#[cfg(feature = "terrain")]
mod terrain;
#[cfg(feature = "tilemap")]
mod tilemap;
mod ui;
#[cfg(feature = "voxel")]
mod voxel;
#[cfg(feature = "water")]
mod water;

pub use cameras::{CameraPictures, PictureItem};
#[cfg(feature = "terrain")]
pub use foliage::{FoliageDrawing, FoliageFrame, FoliageItem, extract_foliage};
#[cfg(feature = "lights-2d")]
pub use light2d::{Light2dFrame, extract_lights_2d};
pub use looks::{LookFrame, extract_looks};
pub use pack::{PackFrame, extract_pack};
#[cfg(feature = "particles")]
pub use particles::{
    ManyParticles, ManyParticlesFrame, ParticleFrame, ParticleItem, extract_particles,
};
pub use probes::ProbeItem;
pub use quasar_systems::models::{Models, SceneModel};
#[cfg(feature = "sky")]
pub use sky::{SkyFrame, extract_sky};
pub use steps::{
    SceneSky, SceneView, SeeThrough, ShadowMap, StandardFeature, StandardPart, StandardParts, Step,
    StepContext,
};
pub use still::StillMeshes;
#[cfg(feature = "terrain")]
pub use terrain::{TerrainDrawing, TerrainFrame, TerrainItem, extract_terrains};
#[cfg(feature = "tilemap")]
pub use tilemap::{TileMapFrame, TileMapItem, extract_tile_maps};
pub use ui::{UI_ORDER, UiFeature, extract_ui};
#[cfg(feature = "voxel")]
pub use voxel::{
    RunningVoxels, VoxelDrawStats, VoxelDrawing, VoxelFrame, VoxelItem, extract_voxels,
};

pub use quasar_components::AssetRoot;
#[cfg(feature = "water")]
pub use water::{WaterFrame, WaterItem, extract_water};

/// The chosen game camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraItem {
    pub camera: Camera,
    /// World transform (column-major).
    pub world: Mat4,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeshItem {
    pub entity: Entity,
    pub mesh: Mesh,
    pub world: Mat4,
    /// Where its animation is, for a model with an
    /// [`Animation`](quasar_components::Animation).
    pub animation: Option<AnimationState>,
    /// What else changes the pose of a model.
    pub changes: PoseChanges,
    /// What it is made of.
    pub material: Option<Material>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpriteItem {
    pub sprite: Sprite,
    /// The picture it shows, in the asset folder.
    pub picture: String,
    /// The part of it: left, top, width and height in pixels. All zero is
    /// all of it.
    pub area: [f32; 4],
    pub world: Mat4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightItem {
    pub light: Light,
    pub position: [f32; 3],
    /// The direction light travels (the transform's -Z).
    pub direction: [f32; 3],
}

impl LightItem {
    /// How far `eye` is from what it lights. Least for sunlight.
    fn nearness(&self, eye: Vec3) -> f32 {
        match self.light.kind {
            LightKind::Directional => f32::NEG_INFINITY,
            _ => Vec3::from(self.position).distance(eye) - self.light.range,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextItem {
    pub text: Text,
    pub world: Mat4,
}

/// What the standard renderer draws this frame (in the extracted
/// snapshot), in a stable order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StandardFrame {
    pub camera: Option<CameraItem>,
    /// The cameras that draw into a picture.
    pub pictures: Vec<PictureItem>,
    /// Those that move, or did a moment ago. For all of them:
    /// [`Self::all_meshes`].
    pub meshes: Vec<MeshItem>,
    pub still: StillMeshes,
    pub sprites: Vec<SpriteItem>,
    pub lights: Vec<LightItem>,
    pub texts: Vec<TextItem>,
    /// How the scene is lit, if as in the real world.
    pub lighting: Option<Lighting3d>,
    /// How light bounces in it, and where that component is.
    pub bounced: Option<(BouncedLight, Vec3)>,
    /// The rooms that are mirrored in what is in them.
    pub probes: Vec<ProbeItem>,
    /// The time in seconds that shaders of materials are told. It starts over
    /// every hour, before small steps get lost in it.
    pub time: f32,
}

impl StandardFrame {
    pub fn all_meshes(&self) -> impl Iterator<Item = &MeshItem> {
        self.still.iter().map(|item| &**item).chain(&self.meshes)
    }
}

fn matrix(g: &GlobalTransform) -> Mat4 {
    Mat4::from(g.0)
}

/// Whether something has a size in every direction; without one there is
/// nothing to see, and no way to light it.
fn has_size(g: &GlobalTransform) -> bool {
    let size = g.0.matrix3.determinant().abs();
    size.is_finite() && size > f32::EPSILON * 1e-3
}

fn order(a: &Mat4, b: &Mat4) -> std::cmp::Ordering {
    let of = Mat4::to_cols_array;
    of(a)
        .partial_cmp(&of(b))
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// The system that makes the [`StandardFrame`].
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct StandardSystems;

/// What a mesh is drawn from.
type MeshParts = (
    Entity,
    Ref<'static, Mesh>,
    Ref<'static, GlobalTransform>,
    &'static InLevel,
    Option<Ref<'static, Material>>,
);

/// What a camera draws a picture from.
type PictureParts = (
    Entity,
    &'static CameraPicture,
    &'static Camera,
    &'static GlobalTransform,
    &'static InLevel,
);

/// Not what is hidden, or what only others see.
type Shown = (
    Without<OutOfSight>,
    Or<(Without<SeenByOthers>, With<Elsewhere>)>,
);

/// `Extract`: copies the built-in components into a [`StandardFrame`].
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn extract_standard(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    viewed: Option<Res<ViewedLevel>>,
    view: Viewpoint,
    meshes: Query<MeshParts, Shown>,
    sprites: Query<(Entity, &Sprite, &GlobalTransform, &InLevel), Shown>,
    lights: Query<(Entity, &Light, &GlobalTransform, &InLevel), Without<OutOfSight>>,
    texts: Query<(Entity, &Text, &GlobalTransform, &InLevel), Shown>,
    lighting: Query<(Entity, &Lighting3d, &InLevel)>,
    bounced: Query<(Entity, &BouncedLight, &GlobalTransform, &InLevel)>,
    (probes, pictures): (
        Query<(Entity, &ReflectionProbe, &GlobalTransform, &InLevel)>,
        Query<PictureParts, Without<Elsewhere>>,
    ),
    (root, clock): (Res<AssetRoot>, Res<quasar_runtime::Clock>),
    mut sheets: ResMut<SpriteSheets>,
    #[cfg(feature = "sky")] sky: Option<Res<SkyNow>>,
    poses: Option<Res<DrawnPoses>>,
    mut resting: Local<still::Resting>,
) {
    // Only what is where the camera is.
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let here = |level: &InLevel| viewed.shows(Some(level));
    // Between the last two ticks, for smooth movement.
    let at = |e: Entity, g: &GlobalTransform| match &drawn {
        Some(d) => d.get(e, g),
        None => *g,
    };
    let drawn_elsewhere = drawn.iter().flat_map(|d| d.entities());
    resting.start(drawn_elsewhere.chain(poses.iter().flat_map(|p| p.entities())));
    let mut moving = Vec::new();
    for (entity, mesh, place, level, material) in &meshes {
        let found = still::Found {
            entity,
            mesh,
            place,
            material,
        };
        if !here(level)
            || resting.still_rests(&found)
            || !has_size(&found.place)
            || resting.rests(&found)
        {
            continue;
        }
        let pose = poses.as_ref().and_then(|p| p.get(entity));
        moving.push(MeshItem {
            entity,
            mesh: Mesh::clone(&found.mesh),
            world: matrix(&at(entity, &found.place)),
            animation: pose.and_then(|p| p.animation.clone()),
            changes: pose.map(|p| p.changes.clone()).unwrap_or_default(),
            material: found.material.as_deref().cloned(),
        });
    }
    let mut frame = StandardFrame {
        camera: view.camera().map(|c| CameraItem {
            camera: *c.camera,
            world: matrix(&c.drawn),
        }),
        pictures: pictures
            .iter()
            .filter(|(.., level)| here(level))
            .map(|(e, picture, camera, g, _)| PictureItem {
                entity: e,
                picture: picture.clone(),
                camera: CameraItem {
                    camera: *camera,
                    world: matrix(&at(e, g)),
                },
            })
            .collect(),
        meshes: moving,
        still: resting.end(),
        time: (clock.drawn_time() % 3600.0) as f32,
        sprites: sprites
            .iter()
            .filter(|(.., l)| here(l))
            .filter_map(|(e, s, g, _)| {
                let (picture, area) = if s.image.ends_with(SHEET) {
                    let sheet = sheets.get(&root, &s.image)?;
                    let area = sheet.area(s.frame)?;
                    (sheet.image.clone(), area.map(|p| p as f32))
                } else {
                    (s.image.clone(), s.area)
                };
                Some(SpriteItem {
                    sprite: s.clone(),
                    picture,
                    area,
                    world: matrix(&at(e, g)),
                })
            })
            .collect(),
        lights: lights
            .iter()
            .filter(|(.., level)| here(level))
            .map(|(e, l, g, _)| {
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
            .filter(|(_, _, g, l)| here(l) && has_size(g))
            .map(|(e, t, g, _)| TextItem {
                text: t.clone(),
                world: matrix(&at(e, g)),
            })
            .collect(),
        lighting: lighting
            .iter()
            .filter(|(.., level)| here(level))
            .min_by_key(|(e, ..)| *e)
            .map(|(_, l, _)| *l),
        bounced: bounced
            .iter()
            .filter(|(.., level)| here(level))
            .min_by_key(|(e, ..)| *e)
            .map(|(e, l, g, _)| (*l, Vec3::from(at(e, g).0.translation))),
        probes: probes
            .iter()
            .filter(|(.., level)| here(level))
            .map(|(e, p, g, _)| ProbeItem::new(e, p, at(e, g).0))
            .collect(),
    };
    // Query order is archetype order; draw in a stable order.
    frame.probes.sort_by_key(|p| p.entity);
    frame.pictures.sort_by_key(|p| p.entity);
    frame.meshes.sort_by(|a, b| order(&a.world, &b.world));
    frame.sprites.sort_by(|a, b| order(&a.world, &b.world));
    frame.texts.sort_by(|a, b| order(&a.world, &b.world));
    frame.lights.sort_by(|a, b| {
        a.position
            .partial_cmp(&b.position)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    #[cfg(feature = "sky")]
    if let Some(sun) = sky.and_then(|sky| sky::light_of_sky(&sky)) {
        frame.lights.insert(0, sun);
    }
    out.insert(frame);
}

/// `Render`: gives a game that is being saved its picture.
#[cfg(feature = "saves")]
fn picture_of_save(
    renderer: Option<NonSend<quasar_render_graph::runtime::Renderer>>,
    saves: Option<ResMut<quasar_systems::saves::Saves>>,
    mut requests: ResMut<quasar_render_graph::runtime::RenderRequests>,
    mut last: ResMut<quasar_render_graph::runtime::LastFrame>,
    mut asked: Local<bool>,
) {
    let (Some(renderer), Some(mut saves)) = (renderer, saves) else {
        return;
    };
    if !renderer.takes_pictures() {
        return;
    }
    let wanted = saves.bypass_change_detection().picture_wanted();
    if *asked && requests.picture.is_none() {
        *asked = false;
        if let Some(Ok(png)) = last.picture.take().map(|p| p.encode_png()) {
            saves.show(png);
        }
    } else if let Some(size) = wanted
        && !*asked
    {
        *asked = true;
        requests.picture = Some(size);
    }
}

/// Most frames a screenshot takes to load everything.
const LOADING_ROUNDS: usize = 1024;

/// Where a scene without a camera is looked at from.
const NO_CAMERA: Vec3 = Vec3::new(6.0, 5.0, 8.0);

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
    let preview = world.remove_resource::<PreviewEye>();
    let mut rounds = 0;
    let report = loop {
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        // What the scene's own camera sees has to be there.
        let camera = snapshot
            .view()
            .get::<StandardFrame>()
            .and_then(|f| f.camera);
        let position = camera.map_or(NO_CAMERA.to_array(), |c| c.world.w_axis.truncate().into());
        world.insert_resource(PreviewEye {
            position,
            wait: true,
        });
        let report = composer.render_offscreen(&gpu, &target, &snapshot.view());
        rounds += 1;
        if report.is_err() || !composer.is_loading() || rounds == LOADING_ROUNDS {
            break report;
        }
    };
    world.remove_resource::<PreviewEye>();
    if let Some(preview) = preview {
        world.insert_resource(preview);
    }
    world.remove_resource::<WindowSize>();
    if let Some(window) = window {
        world.insert_resource(window);
    }
    world.insert_resource(smooth.unwrap_or_default());
    let report = report.map_err(text)?;
    composer.release(&gpu).map_err(text)?;
    target.release(&gpu).map_err(text)?;
    gpu.wait().map_err(text)?;
    Ok(report.rgba)
}

type FeatureFactory = Arc<dyn Fn(&Gpu, &mut Composer) -> GraphicsResult<()> + Send + Sync>;

/// Most lights a frame is drawn with: sunlight, then the nearest.
const MAX_LIGHTS: usize = 128;

/// Where Quasar's `objects` part is among the [`StandardParts`]. Of what is
/// equally far on one layer, sprites are in front of tile maps and particles
/// in front of both.
pub const OBJECTS_ORDER: i32 = 0;

/// Where Quasar's `lights 2d` part is among the [`StandardParts`]. What it
/// makes dark is only the scene, not what looks add to it.
pub const LIGHTS_2D_ORDER: i32 = 50;

/// Where the part `voxels` (feature `voxel`) is among the
/// [`StandardParts`].
#[cfg(feature = "voxel")]
pub const VOXELS_ORDER: i32 = -20;
/// Where Quasar's `sky` part is among the [`StandardParts`].
pub const SKY_ORDER: i32 = -40;
/// Where Quasar's `weather` part is among the [`StandardParts`].
pub const WEATHER_ORDER: i32 = 20;
/// Where Quasar's `water` part is among the [`StandardParts`].
pub const WATER_ORDER: i32 = 30;
/// Where Quasar's `terrain` part is among the [`StandardParts`].
pub const TERRAIN_ORDER: i32 = -30;
/// Where Quasar's `foliage` part is among the [`StandardParts`].
pub const FOLIAGE_ORDER: i32 = -25;
/// Where Quasar's `looks` part is among the [`StandardParts`].
pub const LOOKS_ORDER: i32 = 100;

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
        app.add_plugins(quasar_components::ComponentsPlugin);
        let extra = self.extra.clone();
        app.add_plugins((RenderGraphPlugin, quasar_systems::ui::UiPlugin))
            .init_resource::<AssetRoot>()
            .add_systems(
                Extract,
                (
                    extract_standard
                        .in_set(StandardSystems)
                        .after(MotionSystems)
                        .after(quasar_systems::sprites::SpriteSystems),
                    (extract_looks, extract_pack).after(MotionSystems),
                    extract_ui,
                ),
            );
        app.add_plugins(quasar_systems::aim::AimPlugin);
        app.add_plugins(quasar_systems::follow::FollowCameraPlugin);
        app.add_plugins(quasar_systems::models::ModelPlugin);
        app.add_plugins(quasar_systems::property_clips::PropertyClipPlugin);
        let files = app.world().resource::<AssetRoot>().0.clone();
        let models = app.world().resource::<Models>().clone();
        models.will_be_drawn();
        app.init_resource::<Preloads>();
        let mut ahead = app.world_mut().resource_mut::<Preloads>();
        ahead.add(pictures::PICTURES, pictures::read_picture_ahead);
        let library = models.clone();
        ahead.add(&["glb", "gltf", "model.json"], move |_, path| {
            library.read(path)
        });
        let parts = StandardParts::of(app.world_mut());
        #[cfg(feature = "terrain")]
        {
            terrain::install(app, &parts, &files);
            foliage::install(app, &parts, models.clone());
        }
        #[cfg(feature = "sky")]
        {
            sky::install(app, &parts, &files);
            app.configure_sets(
                Extract,
                StandardSystems.after(quasar_systems::sky::SkySystems),
            );
        }
        #[cfg(feature = "water")]
        water::install(app, &parts);
        #[cfg(feature = "tilemap")]
        tilemap::install(app, &parts, &files);
        #[cfg(feature = "particles")]
        particles::install(app, &parts, &files);
        #[cfg(feature = "lights-2d")]
        light2d::install(app, &parts, &files);
        needs_features(app);
        let assets = files.clone();
        parts.add(OBJECTS_ORDER, "objects", move |gpu| {
            let part = objects::Objects::new(gpu, assets.clone(), models.clone())?;
            Ok(Box::new(part))
        });
        #[cfg(feature = "voxel")]
        {
            let files = files.clone();
            let drawing = VoxelDrawing::of(app.world_mut());
            parts.add(VOXELS_ORDER, "voxels", move |_gpu| {
                let part = voxel::VoxelWorlds::new(files.clone(), drawing.clone());
                Ok(Box::new(part))
            });
            app.add_plugins(quasar_systems::voxel::VoxelPlugin)
                .add_systems(
                    Extract,
                    extract_voxels
                        .after(MotionSystems)
                        .after(quasar_systems::voxel::VoxelSystems::Mesh),
                );
        }
        #[cfg(feature = "saves")]
        app.add_systems(
            quasar_runtime::Render,
            picture_of_save.after(quasar_render_graph::runtime::render_frame),
        );
        let assets = files.clone();
        parts.add(OBJECTS_ORDER + 1, "sprites", move |gpu| {
            Ok(Box::new(sprites::Sprites::new(gpu, assets.clone())?))
        });
        parts.add(SKY_ORDER - 10, occlusion::NAME, |_| {
            Ok(Box::new(occlusion::Occlusion::default()))
        });
        let assets = files.clone();
        parts.add(LOOKS_ORDER - 10, "shader pack", move |_| {
            Ok(Box::new(pack::Pack::new(assets.clone())))
        });
        parts.add(LOOKS_ORDER, "looks", |_| {
            Ok(Box::new(looks::Looks::default()))
        });
        app.insert_resource(RenderSetup::new(move |gpu| {
            let mut composer = Composer::new();
            let standard = StandardFeature::new(parts.clone());
            let pictures = standard.camera_pictures();
            composer.add(0, standard);
            let ui = UiFeature::new(gpu, files.clone())?;
            composer.add(UI_ORDER, ui.with_camera_pictures(pictures));
            if let Some(extra) = &extra {
                extra(gpu, &mut composer)?;
            }
            Ok(composer)
        }));
    }

    #[cfg(feature = "clipboard")]
    fn finish(&self, app: &mut App) {
        clipboard::give(app);
    }
}

/// What a sky does to the scene in front of it.
#[cfg_attr(not(feature = "water"), allow(dead_code))]
struct Backdrop {
    horizon: [f32; 3],
    ambient: [f32; 3],
    /// How bright its sun or moon is.
    light: f32,
    haze: Option<quasar_render_3d::Fog>,
}

#[cfg(feature = "sky")]
use sky::backdrop;

#[cfg(not(feature = "sky"))]
fn backdrop(_: &quasar_render_graph::RenderSnapshot<'_>) -> Option<Backdrop> {
    None
}

/// Says it once when a scene has something that this build cannot draw.
#[allow(unused_variables)]
fn needs_features(app: &mut App) {
    #[allow(unused_macros)]
    macro_rules! needs {
        ($feature:literal: $($component:ident),*) => {$(
            app.world_mut().add_observer(
                |_: On<Add<quasar_components::$component>>, mut said: Local<bool>| {
                    if !std::mem::replace(&mut *said, true) {
                        eprintln!(concat!(
                            "standard renderer: a scene has a ", stringify!($component),
                            ", which needs the feature `", $feature, "` of quasar"
                        ));
                    }
                },
            );
        )*};
    }
    #[cfg(not(feature = "terrain"))]
    needs!("terrain": Terrain, LoosePlant);
    #[cfg(not(feature = "sky"))]
    needs!("sky": Sky, Atmosphere);
    #[cfg(not(feature = "water"))]
    needs!("water": Water);
    #[cfg(not(feature = "tilemap"))]
    needs!("tilemap": TileMap, TileWorld);
    #[cfg(not(feature = "voxel"))]
    needs!("voxel": VoxelWorld);
    #[cfg(not(feature = "particles"))]
    needs!("particles": Particles);
    #[cfg(not(feature = "lights-2d"))]
    needs!("lights-2d": Lighting2d);
}

fn projection(p: Projection, aspect: f32) -> Mat4 {
    match p {
        Projection::Perspective { fov_y, near, far } => {
            let near = near.max(1e-4);
            quasar_math::perspective(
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
            quasar_math::orthographic(-w, w, -h, h, near, far.max(near + 1e-3))
        }
    }
    .unwrap_or(Mat4::IDENTITY)
}

/// Where the frame is seen from.
fn eye_of(snapshot: &quasar_render_graph::RenderSnapshot<'_>) -> Vec3 {
    camera_view(snapshot, snapshot.get(), 1.0).eye
}

fn view_of(
    snapshot: &quasar_render_graph::RenderSnapshot<'_>,
    frame: Option<&StandardFrame>,
    aspect: f32,
) -> SceneView {
    with_look(snapshot, camera_view(snapshot, frame, aspect))
}

fn with_look(snapshot: &quasar_render_graph::RenderSnapshot<'_>, view: SceneView) -> SceneView {
    let look = looks::look_at(snapshot, view.eye);
    looks::applied(look, view, backdrop(snapshot).is_some())
}

/// What `camera` sees in a picture of its own.
fn scene_view(
    snapshot: &quasar_render_graph::RenderSnapshot<'_>,
    camera: &CameraItem,
    aspect: f32,
) -> SceneView {
    with_look(snapshot, view_through(snapshot, camera, aspect))
}

/// What is behind everything, and the light from all around.
fn surroundings_of(
    snapshot: &quasar_render_graph::RenderSnapshot<'_>,
    camera: &Camera,
) -> ([f32; 4], [f32; 3]) {
    match backdrop(snapshot) {
        Some(sky) => {
            let [r, g, b] = sky.horizon;
            ([r, g, b, 1.0], sky.ambient)
        }
        None => (camera.clear_color, camera.ambient),
    }
}

fn view_through(
    snapshot: &quasar_render_graph::RenderSnapshot<'_>,
    item: &CameraItem,
    aspect: f32,
) -> SceneView {
    let (clear, ambient) = surroundings_of(snapshot, &item.camera);
    let world = item.world;
    let view_projection = projection(item.camera.projection, aspect) * world.inverse();
    SceneView {
        view_projection,
        steady: view_projection,
        eye: world.w_axis.truncate(),
        clear,
        ambient,
        forward: world
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or(Vec3::NEG_Z),
    }
}

fn camera_view(
    snapshot: &quasar_render_graph::RenderSnapshot<'_>,
    frame: Option<&StandardFrame>,
    aspect: f32,
) -> SceneView {
    let camera = frame.and_then(|f| f.camera);
    let camera = camera.map_or_else(Camera::default, |c| c.camera);
    let (clear, ambient) = surroundings_of(snapshot, &camera);
    if let Some(c) = CameraOverride::of(snapshot) {
        let inv = c.view.inverse();
        return SceneView {
            view_projection: c.view_projection(),
            steady: c.view_projection(),
            eye: c.eye,
            clear,
            ambient,
            forward: inv.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
        };
    }
    if let Some(item) = frame.and_then(|f| f.camera) {
        return view_through(snapshot, &item, aspect);
    }
    // No camera: look at the origin from above and in front.
    let eye = NO_CAMERA;
    let view = quasar_math::look_at(
        eye.to_array().into(),
        [0.0; 3].into(),
        Vec3::new(0.0, 1.0, 0.0),
    )
    .unwrap_or(Mat4::IDENTITY);
    let view_projection = projection(Projection::default(), aspect) * view;
    SceneView {
        view_projection,
        steady: view_projection,
        eye,
        clear,
        ambient,
        forward: (-eye).normalize(),
    }
}

/// How a scene is lit, if as in the real world.
fn lighting_of<'a>(
    snapshot: &'a quasar_render_graph::RenderSnapshot<'_>,
) -> Option<&'a Lighting3d> {
    snapshot.get::<StandardFrame>()?.lighting.as_ref()
}

/// A light in the renderer's terms, in a scene that is lit as the real world
/// is or not.
fn light_of(item: &LightItem, realistic: bool) -> quasar_render_3d::Light {
    let l = item.light;
    let attenuation = if realistic {
        Attenuation::InverseSquare
    } else {
        Attenuation::Smooth
    };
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
            attenuation,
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
                attenuation,
                cookie: LightCookie::NONE,
            }
        }
    }
}

/// The frame's lights, or a default sun: a scene without lights is still
/// visible. Of too many, those that matter most at `eye`.
fn lights_of(frame: Option<&StandardFrame>, eye: Vec3) -> Vec<LightItem> {
    let lights = frame.map_or(&[][..], |f| &f.lights);
    if lights.is_empty() {
        return vec![LightItem {
            light: Light::default(),
            position: [0.0; 3],
            direction: Vec3::new(-0.4, -0.9, -0.6).normalize().to_array(),
        }];
    }
    if lights.len() <= MAX_LIGHTS {
        return lights.to_vec();
    }
    let mut nearest: Vec<usize> = (0..lights.len()).collect();
    let nearness = |i: &usize| lights[*i].nearness(eye);
    nearest.sort_by(|a, b| nearness(a).total_cmp(&nearness(b)));
    nearest.truncate(MAX_LIGHTS);
    // In the order they have in every frame.
    nearest.sort_unstable();
    nearest.into_iter().map(|i| lights[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_too_many_lights_the_sun_and_the_nearest_stay() {
        let at = |x: f32, kind| LightItem {
            light: Light {
                kind,
                range: 4.0,
                ..Light::default()
            },
            position: [x, 0.0, 0.0],
            direction: [0.0, -1.0, 0.0],
        };
        let mut lights: Vec<_> = (0..140).map(|i| at(i as f32, LightKind::Point)).collect();
        lights.push(at(1000.0, LightKind::Directional));
        let frame = StandardFrame {
            lights,
            ..Default::default()
        };
        let kept = lights_of(Some(&frame), Vec3::X * 139.0);
        let kept: Vec<f32> = kept.iter().map(|l| l.position[0]).collect();
        let wanted = (13..140).map(|x| x as f32).chain([1000.0]);
        assert_eq!(kept, wanted.collect::<Vec<_>>());
    }
}
