//! Pictures of models, prefabs, materials, sprite sheets and tile maps for
//! the Assets panel (feature `gui`), drawn by the game's own renderer.
//!
//! Each asset is added to a small scene of its own, the way
//! `asset.instance` adds it, with a sun. One picture is worked on per frame,
//! so that a full folder does not hold up the window. The renderer is made
//! when there is something to draw and freed after the last picture.
use crate::assets::Placeable;
use crate::flat::FlatView;
use crate::scene_view::{RendererFactory, ViewportFrame, ViewportRenderer, camera_override};
use crate::view::ViewCamera;
use crate::xform::Xform;
use crate::{ActionRequest, CameraState, Editor, PlayMode, ViewMode};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_render_2d::{RenderState2D, Textures};
use quasar_scene::{AssetFiles, AssetResolver, Scene};
use quasar_ui::viewport_target::ViewportTarget;
use quasar_ui::{Rect, UiRenderer};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::SystemTime;
use vulkanic_gal::CommandBuffer;

/// How large a picture is in the Assets panel.
pub const SIZE: (f32, f32) = (76.0, 64.0);
/// Behind what is in the picture, for a renderer that leaves it open.
const BACKGROUND: [u8; 4] = [41, 46, 56, 255];
/// The node of the asset, and the space around it.
const NODE: &str = "it";
const ROOM: f32 = 1.08;
/// After so many frames a picture stays as it is, loaded or not.
const MOST_FRAMES: u32 = 600;
/// A scene with more nodes is a level: drawing it would take too long.
const MOST_NODES: usize = 200;

/// Whether the asset at `path` gets a picture from here. A scene does when
/// it turns out to be a prefab.
pub fn is_drawn(path: &str) -> bool {
    matches!(
        Placeable::of(path),
        Some(
            Placeable::Model
                | Placeable::Scene
                | Placeable::Material
                | Placeable::Sheet
                | Placeable::TileMap
        )
    )
}

struct Picture {
    /// When its file was changed last.
    changed: Option<SystemTime>,
    /// Another file changed that it may be made of.
    stale: bool,
    target: Option<ViewportTarget>,
}

/// The picture that is being made.
struct Job {
    id: u64,
    changed: Option<SystemTime>,
    target: ViewportTarget,
    camera: CameraState,
    at: Xform,
    /// Only the renderer knows how large it is (tile maps).
    unmeasured: bool,
    frames: u32,
}

/// See the module docs.
#[derive(Default)]
pub struct AssetPictures {
    factory: Option<RendererFactory>,
    renderer: Option<Box<dyn ViewportRenderer>>,
    /// The scene that the assets are added to, one after the other.
    studio: Option<Editor>,
    made: BTreeMap<u64, Picture>,
    job: Option<Job>,
}

/// What draws and shows the pictures.
pub struct Host<'a> {
    pub gpu: &'a Gpu,
    pub state: &'a mut RenderState2D,
    pub textures: &'a mut Textures,
    pub ui: &'a mut UiRenderer,
    /// Pixels to a unit.
    pub zoom: f32,
    /// Finish every picture now: it is for a screenshot.
    pub wait: bool,
}

impl AssetPictures {
    /// Draws with renderers from `factory`; without one there are no
    /// pictures.
    pub fn set_factory(&mut self, factory: Option<RendererFactory>) {
        self.factory = factory;
    }

    /// Files changed: what may look different is drawn again.
    pub fn files_changed(&mut self) {
        for picture in self.made.values_mut() {
            picture.stale = true;
        }
    }

    /// Whether there is more to draw.
    pub fn is_working(&self) -> bool {
        self.job.is_some() || self.renderer.is_some()
    }

    /// Goes on with the pictures of `wanted` (image IDs and asset paths).
    pub fn draw(
        &mut self,
        host: &mut Host<'_>,
        editor: &Editor,
        wanted: &[(u64, String)],
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        // The running game has the graphics card for itself.
        if editor.state().play.mode != PlayMode::Stopped {
            self.finish(host)?;
            return Ok(Vec::new());
        }
        loop {
            if self.job.is_none() {
                self.job = self.next(host, editor, wanted)?;
            }
            if self.job.is_none() {
                self.finish(host)?;
                return Ok(Vec::new());
            }
            let commands = match self.go_on(host) {
                Ok(commands) => commands,
                Err(e) => {
                    self.finish(host)?;
                    return Err(e);
                }
            };
            if !host.wait {
                return Ok(commands);
            }
            host.gpu.queue.submit(commands);
        }
    }

    /// Frees what is only needed while drawing.
    fn finish(&mut self, host: &mut Host<'_>) -> GraphicsResult<()> {
        if let Some(job) = self.job.take() {
            job.target.release(host.state, host.textures)?;
        }
        self.studio = None;
        self.free(host.gpu)
    }

    fn free(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.renderer
            .take()
            .map_or(Ok(()), |mut renderer| renderer.release(gpu))
    }

    /// Frees everything (before the device goes).
    pub fn release(
        &mut self,
        gpu: &Gpu,
        state: &mut RenderState2D,
        textures: &mut Textures,
    ) -> GraphicsResult<()> {
        let made = std::mem::take(&mut self.made).into_values();
        for target in made.filter_map(|p| p.target) {
            target.release(state, textures)?;
        }
        if let Some(job) = self.job.take() {
            job.target.release(state, textures)?;
        }
        self.free(gpu)
    }

    /// Starts on the next picture.
    fn next(
        &mut self,
        host: &mut Host<'_>,
        editor: &Editor,
        wanted: &[(u64, String)],
    ) -> GraphicsResult<Option<Job>> {
        let Some(factory) = self.factory.clone() else {
            return Ok(None);
        };
        for (id, path) in wanted {
            let file = editor.assets_root().join(path);
            let changed = || file.metadata().and_then(|m| m.modified()).ok();
            let changed = match self.made.get_mut(id) {
                Some(picture) if !picture.stale => continue,
                Some(picture) => {
                    let changed = changed();
                    picture.stale = false;
                    // A model is made of nothing else, mostly.
                    let alone = Placeable::of(path) == Some(Placeable::Model);
                    if alone && picture.changed == changed {
                        continue;
                    }
                    changed
                }
                None => changed(),
            };
            let Some((camera, at)) = self.pose(editor, path) else {
                // It keeps the name of its kind.
                host.ui.remove_texture(*id);
                let picture = Picture {
                    changed,
                    stale: false,
                    target: None,
                };
                let old = self.made.insert(*id, picture).and_then(|p| p.target);
                if let Some(old) = old {
                    old.release(host.state, host.textures)?;
                }
                continue;
            };
            if self.renderer.is_none() {
                match factory(host.gpu) {
                    Ok(renderer) => self.renderer = Some(renderer),
                    Err(e) => {
                        // The viewport says why.
                        self.factory = None;
                        return Err(e);
                    }
                }
            }
            // Twice as fine, for smooth edges.
            let rect = Rect::new(0.0, 0.0, SIZE.0, SIZE.1);
            let target =
                ViewportTarget::new(host.gpu, host.state, host.textures, rect, host.zoom * 2.0)?;
            return Ok(Some(Job {
                id: *id,
                changed,
                target,
                unmeasured: at.is_none(),
                camera,
                at: at.unwrap_or(Xform::IDENTITY),
                frames: 0,
            }));
        }
        Ok(None)
    }

    /// Puts the asset at `path` in the studio. Gives the camera to look at
    /// it with, and where it stands (`None` if only the renderer knows how
    /// large it is). `None` for what has nothing to see.
    fn pose(&mut self, editor: &Editor, path: &str) -> Option<(CameraState, Option<Xform>)> {
        let kind = Placeable::of(path)?;
        let assets = editor.assets();
        let mut flat = matches!(kind, Placeable::Sheet | Placeable::TileMap);
        if kind == Placeable::Scene {
            flat = prefab_is_flat(assets, path)?;
        }
        let studio = match &mut self.studio {
            Some(studio) => studio,
            none => {
                let schema = editor.schema().clone();
                none.insert(
                    Editor::new(Scene::new("asset pictures"), schema, editor.assets_root()).ok()?,
                )
            }
        };
        let mut perform = |action: &str, args| studio.perform(ActionRequest::new(action, args));
        for node in [NODE, "camera", "light", "fill", "sky", "lighting"] {
            let _ = perform("node.delete", json!({"ids": [node]}));
        }
        // A place of its own, for `Job::at` to stand in for.
        let args = json!({"path": path, "id": NODE, "at": [0, 0, 0]});
        perform("asset.instance", args).ok()?;
        // Its own parts of the scene; a game without one does without it.
        let mut put = |id: &str, component: &str, value, turn: [f32; 4]| {
            for command in [
                json!({"op": "add_node", "id": id}),
                json!({"op": "set_component", "id": id, "component": "Transform",
                    "value": {"rotation": turn}}),
                json!({"op": "set_component", "id": id, "component": component,
                    "value": value}),
            ] {
                let _ = perform("edit", command);
            }
        };
        // Only for its background and the light in the shadows.
        let camera = json!({"clear_color": [0.16, 0.18, 0.22, 1.0], "ambient": [0.42, 0.43, 0.46]});
        put("camera", "Camera", camera, [0.0, 0.0, 0.0, 1.0]);
        if !flat {
            // From the left, and a weak one so that the other side is not
            // all dark.
            put("light", "Light", json!({}), [-0.430, -0.135, -0.065, 0.890]);
            let fill = json!({"intensity": 0.4, "shadows": false});
            put("fill", "Light", fill, [-0.058, 0.809, 0.081, 0.579]);
        }
        // Something for metal to mirror.
        if kind == Placeable::Material {
            for node in ["sky", "lighting"] {
                let _ = perform("node.add", json!({"kind": node, "id": node}));
            }
        }
        let mode = if flat {
            ViewMode::TwoD
        } else {
            ViewMode::ThreeD
        };
        let camera = CameraState {
            mode,
            fov: 0.5,
            pitch: 0.4,
            height: 2.0,
            ..CameraState::default()
        };
        let node = studio.scene().node(NODE)?;
        let parts = studio.shapes().of(assets, node, &Xform::IDENTITY);
        match crate::shapes::bounds(&parts) {
            Some(bounds) => {
                let at = fitted(bounds, flat)?;
                let corners = parts
                    .iter()
                    .flat_map(|p| p.corners())
                    .map(|c| at.apply(c))
                    .collect::<Vec<_>>();
                Some((framed(camera, &corners), Some(at)))
            }
            None => flat.then_some((camera, None)),
        }
    }

    /// Draws the picture that is being made, once.
    fn go_on(&mut self, host: &mut Host<'_>) -> GraphicsResult<Vec<CommandBuffer>> {
        let (Some(job), Some(renderer), Some(studio)) =
            (&mut self.job, &mut self.renderer, &self.studio)
        else {
            return Ok(Vec::new());
        };
        let rect = Rect::new(0.0, 0.0, SIZE.0, SIZE.1);
        let view = ViewCamera::new(&job.camera, rect);
        let world = BTreeMap::from([(NODE.to_owned(), job.at)]);
        let frame = ViewportFrame {
            editor: studio,
            view: &view,
            camera: camera_override(&view, job.target.size()),
            world: &world,
            ui: None,
            size: None,
            wait: host.wait,
        };
        let target = job.target.target();
        let mut commands = vec![crate::gui::clear_target(host.gpu, target, BACKGROUND)];
        commands.extend(renderer.render(host.gpu, target, &frame)?);
        job.frames += 1;
        if renderer.is_loading() && job.frames < MOST_FRAMES {
            return Ok(commands);
        }
        let mut seen = true;
        if job.unmeasured {
            job.unmeasured = false;
            match measured(&renderer.flat()) {
                Some((at, corners)) => {
                    job.at = at;
                    job.camera = framed(job.camera, &corners);
                    return Ok(commands);
                }
                None => seen = false,
            }
        }
        let job = self.job.take().expect("under way");
        let target = if seen {
            host.ui.set_texture(job.id, job.target.texture());
            Some(job.target)
        } else {
            host.ui.remove_texture(job.id);
            job.target.release(host.state, host.textures)?;
            None
        };
        let picture = Picture {
            changed: job.changed,
            stale: false,
            target,
        };
        let old = self.made.insert(job.id, picture);
        if let Some(old) = old.and_then(|p| p.target) {
            old.release(host.state, host.textures)?;
        }
        Ok(commands)
    }
}

/// Whether the scene at `path` is seen from the front, as 2D things are.
/// `None` for one that is no prefab: a level, or without anything to see.
fn prefab_is_flat(files: &AssetFiles, path: &str) -> Option<bool> {
    let nodes = files.scene(path).ok()?.flatten(files).ok()?;
    let has = |names: &[&str]| {
        let mut all = nodes.iter().flat_map(|n| n.components.keys());
        all.any(|name| names.contains(&name.as_str()))
    };
    if nodes.len() > MOST_NODES || has(&["Camera"]) {
        return None;
    }
    if has(&["Mesh"]) {
        return Some(false);
    }
    has(&["Sprite", "TileMap", "Text"]).then_some(true)
}

/// Puts what fills `bounds` in the middle, two units large, whatever size
/// it was made in.
fn fitted((low, high): ([f32; 3], [f32; 3]), flat: bool) -> Option<Xform> {
    let size = (0..3).map(|i| high[i] - low[i]).fold(0.0, f32::max);
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    let scale = 2.0 / size;
    let middle: [f32; 3] = std::array::from_fn(|i| (low[i] + high[i]) / -2.0 * scale);
    Some(Xform {
        // Flat things keep their order from back to front.
        translation: [middle[0], middle[1], if flat { 0.0 } else { middle[2] }],
        scale: [scale; 3],
        ..Xform::IDENTITY
    })
}

/// `camera` so near that `corners` just fit.
fn framed(mut camera: CameraState, corners: &[[f32; 3]]) -> CameraState {
    let rect = Rect::new(0.0, 0.0, SIZE.0, SIZE.1);
    // Nearer, the front grows faster than the back: a few rounds.
    for _ in 0..6 {
        let view = ViewCamera::new(&camera, rect);
        let part = corners.iter().filter_map(|c| view.project(*c));
        let part = part.map(|[x, y]| {
            let x = (x / SIZE.0 - 0.5).abs() * 2.0;
            x.max((y / SIZE.1 - 0.5).abs() * 2.0)
        });
        let filled = part.fold(0.0, f32::max) * ROOM;
        if filled > 0.0 {
            camera.distance = (camera.distance * filled).clamp(2.0, 100.0);
            camera.height *= filled;
        }
    }
    camera
}

/// Where to put what was drawn, and the corners it has there.
fn measured(drawn: &FlatView) -> Option<(Xform, Vec<[f32; 3]>)> {
    let corners = || drawn.parts.iter().flat_map(|p| p.corners);
    let ends = |i: usize| {
        let along = corners().map(move |c| c[i]);
        along.fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)))
    };
    let ((left, right), (bottom, top)) = (ends(0), ends(1));
    let at = fitted(([left, bottom, 0.0], [right, top, 0.0]), true)?;
    Some((at, corners().map(|c| at.apply(c)).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn things_of_any_size_fill_their_picture() {
        for (low, high) in [
            ([-0.01, 0.0, -0.01], [0.01, 0.05, 0.01]),
            ([0.0, 0.0, 0.0], [900.0, 20.0, 300.0]),
        ] {
            let at = fitted((low, high), false).unwrap();
            let corners: Vec<_> = (0..8)
                .map(|i| std::array::from_fn(|k| if i >> k & 1 == 0 { low[k] } else { high[k] }))
                .map(|c| at.apply(c))
                .collect();
            for mode in [ViewMode::ThreeD, ViewMode::TwoD] {
                let camera = CameraState {
                    mode,
                    ..CameraState::default()
                };
                let camera = framed(camera, &corners);
                let view = ViewCamera::new(&camera, Rect::new(0.0, 0.0, SIZE.0, SIZE.1));
                let filled = (corners.iter())
                    .map(|c| view.project(*c).expect("in front"))
                    .map(|[x, y]| {
                        let x = (x / SIZE.0 - 0.5).abs() * 2.0;
                        x.max((y / SIZE.1 - 0.5).abs() * 2.0)
                    })
                    .fold(0.0, f32::max);
                assert!((0.85..=1.0).contains(&filled), "{mode:?} {filled}");
            }
        }
        assert!(fitted(([0.0; 3], [0.0; 3]), false).is_none());
    }

    #[test]
    fn levels_are_no_prefabs() {
        let folder = tempfile::tempdir().unwrap();
        let scene = |name: &str, components: serde_json::Value| {
            let mut scene = Scene::new(name);
            scene.nodes.push(quasar_scene::Node {
                id: "a".into(),
                components: serde_json::from_value(components).unwrap(),
                ..Default::default()
            });
            let file = format!("{name}.scene.json");
            std::fs::write(folder.path().join(&file), scene.to_text()).unwrap();
            prefab_is_flat(&AssetFiles::folder(folder.path()), &file)
        };
        assert_eq!(scene("crate", json!({"Mesh": {}})), Some(false));
        assert_eq!(scene("coin", json!({"Sprite": {}})), Some(true));
        assert_eq!(scene("level", json!({"Mesh": {}, "Camera": {}})), None);
        assert_eq!(scene("rules", json!({"Rules": {}})), None);
    }
}
