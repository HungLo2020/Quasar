//! The viewport's own gestures: flying, selecting with a rectangle and
//! putting things down where the pointer is.
use super::*;
use crate::marks::{self, Marks};

/// World units a second that the camera flies at first.
const FLY_SPEED: f32 = 5.0;
/// How much faster it flies with Shift.
const FLY_FAST: f32 = 3.0;
/// How far the camera turns for each pixel, in radians.
const LOOK: f32 = 0.004;
/// How far the pointer moves before a press is a drag, in pixels.
const DRAG_START: f32 = 4.0;

/// Which way the keys fly the camera while the right mouse button is down,
/// each from -1 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlyKeys {
    pub right: f32,
    pub up: f32,
    pub forward: f32,
    pub fast: bool,
}

#[derive(Debug)]
pub(super) struct Fly {
    keys: FlyKeys,
    speed: f32,
}

impl Fly {
    /// Forgets the keys of the last flight.
    pub(super) fn stop(&mut self) {
        self.keys = FlyKeys::default();
    }
}

impl Default for Fly {
    fn default() -> Self {
        Self {
            keys: FlyKeys::default(),
            speed: FLY_SPEED,
        }
    }
}

impl Workbench {
    /// The camera is being flown: movement keys fly instead of being
    /// shortcuts.
    pub fn flying(&self) -> bool {
        matches!(self.drag, Some(Drag::Look { .. }))
    }

    /// The movement keys that are down (see [`Workbench::flying`]).
    pub fn set_fly_keys(&mut self, keys: FlyKeys) {
        self.fly.keys = keys;
    }

    /// The wheel changes how fast the camera flies.
    pub(super) fn change_fly_speed(&mut self, lines: f32) {
        let speed = self.fly.speed * 1.2_f32.powf(lines.clamp(-10.0, 10.0));
        self.fly.speed = speed.clamp(0.1, 1000.0);
        self.status = format!("Flying speed: {:.1} units a second", self.fly.speed);
    }

    /// Looks around with the pointer and flies with the keys; all of it is
    /// one `camera.set`.
    pub(super) fn continue_look(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        last: [f32; 2],
        dt: f32,
    ) {
        let mut camera = self.camera(editor);
        camera.look((last[0] - p[0]) * LOOK, (p[1] - last[1]) * LOOK);
        let keys = self.fly.keys;
        let step = self.fly.speed * if keys.fast { FLY_FAST } else { 1.0 } * dt.min(0.1);
        camera.fly(keys.right * step, 0.0, keys.forward * step);
        camera.target[1] += keys.up * step;
        if input.secondary.down {
            self.camera_preview = Some(camera);
            self.drag = Some(Drag::Look { last: p });
        } else {
            self.drag = None;
            self.camera_preview = None;
            if camera != editor.state().camera {
                self.perform_action(editor, EditorAction::CameraSet { camera });
            }
        }
    }

    /// Selects what is in the rectangle, or nothing after a mere click.
    pub(super) fn continue_box(
        &mut self,
        editor: &mut Editor,
        down: bool,
        start: [f32; 2],
        to: [f32; 2],
        additive: bool,
    ) {
        if down {
            self.drag = Some(Drag::Box {
                start,
                to,
                additive,
            });
            return;
        }
        self.drag = None;
        let click = (to[0] - start[0]).hypot(to[1] - start[1]) < DRAG_START;
        if click {
            if !editor.state().selection.is_empty() {
                self.perform_action(editor, view::click_action(None, additive));
            }
            return;
        }
        let Some(view) = self.view(editor) else {
            return;
        };
        let world = self.world(editor);
        let ids = Marks::new(editor, &view, &world, self.drawn.get()).inside(start, to);
        let mode = if additive {
            SelectMode::Add
        } else {
            SelectMode::Replace
        };
        self.perform_action(editor, EditorAction::Select { ids, mode });
    }

    /// The node a click at `p` picks.
    pub(super) fn pick(
        &self,
        editor: &Editor,
        view: &ViewCamera,
        world: &BTreeMap<String, Xform>,
        p: [f32; 2],
    ) -> Option<String> {
        Marks::new(editor, view, world, self.drawn.get()).pick(p)
    }

    /// Tells whether the viewport shows the scene as the game draws it
    /// (hosts that draw it); without that, every node gets a mark.
    pub fn set_drawn(&self, drawn: bool) {
        self.drawn.set(drawn);
    }

    /// What the viewport draws over the scene: outlines, marks, the gizmo
    /// and the gesture in progress.
    pub fn overlay_paint(
        &self,
        editor: &Editor,
        view: &ViewCamera,
        world: &BTreeMap<String, Xform>,
    ) -> Vec<ViewPaint> {
        let mut out = crate::outlines::paint(editor, view, world);
        let bare = self.bare(view, world);
        out.extend(Marks::new(editor, view, &bare, self.drawn.get()).paint());
        if view.mode == ViewMode::TwoD {
            let selection = &editor.state().selection;
            let scene = editor.live_scene().unwrap_or(editor.scene());
            out.extend(crate::flat::ranges(scene, view, world, selection));
            let over = self.over.as_deref().filter(|_| self.drag.is_none());
            let flat = self.flat_view.borrow();
            out.extend(flat.paint(view, selection, over, self.sizes(editor)));
        }
        if let Some(gizmo) = self.gizmo(editor, view, world) {
            out.extend(gizmo.paint(view, self.hot));
        }
        if let (Some(action), Some(p)) = (&self.preview, self.last_pointer) {
            out.extend(marks::readout(action, [p.x, p.y]));
        }
        let band = match (&self.drag, self.band) {
            (Some(Drag::Box { start, to, .. }), _) => Some((*start, *to)),
            (Some(Drag::Band { start, .. }), Some(to)) => Some((*start, to)),
            _ => None,
        };
        if let Some((start, to)) = band {
            out.extend(crate::flat::band(start, to));
        }
        out
    }

    /// Where a new thing goes: on what is in the middle of the view. Things
    /// that are everywhere go to the middle of the world.
    pub(super) fn middle(&self, editor: &Editor, kind: &crate::kinds::Kind) -> Option<[f32; 3]> {
        if kind.anywhere() {
            return None;
        }
        let view = self.view(editor)?;
        let r = view.rect;
        let p = [r.x + r.width / 2.0, r.y + r.height / 2.0];
        if view.mode == ViewMode::TwoD {
            return view::ground_point(&view, p);
        }
        let ray = view.ray(p);
        let world = self.world(editor);
        let near = crate::xform::length(crate::xform::sub(view.target, ray.0)) * 3.0;
        let hit = marks::meets(editor, &world, ray, &editor.state().hidden)
            .map(|(far, _)| crate::xform::add(ray.0, crate::xform::mul(ray.1, far)))
            .or_else(|| view::ground_point(&view, p))
            .filter(|at| crate::xform::length(crate::xform::sub(*at, ray.0)) <= near);
        let [x, y, z] = hit.unwrap_or(view.target);
        // Tidy numbers are easier to go on with.
        let tidy = |v: f32| (v * 4.0).round() / 4.0;
        Some([tidy(x), (y * 1000.0).round() / 1000.0, tidy(z)])
    }

    /// Where an asset let go at `p` goes: on what is there, standing on it
    /// in 3D, or else on the ground.
    pub(super) fn landing(
        &self,
        editor: &Editor,
        view: &ViewCamera,
        p: [f32; 2],
        path: &str,
    ) -> Option<[f32; 3]> {
        if view.mode == ViewMode::TwoD {
            return view::ground_point(view, p);
        }
        let ray = view.ray(p);
        let world = self.world(editor);
        let mut at = match marks::meets(editor, &world, ray, &editor.state().hidden) {
            Some((far, _)) => crate::xform::add(ray.0, crate::xform::mul(ray.1, far)),
            // Towards the horizon the ground is far away.
            None => view::ground_point(view, p).unwrap_or(view.target),
        };
        let gizmo = editor.state().gizmo;
        if gizmo.snap && gizmo.snap_translate > 0.0 {
            for i in [0, 2] {
                at[i] = (at[i] / gizmo.snap_translate).round() * gizmo.snap_translate;
            }
        }
        let low = match Placeable::of(path) {
            // A picture stands around its middle.
            Some(Placeable::Picture) => {
                let file = editor.assets_root().join(path);
                let (w, h) = crate::assets::picture_size(&file).unwrap_or((1, 1));
                -editor.pictures().size(w, h)[1] as f32 / 2.0
            }
            _ => editor.shapes().lowest(editor.assets_root(), path),
        };
        at[1] -= low;
        Some(at.map(|v| (v * 1000.0).round() / 1000.0))
    }
}
