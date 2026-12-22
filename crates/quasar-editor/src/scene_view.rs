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
use crate::view::ViewCamera;
use crate::xform::Xform;
use quasar_components::{GlobalTransform, Transform};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::{Affine3A, Mat4, Quat, Vec3};
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_graph::{CameraOverride, Composer};
use quasar_runtime::{App, Extract};
use quasar_scene::ecs::SceneId;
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

    /// Frees GPU resources (the window is closing).
    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let _ = gpu;
        Ok(())
    }
}

/// Makes a viewport renderer on the editor's GPU device.
pub type RendererFactory =
    Arc<dyn Fn(&Gpu) -> GraphicsResult<Box<dyn ViewportRenderer>> + Send + Sync>;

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
    /// Why the scene could not be instantiated, if it could not.
    problem: Option<String>,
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
            problem: None,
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
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let mut app = (self.make)();
        let world = app.world_mut();
        world.init_resource::<Extracted>();
        match quasar_scene::ecs::instantiate(
            world,
            scene,
            &quasar_scene::DirAssets(self.assets.clone()),
        ) {
            Ok(spawned) => {
                for id in &editor.state().hidden {
                    if let Some(e) = spawned.entities.get(id) {
                        world.entity_mut(*e).despawn();
                    }
                }
                self.problem = None;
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
    fn write_globals(world: &mut World, shown: &BTreeMap<String, Xform>) {
        let mut roots = world.query_filtered::<(Entity, &Transform, Option<&ChildOf>), ()>();
        let mut stack: Vec<(Entity, Affine3A)> = roots
            .iter(world)
            .filter(|(_, _, p)| p.is_none_or(|p| world.get::<Transform>(p.parent()).is_none()))
            .map(|(e, t, _)| (e, t.affine()))
            .collect();
        stack.sort_by_key(|(e, _)| std::cmp::Reverse(e.to_bits()));
        let mut stack: Vec<(Entity, Affine3A)> = stack
            .into_iter()
            .map(|(e, local)| (e, Self::chosen(world, e, shown).unwrap_or(local)))
            .collect();
        while let Some((entity, global)) = stack.pop() {
            if let Some(mut g) = world.get_mut::<GlobalTransform>(entity) {
                g.0 = global;
            }
            let Some(children) = world.get::<Children>(entity) else {
                continue;
            };
            let children: Vec<Entity> = children.iter().collect();
            for child in children.into_iter().rev() {
                if let Some(t) = world.get::<Transform>(child) {
                    let g = Self::chosen(world, child, shown).unwrap_or(global * t.affine());
                    stack.push((child, g));
                }
            }
        }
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
        let mut snapshot = match &mut self.app {
            Some(app) => {
                let world = app.world_mut();
                Self::write_globals(world, frame.world);
                world.resource_mut::<Extracted>().0 = Default::default();
                let _ = world.try_run_schedule(Extract);
                std::mem::take(&mut world.resource_mut::<Extracted>().0)
            }
            None => Default::default(),
        };
        snapshot.insert(frame.camera);
        let view = snapshot.view();
        self.composer.compose(gpu, target, &view)
    }

    fn problem(&self) -> Option<&str> {
        self.problem
            .as_deref()
            .or_else(|| self.composer.problems().last())
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.composer.release(gpu)
    }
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
}
