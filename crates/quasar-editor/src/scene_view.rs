//! The viewport drawn by the game's real renderer (feature `gui`).
//!
//! A [`ViewportRenderer`] records GPU work into the viewport's offscreen
//! target ([`quasar_ui::viewport_target::ViewportTarget`]) on the editor's
//! one GPU device; the workbench then draws that image in the viewport
//! panel and puts the grid, markers, gizmos and tool drawing on top.
//!
//! [`GameViewport`] is the renderer a project's editor gets for free when
//! the game's plugin inserts a [`RenderSetup`]: it builds the game's
//! composer, instantiates the edited scene into a world made by the game's
//! plugin (never started, never ticked), writes each entity's
//! [`GlobalTransform`] from the editor's view of the scene (so gizmo drags
//! show live), runs the game's `Extract` systems and composes the snapshot
//! with a [`CameraOverride`] for the editor camera.
use crate::Editor;
use crate::flat::{FlatKind, FlatPart, FlatSize, FlatView, around};
use crate::outlines::{Limb, Limbs};
use crate::posed::with_posed;
use crate::ui_view::{UiMove, UiPart, UiView};
use crate::view::ViewCamera;
use crate::xform::{Bones, Xform};
use quasar_components::render::{
    Camera, Light, LightKind, OnBone, PreviewAnimations, PreviewEye, Projection, Sprite, Text,
};
use quasar_components::ui::UiPlace;
use quasar_components::{
    CameraPicture, DrawnTransforms, GlobalTransform, InLevel, Sky, TileMap, Transform, ViewedLevel,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::{Affine3A, Mat4, Quat, Vec3};
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_graph::{CameraOverride, Composer};
use quasar_runtime::{App, Extract, WindowSize};
use quasar_scene::ecs::SceneId;
use quasar_systems::models::{LimbShape, limb_shapes};
use quasar_systems::ui::{UiDrawing, UiScreen};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use vulkanic_gal::CommandBuffer;

/// What a [`ViewportRenderer`] draws this frame.
pub struct ViewportFrame<'a> {
    pub editor: &'a Editor,
    /// The editor camera fitted to the viewport (window coordinates).
    pub view: &'a ViewCamera,
    /// The same camera as matrices for the target's pixel size.
    pub camera: CameraOverride,
    /// Shown nodes' world transforms (hidden nodes left out, a gizmo
    /// drag's preview applied).
    pub world: &'a BTreeMap<String, Xform>,
    /// What a drag of a part of the on-screen UI makes of it so far.
    pub ui: Option<&'a UiMove>,
    /// What a drag that sizes a sprite makes of it so far.
    pub size: Option<&'a FlatSize>,
    /// The seconds of game time to show, for something that moves by itself.
    pub time: Option<f64>,
    /// It is for a picture: wait for everything that is still loading.
    pub wait: bool,
}

/// Draws the scene into the viewport's target with real GPU renderers.
/// The target has color ([`quasar_ui::viewport_target::ViewportTarget::FORMAT`])
/// and depth; clear it.
pub trait ViewportRenderer {
    fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        frame: &ViewportFrame<'_>,
    ) -> GraphicsResult<Vec<CommandBuffer>>;

    /// Why the scene is not shown as it should be (for example a value the
    /// game's types refuse), shown over the viewport.
    fn problem(&self) -> Option<&str> {
        None
    }

    /// Whether something in view is still loading, so that the window has
    /// to go on drawing.
    fn is_loading(&self) -> bool {
        false
    }

    /// Where the game's on-screen UI went in the frame just rendered, in
    /// window coordinates, so its parts can be picked and moved.
    fn ui(&self) -> UiView {
        UiView::default()
    }

    /// Where flat things went in the frame just rendered, for the 2D view.
    fn flat(&self) -> FlatView {
        FlatView::default()
    }

    /// Where the bones are that nodes follow, in the frame just rendered.
    fn bones(&self) -> Bones {
        Default::default()
    }

    /// The bodies of selected figures that can go limp, as in the frame just
    /// rendered.
    fn limbs(&self) -> Limbs {
        Default::default()
    }

    /// Frees GPU resources (the window is closing).
    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let _ = gpu;
        Ok(())
    }
}

/// Makes a viewport renderer on the editor's GPU device.
pub type RendererFactory =
    Arc<dyn Fn(&Gpu) -> GraphicsResult<Box<dyn ViewportRenderer>> + Send + Sync>;

/// How often a picture is drawn at most while something in it is still
/// loading; then it stays as it is.
const LOADING_ROUNDS: usize = 200;

const NEAR: f32 = 0.05;
const FAR: f32 = 10_000.0;
/// How far the 2D camera sits in front of the XY plane.
const ORTHO_EYE: f32 = 1000.0;

/// The editor camera as view and projection matrices for a target of
/// `size` pixels covering `view.rect`: what the overlay projects with
/// [`ViewCamera::project`] lands on the same pixels.
pub fn camera_override(view: &ViewCamera, size: (u32, u32)) -> CameraOverride {
    let v3 = |a: [f32; 3]| Vec3::from_array(a);
    let (w, h) = (view.rect.width.max(1.0), view.rect.height.max(1.0));
    let aspect = w / h;
    let (eye, projection) = match view.mode {
        crate::ViewMode::ThreeD => {
            let fov = 2.0 * ((h / 2.0) / view.focal.max(1e-6)).atan();
            (
                v3(view.eye),
                quasar_math::perspective(fov.clamp(1e-3, 3.1), aspect, NEAR, FAR)
                    .unwrap_or(Mat4::IDENTITY),
            )
        }
        crate::ViewMode::TwoD => {
            let (hw, hh) = (
                w / 2.0 / view.focal.max(1e-6),
                h / 2.0 / view.focal.max(1e-6),
            );
            (
                v3(view.target) + Vec3::Z * ORTHO_EYE,
                quasar_math::orthographic(-hw, hw, -hh, hh, 0.1, ORTHO_EYE * 2.0 + FAR)
                    .unwrap_or(Mat4::IDENTITY),
            )
        }
    };
    let view_matrix =
        quasar_math::look_to(eye, v3(view.forward), v3(view.up)).unwrap_or(Mat4::IDENTITY);
    CameraOverride {
        view: view_matrix,
        projection,
        eye,
        size,
    }
}

fn affine(x: &Xform) -> Affine3A {
    let rotation = Quat::from_array(x.rotation);
    let rotation = if rotation.is_finite() && rotation.length_squared() > 1e-12 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    };
    Affine3A::from_scale_rotation_translation(
        Vec3::from_array(x.scale),
        rotation,
        Vec3::from_array(x.translation),
    )
}

/// The corners of the tile map at `at`, and where it has tiles.
#[cfg(feature = "tilemap")]
fn tiles(
    map: &TileMap,
    grid: &quasar_systems::tilemap::TileGrid,
    at: &Xform,
) -> Option<([[f32; 3]; 4], crate::flat::Filled)> {
    let shape = grid.shape();
    let [left, top, right, bottom] = match grid.size() {
        Some([w, h]) => [0, 0, w, h],
        // Without an end: as far as there are tiles.
        None => {
            let side = quasar_tilemap::CHUNK_SIZE;
            let layers = 0..grid.layers().len();
            let chunks = layers.flat_map(|l| grid.chunks(l)).map(|(at, _)| at);
            chunks
                .map(|(x, y)| [x * side, y * side, (x + 1) * side, (y + 1) * side])
                .reduce(|a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                })?
        }
    };
    let corner = |x: i32, y: i32| {
        let [x, y] = [x as f32, -y as f32 * shape].map(|v| v * map.tile_size);
        at.apply([x, y, 0.0])
    };
    let corners = [
        corner(left, top),
        corner(right, top),
        corner(right, bottom),
        corner(left, bottom),
    ];
    let (grid, at, size) = (quasar_tilemap::Grid::clone(grid), *at, map.tile_size);
    let filled = move |point| {
        let p = at.inverse_point(point);
        let tile = [p[0] / size, -p[1] / (size * shape)].map(|v| v.floor() as i32);
        let layers = grid.layers().iter().enumerate();
        layers
            .filter(|(_, l)| l.visible)
            .any(|(i, _)| grid.tile(i, tile[0], tile[1]) != 0)
    };
    Some((corners, Arc::new(filled)))
}

/// The game's own renderer in the viewport. See the module docs.
pub struct GameViewport {
    make: crate::play::AppFactory,
    assets: std::path::PathBuf,
    composer: Composer,
    app: Option<App>,
    /// What `app` was built from: the scene key and the hidden nodes.
    key: Option<((u64, u64), Vec<String>)>,
    /// What the running game draws (see [`crate::play::GamePlay`]).
    play: Option<crate::play::PlayFrame>,
    /// The scene's nodes and their entities.
    entities: BTreeMap<String, Entity>,
    /// The `UiPlace` a UI drag previews over, to put it back.
    moved: Option<(Entity, Option<UiPlace>)>,
    ui: UiView,
    /// The sprite whose size a drag previews, and its size in the scene.
    sized: Option<(Entity, [f32; 2])>,
    /// The light on a prefab that has none.
    sun: Option<Entity>,
    flat: FlatView,
    bones: Bones,
    limbs: Limbs,
    /// Why the scene could not be instantiated, if it could not.
    problem: Option<String>,
    /// What is wrong with a block world.
    #[cfg(feature = "voxel")]
    world_problem: Option<String>,
    /// What is wrong with the files of a landscape.
    #[cfg(feature = "terrain")]
    land_problem: Option<String>,
    #[cfg(feature = "terrain")]
    lands: crate::tools::terrain::Shown,
    loading: bool,
    rebuilds: u64,
}

impl GameViewport {
    /// The game's renderer, or `None` when its plugin inserts no
    /// [`RenderSetup`].
    pub fn new(
        gpu: &Gpu,
        make: crate::play::AppFactory,
        assets: std::path::PathBuf,
    ) -> GraphicsResult<Option<Self>> {
        let probe = make();
        let Some(setup) = probe.world().get_resource::<RenderSetup>().cloned() else {
            return Ok(None);
        };
        drop(probe);
        Ok(Some(Self {
            make,
            assets,
            composer: setup.build(gpu)?,
            app: None,
            key: None,
            play: None,
            entities: BTreeMap::new(),
            moved: None,
            ui: UiView::default(),
            sized: None,
            sun: None,
            flat: FlatView::default(),
            bones: Bones::new(),
            limbs: Limbs::new(),
            problem: None,
            #[cfg(feature = "voxel")]
            world_problem: None,
            #[cfg(feature = "terrain")]
            land_problem: None,
            #[cfg(feature = "terrain")]
            lands: Default::default(),
            loading: false,
            rebuilds: 0,
        }))
    }

    /// Also shows the running game's frames, from the
    /// [`crate::play::GamePlay`] that was given the same `play`.
    pub fn with_play(mut self, play: crate::play::PlayFrame) -> Self {
        self.play = Some(play);
        self
    }

    /// A factory for [`crate::cli::Context::renderer`]: the game's
    /// renderer, when it has one, showing play mode's frames from `play`.
    pub fn factory(
        make: crate::play::AppFactory,
        assets: std::path::PathBuf,
        play: Option<crate::play::PlayFrame>,
    ) -> RendererFactory {
        Arc::new(move |gpu| {
            Self::new(gpu, make.clone(), assets.clone())?
                .map(|mut v| {
                    v.play = play.clone();
                    Box::new(v) as Box<dyn ViewportRenderer>
                })
                .ok_or_else(|| quasar_frame::error("the game's plugin inserts no RenderSetup"))
        })
    }

    /// Whether `make`'s game has a renderer for the viewport.
    pub fn available(make: &crate::play::AppFactory) -> bool {
        make().world().contains_resource::<RenderSetup>()
    }

    /// How many times the scene was instantiated again (after edits).
    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    /// The game's composer (for its report or toggling features).
    pub fn composer_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }

    fn sync(&mut self, editor: &Editor) {
        let key = (editor.scene_key(), editor.state().hidden.clone());
        if self.key.as_ref() == Some(&key) {
            return;
        }
        self.key = Some(key);
        self.rebuilds += 1;
        self.moved = None;
        self.sized = None;
        self.sun = None;
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let mut app = (self.make)();
        let world = app.world_mut();
        world.init_resource::<Extracted>();
        let assets = quasar_scene::AssetFiles::folder(&self.assets);
        let mut left_out = Vec::new();
        let spawned = scene.flatten(&assets).and_then(|mut nodes| {
            // Components that the game no longer has are left out.
            if let Some(types) = world.get_resource::<quasar_reflect::TypeRegistry>() {
                for node in &mut nodes {
                    let path = &node.path;
                    node.components.retain(|name, _| {
                        let known = types.get(name).is_some();
                        if !known {
                            left_out.push(format!("'{name}' of {path}"));
                        }
                        known
                    });
                }
            }
            quasar_scene::ecs::spawn(world, &nodes)
        });
        match spawned {
            Ok(spawned) => {
                for id in &editor.state().hidden {
                    // It may have gone with a hidden parent.
                    if let Some(e) = spawned.entities.get(id)
                        && let Ok(e) = world.get_entity_mut(*e)
                    {
                        e.despawn();
                    }
                }
                let file = editor.state().scene_path.as_deref();
                if file.is_some_and(|file| file.starts_with(editor.assets_root())) {
                    self.sun = light_prefab(world);
                }
                self.entities = spawned.entities.into_iter().collect();
                self.problem = left_out.first().map(|first| {
                    let more = match left_out.len() - 1 {
                        0 => String::new(),
                        n => format!(" and {n} more"),
                    };
                    format!("the game has no component {first}{more}: shown without")
                });
                self.app = Some(app);
            }
            Err(e) => {
                self.problem = Some(e.to_string());
                self.app = None;
            }
        }
    }

    /// Writes every [`GlobalTransform`]: the editor's world transform for
    /// shown nodes, the parent's times the local one below them (prefab
    /// insides), roots first.
    ///
    /// What is on a bone, and below that, is where the game has it, which
    /// knows nothing of the pose; `Extract` puts it on its bone. What a drag
    /// makes of it is in its `Transform`.
    fn write_globals(world: &mut World, shown: &BTreeMap<String, Xform>, bones: &Bones) {
        let mut roots = world.query_filtered::<(Entity, &Transform, Option<&ChildOf>), ()>();
        let mut stack: Vec<(Entity, Affine3A)> = roots
            .iter(world)
            .filter(|(_, _, p)| p.is_none_or(|p| world.get::<Transform>(p.parent()).is_none()))
            .map(|(e, t, _)| (e, t.affine()))
            .collect();
        stack.sort_by_key(|(e, _)| std::cmp::Reverse(e.to_bits()));
        let mut stack: Vec<(Entity, Affine3A, bool)> = stack
            .into_iter()
            .map(|(e, local)| (e, Self::chosen(world, e, shown).unwrap_or(local), false))
            .collect();
        while let Some((entity, global, on_bone)) = stack.pop() {
            if let Some(mut g) = world.get_mut::<GlobalTransform>(entity) {
                g.0 = global;
            }
            let Some(children) = world.get::<Children>(entity) else {
                continue;
            };
            let children: Vec<Entity> = children.iter().collect();
            for child in children.into_iter().rev() {
                let Some(own_place) = world.get::<Transform>(child).map(Transform::affine) else {
                    continue;
                };
                let on_bone = on_bone || world.get::<OnBone>(child).is_some();
                let chosen = Self::chosen(world, child, shown);
                if !on_bone {
                    stack.push((child, chosen.unwrap_or(global * own_place), false));
                    continue;
                }
                let above = Self::chosen(world, entity, shown);
                let local = above.zip(chosen).map(|(above, chosen)| {
                    let id = world.get::<SceneId>(child);
                    let bone = id.and_then(|id| bones.get(&id.0));
                    let above = bone.map_or(above, |bone| above * affine(bone));
                    above.inverse() * chosen
                });
                if let Some(local) =
                    local.filter(|l| l.is_finite() && !l.abs_diff_eq(own_place, 1e-4))
                    && let Some(mut t) = world.get_mut::<Transform>(child)
                {
                    let (scale, rotation, translation) = local.to_scale_rotation_translation();
                    (t.scale, t.rotation, t.translation) = (scale, rotation, translation);
                }
                let own = world.get::<Transform>(child);
                let own = own.map_or(own_place, Transform::affine);
                stack.push((child, global * own, true));
            }
        }
    }

    /// Where the bones are that the nodes of the scene follow, below their
    /// parents.
    fn read_bones(world: &mut World, entities: &BTreeMap<String, Entity>) -> Bones {
        if world.query::<&OnBone>().iter(world).next().is_none() {
            return Bones::new();
        }
        let Some(drawn) = world.get_resource::<DrawnTransforms>() else {
            return Bones::new();
        };
        let place = |e: Entity| {
            let global = world.get::<GlobalTransform>(e)?;
            Some((global.0, drawn.get(e, global).0))
        };
        let found = entities.iter().filter_map(|(id, e)| {
            world.get::<OnBone>(*e)?;
            let (global, at) = place(*e)?;
            // Not on a bone: it has none of that name, or is still loading.
            if at.abs_diff_eq(global, 1e-6) {
                return None;
            }
            let (_, parent) = place(world.get::<ChildOf>(*e)?.parent())?;
            let own = world.get::<Transform>(*e)?.affine();
            let bone = parent.inverse() * at * own.inverse();
            let (_, rotation, translation) = bone.to_scale_rotation_translation();
            // Rounded, or it would seem to move with every look.
            let round = |v: f32| (v * 1e4).round() / 1e4;
            let bone = Xform {
                translation: translation.to_array().map(round),
                rotation: rotation.to_array().map(round),
                scale: [1.0; 3],
            };
            let fine = bone.translation.iter().chain(&bone.rotation);
            let fine = fine.copied().all(f32::is_finite);
            fine.then(|| (id.clone(), bone))
        });
        found.collect()
    }

    /// Shows a UI drag in progress, and takes back the last one.
    fn move_ui(&mut self, to: Option<&UiMove>) {
        let Some(app) = &mut self.app else { return };
        let world = app.world_mut();
        if let Some((entity, place)) = self.moved.take()
            && let Ok(mut entity) = world.get_entity_mut(entity)
        {
            match place {
                Some(place) => entity.insert(place),
                None => entity.remove::<UiPlace>(),
            };
        }
        if let Some(to) = to
            && let Some(id) = self.entities.get(&to.id)
            && let Ok(mut entity) = world.get_entity_mut(*id)
        {
            let place = entity.get::<UiPlace>().copied();
            entity.insert(UiPlace {
                offset: to.offset,
                size: to.size,
                ..place.unwrap_or_default()
            });
            self.moved = Some((*id, place));
        }
    }

    /// Keeps the light on a prefab behind the viewer's shoulder, so that
    /// every side of it can be seen.
    fn turn_sun(&mut self, camera: &CameraOverride) {
        let world = self.app.as_mut().map(App::world_mut);
        if let Some(sun) = self.sun
            && let Some(mut at) = world.and_then(|world| world.get_mut::<Transform>(sun))
        {
            let tilt = Quat::from_rotation_y(-0.5) * Quat::from_rotation_x(-0.6);
            at.rotation = Quat::from_mat4(&camera.view).inverse() * tilt;
        }
    }

    /// Shows a drag that sizes a sprite, and takes back the last one.
    fn size_sprite(&mut self, to: Option<&FlatSize>) {
        let Some(app) = &mut self.app else { return };
        let world = app.world_mut();
        if let Some((entity, size)) = self.sized.take()
            && let Some(mut sprite) = world.get_mut::<Sprite>(entity)
        {
            sprite.size = size;
        }
        if let Some(to) = to
            && let Some(id) = self.entities.get(&to.id)
            && let Some(mut sprite) = world.get_mut::<Sprite>(*id)
        {
            self.sized = Some((*id, sprite.size));
            sprite.size = to.size;
        }
    }

    /// The node of the scene that shows `entity`: what is inside a prefab
    /// stands for the prefab's node. Also whether it is that node itself.
    fn node_of<'w>(
        world: &'w World,
        nodes: &std::collections::HashSet<&str>,
        e: Entity,
    ) -> Option<(&'w str, bool)> {
        let id = world.get::<SceneId>(e)?.0.as_str();
        let mut node = id;
        while !nodes.contains(node) {
            node = node.rsplit_once('/')?.0;
        }
        Some((node, node.len() == id.len()))
    }

    /// The sprites, texts, tile maps and cameras of the level in view.
    fn read_flat(world: &mut World, editor: &Editor) -> FlatView {
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let level = world.resource::<ViewedLevel>().instead;
        let nodes = scene.nodes.iter().map(|n| n.id.as_str()).collect();
        let order: std::collections::HashMap<&str, usize> = (scene.nodes.iter().enumerate())
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let mut found = Vec::new();
        let mut all = world.query::<(
            Entity,
            &GlobalTransform,
            Option<&InLevel>,
            AnyOf<(&Sprite, &Text, &Camera, &TileMap)>,
            Option<&CameraPicture>,
        )>();
        for (entity, at, own_level, (sprite, text, camera, map), picture) in all.iter(world) {
            if own_level.is_some_and(|l| level.is_some_and(|v| *l != v)) {
                continue;
            }
            let Some((id, own)) = Self::node_of(world, &nodes, entity) else {
                continue;
            };
            let (scale, rotation, translation) = at.0.to_scale_rotation_translation();
            let at = Xform {
                translation: translation.to_array(),
                rotation: rotation.to_array(),
                scale: scale.to_array(),
            };
            let mut add = |kind, layer: i32, corners, filled| {
                let place = (layer, at.translation[2]);
                let part = FlatPart {
                    id: id.to_owned(),
                    own,
                    kind,
                    corners,
                    filled,
                };
                found.push((place, order[id], part));
            };
            if let Some(sprite) = sprite {
                add(
                    FlatKind::Sprite,
                    sprite.layer,
                    around(&at, sprite.size),
                    None,
                );
            }
            if let Some(text) = text {
                // It starts at the entity. About as wide as letters are.
                let wide = text.text.chars().count() as f32 * text.size * 0.43;
                let middle = Xform {
                    translation: at.apply([wide / 2.0, 0.0, 0.0]),
                    ..at
                };
                add(FlatKind::Text, 0, around(&middle, [wide, text.size]), None);
            }
            if let Some(camera) = camera
                && let Projection::Orthographic { height, .. } = camera.projection
            {
                let [w, h] = picture.map_or([16, 9], |p| p.size.map(|s| s.max(1)));
                let size = [height * w as f32 / h as f32, height];
                add(FlatKind::Camera, i32::MAX, around(&at, size), None);
            }
            #[cfg(feature = "tilemap")]
            if let Some(map) = map
                && let Some(grid) = world.get::<quasar_systems::tilemap::TileGrid>(entity)
                && let Some((corners, filled)) = tiles(map, grid, &at)
            {
                add(FlatKind::Tiles, map.layer, corners, Some(filled));
            }
            #[cfg(not(feature = "tilemap"))]
            let _ = map;
        }
        found.sort_by(|a, b| {
            let place = |f: &((i32, f32), usize, FlatPart)| f.0;
            (place(a).0.cmp(&place(b).0))
                .then(place(a).1.total_cmp(&place(b).1))
                .then(a.1.cmp(&b.1))
        });
        FlatView {
            parts: found.into_iter().map(|(.., part)| part).collect(),
        }
    }

    /// Where the UI went, for a viewport at `rect` with `pixels` to a unit.
    fn read_ui(world: &World, editor: &Editor, rect: quasar_ui::Rect, pixels: f32) -> UiView {
        let Some(screen) = world.get_resource::<UiScreen>() else {
            return UiView::default();
        };
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let place = |r: quasar_ui::Rect| {
            quasar_ui::Rect::new(
                r.x / pixels + rect.x,
                r.y / pixels + rect.y,
                r.width / pixels,
                r.height / pixels,
            )
        };
        let nodes = scene.nodes.iter().map(|n| n.id.as_str()).collect();
        let parts = screen.parts().filter_map(|part| {
            let (node, _) = Self::node_of(world, &nodes, part.entity)?;
            Some(UiPart {
                id: node.to_owned(),
                rect: place(part.rect),
                clip: place(part.clip),
                visible: part.visible,
                free: part.free,
            })
        });
        UiView {
            parts: parts.collect(),
            scale: screen.scale() / pixels,
        }
    }

    /// Runs the game's `Extract` for the editor's camera, with what clips show
    /// now.
    fn extract(
        &mut self,
        target: &RenderTarget,
        frame: &ViewportFrame<'_>,
    ) -> quasar_render_graph::OwnedSnapshot {
        let own = self.pose(frame.editor);
        let snapshot = self.extract_scene(target, frame);
        if let Some(app) = &mut self.app {
            for (entity, component, value) in own {
                let _ = quasar_reflect::reflect_set(app.world_mut(), entity, component, value);
            }
        }
        snapshot
    }

    /// Gives components the values that clips show, and returns their own.
    fn pose<'a>(&mut self, editor: &'a Editor) -> Vec<(Entity, &'a str, Value)> {
        let mut own = Vec::new();
        let Some(app) = &mut self.app else { return own };
        let world = app.world_mut();
        for (id, fields) in editor.posed() {
            let Some(entity) = self.entities.get(id).copied() else {
                continue;
            };
            let components = fields.keys().filter_map(|f| f.split('.').next());
            for component in components.collect::<std::collections::BTreeSet<_>>() {
                let Ok(value) = quasar_reflect::reflect_get(world, entity, component) else {
                    continue;
                };
                let shown = with_posed(Some(fields), component, &value);
                if quasar_reflect::reflect_set(world, entity, component, shown).is_ok() {
                    own.push((entity, component, value));
                }
            }
        }
        own
    }

    fn extract_scene(
        &mut self,
        target: &RenderTarget,
        frame: &ViewportFrame<'_>,
    ) -> quasar_render_graph::OwnedSnapshot {
        self.loading = false;
        let Some(app) = &mut self.app else {
            return Default::default();
        };
        let world = app.world_mut();
        if let (Some(time), Some(mut clock)) = (
            frame.time,
            world.get_resource_mut::<quasar_runtime::Clock>(),
        ) {
            clock.set_elapsed(std::time::Duration::from_secs_f64(time.max(0.0)));
        }
        Self::write_globals(world, frame.world, frame.editor.bones());
        let watched = frame.editor.animated().iter();
        let watched = watched.filter_map(|(id, since)| {
            let entity = self.entities.get(id)?;
            Some((*entity, since.seconds()))
        });
        world.insert_resource(PreviewAnimations(watched.collect()));
        // The UI fits the viewport as it fits the game's window.
        let (width, height) = target.size();
        let pixels = width as f32 / frame.view.rect.width.max(1.0);
        world.insert_resource(WindowSize {
            width,
            height,
            scale_factor: f64::from(pixels),
        });
        // What loads around the camera, loads around the editor's.
        world.insert_resource(PreviewEye {
            position: frame.view.eye,
            wait: frame.wait,
        });
        // Not that of the scene's own camera.
        let level = frame.editor.state().level.as_ref();
        let level = level.and_then(|id| self.entities.get(id));
        world.get_resource_or_init::<ViewedLevel>().instead =
            Some(level.map_or(InLevel::MAIN, |e| InLevel::new(*e)));
        world.resource_mut::<Extracted>().0 = Default::default();
        #[cfg(feature = "voxel")]
        let lent = crate::tools::voxel::world::Lent::to(frame.editor, world, &self.entities);
        #[cfg(feature = "terrain")]
        let show = |world: &mut World, lands: &mut _| {
            crate::tools::terrain::show(frame.editor, world, &self.entities, lands)
        };
        #[cfg(feature = "terrain")]
        let fresh = show(world, &mut self.lands);
        let _ = world.try_run_schedule(Extract);
        // A landscape that was only made now gets its changes too.
        #[cfg(feature = "terrain")]
        if fresh && show(world, &mut self.lands) {
            world.resource_mut::<Extracted>().0 = Default::default();
            let _ = world.try_run_schedule(Extract);
        }
        #[cfg(feature = "voxel")]
        {
            (self.loading, self.world_problem) = lent.back(world);
        }
        #[cfg(feature = "terrain")]
        {
            self.land_problem = crate::tools::terrain::problem(world, &self.entities);
        }
        self.bones = Self::read_bones(world, &self.entities);
        let selection = frame.editor.state().selection.iter();
        let limbs = selection.filter_map(|id| {
            let shapes = limb_shapes(world, *self.entities.get(id)?);
            let limb = |shape: LimbShape| Limb {
                at: Xform {
                    translation: shape.place.translation,
                    rotation: shape.place.rotation,
                    scale: [1.0; 3],
                },
                radius: shape.radius,
                length: shape.length,
            };
            let limbs: Vec<Limb> = shapes.into_iter().map(limb).collect();
            (!limbs.is_empty()).then(|| (id.clone(), limbs))
        });
        self.limbs = limbs.collect();
        if frame.view.mode == crate::ViewMode::TwoD {
            self.flat = Self::read_flat(world, frame.editor);
        }
        let mut snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        if frame.editor.state().hide_ui {
            snapshot.remove::<UiDrawing>();
        } else {
            self.ui = Self::read_ui(world, frame.editor, frame.view.rect, pixels);
        }
        snapshot
    }

    fn chosen(world: &World, e: Entity, shown: &BTreeMap<String, Xform>) -> Option<Affine3A> {
        let id = world.get::<SceneId>(e)?;
        shown.get(&id.0).map(affine)
    }
}

impl ViewportRenderer for GameViewport {
    fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        frame: &ViewportFrame<'_>,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        // The running game's own frame: everything it extracted, through
        // its own camera, or through the editor's.
        let play = &frame.editor.state().play;
        if play.mode != crate::PlayMode::Stopped
            && !play.process
            && let Some(slot) = &self.play
        {
            // Asks the play host, which looks into the same slot.
            let game = frame.editor.shows_game();
            self.ui = UiView::default();
            self.flat = FlatView::default();
            self.bones = Bones::new();
            self.limbs = Limbs::new();
            let mut slot = slot.lock();
            let Some(snapshot) = slot.as_mut() else {
                return Ok(Vec::new());
            };
            if game {
                snapshot.remove::<CameraOverride>();
            } else {
                snapshot.insert(frame.camera);
            }
            return self.composer.compose(gpu, target, &snapshot.view());
        }
        self.sync(frame.editor);
        self.move_ui(frame.ui);
        self.size_sprite(frame.size);
        self.turn_sun(&frame.camera);
        self.ui = UiView::default();
        self.flat = FlatView::default();
        // For a picture, go on until all of it is there.
        let mut round = 1;
        loop {
            let mut snapshot = self.extract(target, frame);
            snapshot.insert(frame.camera);
            let commands = self.composer.compose(gpu, target, &snapshot.view())?;
            self.loading |= self.composer.is_loading();
            if !frame.wait || !self.loading || round == LOADING_ROUNDS {
                return Ok(commands);
            }
            gpu.queue.submit(commands);
            round += 1;
        }
    }

    fn is_loading(&self) -> bool {
        self.loading
    }

    fn problem(&self) -> Option<&str> {
        #[cfg(feature = "voxel")]
        let problem = self.problem.as_deref().or(self.world_problem.as_deref());
        #[cfg(not(feature = "voxel"))]
        let problem = self.problem.as_deref();
        #[cfg(feature = "terrain")]
        let problem = problem.or(self.land_problem.as_deref());
        problem.or_else(|| self.composer.problems().last())
    }

    fn ui(&self) -> UiView {
        self.ui.clone()
    }

    fn flat(&self) -> FlatView {
        self.flat.clone()
    }

    fn bones(&self) -> Bones {
        self.bones.clone()
    }

    fn limbs(&self) -> Limbs {
        self.limbs.clone()
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.composer.release(gpu)
    }
}

/// Gives a prefab that is open by itself a sun to be seen in, as it will
/// stand in some scene that has one. One with its own sun, sky or camera is
/// shown as it is.
fn light_prefab(world: &mut World) -> Option<Entity> {
    let sun = |light: &Light| light.kind == LightKind::Directional;
    let lit = world.query::<&Light>().iter(world).any(sun)
        || world.query::<&Sky>().iter(world).next().is_some()
        || world.query::<&Camera>().iter(world).next().is_some();
    let light = Light {
        intensity: 1.5,
        shadows: false,
        ..Default::default()
    };
    (!lit).then(|| world.spawn(light).id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CameraState, ViewMode};
    use quasar_ui::Rect;

    /// The matrices put world points on the same pixels as the overlay.
    #[test]
    fn camera_override_matches_the_overlay_projection() {
        let rect = Rect::new(320.0, 80.0, 940.0, 620.0);
        for mode in [ViewMode::ThreeD, ViewMode::TwoD] {
            let camera = CameraState {
                mode,
                target: [1.0, 0.5, -2.0],
                yaw: 0.7,
                pitch: 0.45,
                distance: 9.0,
                ..Default::default()
            };
            let view = ViewCamera::new(&camera, rect);
            let size = (940, 620);
            let m = camera_override(&view, size).view_projection();
            for p in [
                [0.0, 0.0, 0.0],
                [2.0, 1.0, -3.0],
                [-4.0, 0.2, 1.5],
                [1.0, 0.5, -2.0],
            ] {
                let expected = view.project(p).expect("in front of the camera");
                let clip = m * Vec3::from_array(p).extend(1.0);
                assert!(clip.w > 0.0);
                let ndc = clip / clip.w;
                assert!((0.0..=1.0).contains(&ndc.z), "{mode:?} depth {}", ndc.z);
                let got = [
                    rect.x + (ndc.x * 0.5 + 0.5) * rect.width,
                    rect.y + (0.5 - ndc.y * 0.5) * rect.height,
                ];
                assert!(
                    (got[0] - expected[0]).abs() < 0.05 && (got[1] - expected[1]).abs() < 0.05,
                    "{mode:?} {p:?}: {got:?} vs {expected:?}"
                );
            }
        }
    }

    #[test]
    fn a_prefab_gets_a_sun_only_without_its_own_light() {
        let suns = |world: &mut World| {
            light_prefab(world);
            world.query::<&Light>().iter(world).count()
        };
        let lamp = Light {
            kind: LightKind::Point,
            ..Default::default()
        };
        let mut world = World::new();
        assert_eq!(suns(&mut world), 1);
        assert_eq!(suns(&mut world), 1);
        let mut world = World::new();
        world.spawn(lamp);
        assert_eq!(suns(&mut world), 2);
        let mut world = World::new();
        world.spawn(Camera::default());
        assert_eq!(suns(&mut world), 0);
    }
}
