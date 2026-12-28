//! The viewport: where its nodes are, and what the pointer does in it, from
//! gizmos and flying to selecting with a rectangle and putting things down.
use super::*;
use crate::marks::{self, Marks};

/// World units a second that the camera flies at first.
const FLY_SPEED: f32 = 5.0;
/// How much faster it flies with Shift.
const FLY_FAST: f32 = 3.0;
/// How far the camera turns for each pixel, in radians.
const LOOK: f32 = 0.004;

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

#[derive(Clone, Debug)]
pub(super) enum Drag {
    Gizmo(GizmoDrag),
    Camera {
        pan: bool,
        start: [f32; 2],
        button: PointerButton,
    },
    /// Looking around and flying, from where the pointer was last.
    Look {
        last: [f32; 2],
    },
    /// Selecting with a rectangle.
    Box {
        start: [f32; 2],
        to: [f32; 2],
        additive: bool,
    },
    Asset {
        index: usize,
        start: [f32; 2],
        active: bool,
    },
    /// What is in a timeline.
    Keys(timeline::KeyDrag),
    /// Blocks of a plugin's panel, and their wires.
    Blocks(blocks::BlockDrag),
    /// A row of a tree in a plugin's panel.
    Branch(branches::BranchDrag),
    /// A row of the scene tree, and with it the selection.
    Rows(tree::RowDrag),
    /// A plugin tool gesture: pointer positions so far.
    Tool {
        points: Vec<[f32; 2]>,
        shift: bool,
        control: bool,
    },
    /// A part of the game's UI, and what a click without a move selects.
    Ui {
        drag: crate::ui_view::UiDrag,
        click: Option<String>,
    },
    /// Nodes in the 2D view, and what a click without a move selects.
    Move {
        drag: crate::flat::FlatMove,
        click: Option<String>,
    },
    /// A sprite's edges.
    Size(crate::flat::FlatDrag),
    /// A box around what to select, and what a click without a move does.
    Band {
        start: [f32; 2],
        additive: bool,
        click: Option<String>,
    },
}

pub(super) type WorldKey = ((u64, u64), Vec<String>, Option<String>, crate::posed::Poses);
pub(super) type SharedWorld = std::sync::Arc<BTreeMap<String, Xform>>;

fn apply_camera(cam: &mut CameraState, action: &EditorAction) {
    match *action {
        EditorAction::CameraOrbit { yaw, pitch } => cam.orbit(yaw, pitch),
        EditorAction::CameraPan { right, up } => cam.pan(right, up),
        EditorAction::CameraZoom { factor } => cam.zoom(factor),
        _ => {}
    }
}

/// The gizmo's settings, with snapping the other way round while Ctrl is held.
fn snapping(editor: &Editor, held: quasar_ui::Modifiers) -> crate::GizmoState {
    let mut gizmo = editor.state().gizmo;
    gizmo.snap ^= held.control;
    gizmo
}

/// The pointer over an edge or a corner of a UI part.
pub(super) fn edge_cursor(edges: crate::ui_view::UiEdges) -> CursorHint {
    match edges {
        [_, 0] => CursorHint::ResizeHorizontal,
        [0, _] => CursorHint::ResizeVertical,
        _ => CursorHint::Move,
    }
}

impl Workbench {
    /// The viewport's rectangle, when the viewport panel is showing.
    pub fn viewport_rect(&self) -> Option<Rect> {
        self.node_rect(self.parts.viewport?)
    }

    /// The gizmo handle under the pointer.
    pub fn hot(&self) -> Option<GizmoHandle> {
        self.hot
    }

    /// The camera the viewport shows: the editor's, or the one a camera
    /// drag in progress previews.
    pub fn camera(&self, editor: &Editor) -> CameraState {
        self.camera_preview.unwrap_or(editor.state().camera)
    }

    /// Where the game's on-screen UI was last drawn in the viewport.
    pub fn ui_view(&self) -> std::cell::Ref<'_, crate::ui_view::UiView> {
        self.ui_view.borrow()
    }

    /// Tells whether the viewport is still loading what it shows, so that
    /// the window goes on drawing (hosts that draw it).
    pub fn set_loading(&self, loading: bool) {
        self.loading.set(loading);
    }

    /// Tells where the bones are that nodes follow (hosts that draw the
    /// models). Returns whether they are elsewhere than before.
    pub fn set_bones(&self, editor: &Editor, bones: xform::Bones) -> bool {
        let new = bones != *editor.bones();
        *self.bones.borrow_mut() = new.then_some(bones);
        new
    }

    /// Tells which bodies figures have that can go limp (hosts that draw the
    /// models).
    pub fn set_limbs(&self, limbs: crate::outlines::Limbs) {
        *self.limbs.borrow_mut() = limbs;
    }

    /// Tells where the game's on-screen UI is (hosts that draw it).
    pub fn set_ui_view(&self, view: crate::ui_view::UiView) {
        *self.ui_view.borrow_mut() = view;
    }

    /// What a drag of a UI part in progress makes of it.
    pub fn ui_preview(&self) -> Option<&crate::ui_view::UiMove> {
        self.ui_preview.as_ref()
    }

    /// What a drag that sizes a sprite makes of it so far.
    pub fn size_preview(&self) -> Option<&crate::flat::FlatSize> {
        self.size_preview.as_ref()
    }

    /// Where flat things were last drawn in the 2D view.
    pub fn flat_view(&self) -> std::cell::Ref<'_, crate::flat::FlatView> {
        self.flat_view.borrow()
    }

    /// Tells where flat things are (hosts that draw them).
    pub fn set_flat_view(&self, view: crate::flat::FlatView) {
        *self.flat_view.borrow_mut() = view;
    }

    /// The gizmo of the selection. In the 2D view something flat is moved by
    /// itself, without arrows.
    pub(super) fn gizmo(
        &self,
        editor: &Editor,
        view: &ViewCamera,
        world: &BTreeMap<String, Xform>,
    ) -> Option<view::Gizmo> {
        let gizmo = view::Gizmo::for_editor(editor, view, world)?;
        let flat = view.mode == ViewMode::TwoD
            && gizmo.mode == GizmoMode::Move
            && (gizmo.ids.last()).is_some_and(|id| self.flat_view.borrow().has(id));
        (!flat).then_some(gizmo)
    }

    /// Whether the selected sprite has handles to size it.
    pub(super) fn sizes(&self, editor: &Editor) -> bool {
        let state = editor.state();
        state.play.mode == PlayMode::Stopped
            && state.gizmo.mode == GizmoMode::Move
            && state.camera.mode == ViewMode::TwoD
            && state.tool.is_none()
            && (state.primary()).is_some_and(|id| !state.locked.iter().any(|l| l == id))
    }

    pub(super) fn size_handle(
        &self,
        editor: &Editor,
        id: &str,
        p: [f32; 2],
    ) -> Option<crate::flat::FlatEdges> {
        let view = self.view(editor).filter(|_| self.sizes(editor))?;
        self.flat_view.borrow().handle(&view, id, p)
    }

    /// The shown nodes that have only a marker.
    fn bare(&self, view: &ViewCamera, world: &BTreeMap<String, Xform>) -> BTreeMap<String, Xform> {
        let mut bare = world.clone();
        if view.mode == ViewMode::TwoD {
            let flat = self.flat_view.borrow();
            let drawn = flat.ids();
            bare.retain(|id, _| !drawn.contains(id.as_str()));
        }
        bare
    }

    /// A press at `p` in the 2D view: takes a sprite's handle, or what is
    /// there, or starts a box.
    fn press_flat(&mut self, editor: &mut Editor, view: &ViewCamera, p: [f32; 2], additive: bool) {
        let world = self.world(editor);
        let state = editor.state();
        let primary = state.primary().map(str::to_owned);
        if !additive
            && let Some(id) = &primary
            && let Some(edges) = self.size_handle(editor, id, p)
        {
            let flat = self.flat_view.borrow();
            let drag = flat.begin_size(editor.scene(), id, edges, p);
            drop(flat);
            self.drag = drag.map(Drag::Size);
            return;
        }
        let marker = self.pick(editor, view, &self.bare(view, &world), p);
        let mut here: Vec<String> = marker.into_iter().collect();
        here.extend(
            (self.flat_view.borrow().at(view, &state.locked, p))
                .into_iter()
                .map(str::to_owned),
        );
        if additive {
            match here.into_iter().next() {
                Some(id) => self.perform_action(editor, view::click_action(Some(id), true)),
                None => {
                    self.drag = Some(Drag::Band {
                        start: p,
                        additive,
                        click: None,
                    })
                }
            }
            return;
        }
        let selected = here.iter().position(|id| state.selection.contains(id));
        let (taken, click) = if let Some(i) = selected {
            // What is selected moves from anywhere on it, also behind other
            // things. Another click goes to what is under it.
            let next = here[(i + 1) % here.len()].clone();
            let several = state.selection.len() > 1;
            let click = if several { here[0].clone() } else { next };
            (true, Some(click))
        } else {
            let top = here.first().cloned();
            let loose = top.as_ref().is_some_and(|id| {
                let flat = self.flat_view.borrow();
                !flat.has(id) || flat.loose(id)
            });
            (loose, top)
        };
        if !taken {
            self.drag = Some(Drag::Band {
                start: p,
                additive,
                click,
            });
            return;
        }
        let click = match selected {
            Some(_) => click,
            None => {
                self.perform_action(editor, view::click_action(click, false));
                None
            }
        };
        let state = editor.state();
        let locked = view::id_set(&state.locked);
        let free = |id: &&String| world.contains_key(*id) && !locked.contains(id.as_str());
        let ids = state.selection.iter().filter(free).cloned().collect();
        let drag = self.flat_view.borrow().begin_move(&world, ids, p);
        self.drag = drag.map(|drag| Drag::Move { drag, click });
    }

    /// A press at `p` on the game's on-screen UI, if it is on it.
    fn press_ui(&mut self, editor: &mut Editor, p: [f32; 2], additive: bool) -> bool {
        let (picked, drag) = {
            let ui = self.ui_view.borrow();
            let state = editor.state();
            let scene = editor.scene();
            let picked = ui.pick(p, &state.locked).map(str::to_owned);
            let primary =
                (state.primary()).filter(|id| !additive && !state.locked.iter().any(|l| l == id));
            let edges = primary.and_then(|id| Some((id, ui.handle(id, p)?)));
            let drag = if let Some((id, edges)) = edges {
                ui.begin(scene, id, edges, p)
            } else if picked.is_some() && !additive {
                // What is selected moves from anywhere on it, also where
                // something else is in front.
                (primary.filter(|id| ui.covers(id, p)))
                    .and_then(|id| ui.begin(scene, id, [0, 0], p))
                    .filter(crate::ui_view::UiDrag::moves)
                    .or_else(|| ui.begin(scene, picked.as_deref()?, [0, 0], p))
            } else {
                None
            };
            (picked.filter(|_| edges.is_none()), drag)
        };
        let Some(drag) = drag else {
            let Some(id) = picked else { return false };
            self.perform_action(editor, view::click_action(Some(id), additive));
            return true;
        };
        let mut click = picked;
        if click.as_deref() == Some(drag.id()) {
            let id = click.take();
            if editor.state().primary() != id.as_deref() {
                self.perform_action(editor, view::click_action(id, false));
            }
        }
        self.drag = Some(Drag::Ui { drag, click });
        true
    }

    /// The viewport camera for this frame.
    pub fn view(&self, editor: &Editor) -> Option<ViewCamera> {
        Some(ViewCamera::new(&self.camera(editor), self.viewport_rect()?))
    }

    /// Nodes as the viewport shows them, with a gizmo drag's preview.
    pub fn world(&self, editor: &Editor) -> std::sync::Arc<BTreeMap<String, Xform>> {
        let world = self.shown(editor);
        if let Some(size) = &self.size_preview
            && let Some(at) = world.get(&size.id)
        {
            let ids = Some(vec![size.id.clone()]);
            let delta = xform::sub(size.middle, at.translation);
            let to = EditorAction::Translate { ids, delta };
            return std::sync::Arc::new(view::preview(editor.scene(), editor.poses(), &world, &to));
        }
        match &self.preview {
            Some(action) => std::sync::Arc::new(view::preview(
                editor.scene(),
                editor.poses(),
                &world,
                action,
            )),
            None => world,
        }
    }

    /// The shown nodes' world transforms, computed once per scene change
    /// (hover, picking and drawing all ask for them every frame).
    pub(super) fn shown(&self, editor: &Editor) -> std::sync::Arc<BTreeMap<String, Xform>> {
        let state = editor.state();
        let key = (
            editor.scene_key(),
            state.hidden.clone(),
            state.level.clone(),
            editor.poses().clone(),
        );
        let mut cache = self.world_cache.borrow_mut();
        if let Some((k, world)) = cache.as_ref()
            && *k == key
        {
            return world.clone();
        }
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let world = std::sync::Arc::new(view::shown(
            scene,
            editor.poses(),
            &state.hidden,
            state.level.as_deref(),
        ));
        *cache = Some((key, world.clone()));
        world
    }

    /// What the viewport draws this frame (grid, markers, gizmo, and the
    /// active plugin tool's drawing).
    pub fn viewport_paint(&self, editor: &Editor) -> Option<(Rect, Vec<ViewPaint>)> {
        let view = self.view(editor)?;
        let world = self.world(editor);
        let mut paint = view::ground_grid(editor, &view);
        paint.extend(self.overlay_paint(editor, &view, &world));
        paint.extend(self.tool_paint(editor, &view));
        Some((view.rect, paint))
    }

    /// What plugin tools draw: each tool draws its active document, and
    /// the active tool also previews the gesture in progress, or the one
    /// that a click would make where the pointer is.
    pub fn tool_paint(&self, editor: &Editor, view: &ViewCamera) -> Vec<ViewPaint> {
        let gesture = match &self.drag {
            Some(Drag::Tool {
                points,
                shift,
                control,
            }) => self.tool_input(editor, points, *shift, *control),
            Some(_) => None,
            None => self
                .last_pointer
                .filter(|p| view.rect.contains(*p) && !plays_in_view(&editor.state().play))
                .and_then(|p| self.tool_input(editor, &[[p.x, p.y]], false, false)),
        };
        let active = editor.state().tool.as_deref();
        let mut out = Vec::new();
        for tool in &editor.plugins().tools {
            if let Some(draw) = &tool.paint {
                let input = gesture
                    .as_ref()
                    .filter(|_| active == Some(tool.id.as_str()));
                out.extend(draw(editor, view, input));
            }
        }
        out
    }

    /// A tool gesture's rays and ground points for window points.
    fn tool_input(
        &self,
        editor: &Editor,
        points: &[[f32; 2]],
        shift: bool,
        control: bool,
    ) -> Option<crate::plugin::ToolInput> {
        let view = self.view(editor)?;
        let first = *points.first()?;
        let dragged = points.iter().any(|p| view::dragged(first, *p));
        Some(crate::plugin::ToolInput {
            mode: view.mode,
            rays: points.iter().map(|p| view.ray(*p)).collect(),
            ground: points
                .iter()
                .map(|p| view::ground_point(&view, *p))
                .collect(),
            shift,
            control,
            dragged,
        })
    }

    pub(super) fn continue_drag(&mut self, editor: &mut Editor, input: &UiInput, dt: f32) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let Some(p) = self.pointer(input) else {
            return;
        };
        match drag {
            Drag::Gizmo(g) => self.continue_gizmo(editor, input, p, &g),
            Drag::Look { last } => self.continue_look(editor, input, p, last, dt),
            Drag::Box {
                start, additive, ..
            } => self.continue_box(editor, input.primary_down, start, p, additive),
            Drag::Rows(drag) => self.continue_rows(editor, input.primary_down, p, drag),
            Drag::Keys(drag) => self.continue_keys(editor, input.primary_down, p, drag),
            Drag::Blocks(drag) => self.continue_blocks(editor, input, p, drag),
            Drag::Branch(drag) => self.continue_branch(editor, input.primary_down, p, drag),
            Drag::Asset {
                index,
                start,
                active,
            } => {
                if input.primary_down {
                    if view::dragged(start, p) && !active {
                        self.drag = Some(Drag::Asset {
                            index,
                            start,
                            active: true,
                        });
                    }
                } else {
                    self.drag = None;
                    if active {
                        self.drop_asset(editor, index, p);
                    }
                }
            }
            Drag::Tool {
                points,
                shift,
                control,
            } => self.continue_tool(editor, input, p, points, (shift, control)),
            Drag::Ui { drag, click } => self.continue_ui(editor, input, p, &drag, click),
            Drag::Move { drag, click } => self.continue_move(editor, input, p, &drag, click),
            Drag::Size(drag) => self.continue_size(editor, input, p, &drag),
            Drag::Band {
                start,
                additive,
                click,
            } => self.continue_band(editor, input.primary_down, [start, p], additive, click),
            Drag::Camera { pan, start, button } => {
                self.continue_camera(editor, input, p, start, (pan, button))
            }
        }
    }

    /// Moves, turns or scales the selection with a handle.
    fn continue_gizmo(&mut self, editor: &mut Editor, input: &UiInput, p: [f32; 2], g: &GizmoDrag) {
        let Some(view) = self.view(editor) else {
            self.drag = None;
            return;
        };
        // Ctrl snaps, or doesn't when snapping is on.
        let gizmo = snapping(editor, input.active_modifiers());
        let action = g.action(&view, p, &gizmo);
        if input.primary_down {
            self.preview = action;
        } else {
            self.drag = None;
            self.preview = None;
            if let Some(action) = action {
                self.perform_action(editor, action);
            }
        }
    }

    /// Goes on with the gesture of a plugin's tool.
    fn continue_tool(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        mut points: Vec<[f32; 2]>,
        (shift, control): (bool, bool),
    ) {
        let last = *points.last().expect("a gesture starts with a point");
        if (p[0] - last[0]).hypot(p[1] - last[1]) >= 3.0 {
            points.push(p);
        }
        if input.primary_down {
            self.drag = Some(Drag::Tool {
                points,
                shift,
                control,
            });
        } else {
            self.drag = None;
            let request = (|| {
                let tool = editor.plugins().tool(editor.state().tool.as_deref()?)?;
                let gesture = tool.gesture.clone();
                let input = self.tool_input(editor, &points, shift, control)?;
                gesture(editor, &input)
            })();
            if let Some(request) = request {
                self.perform(editor, request);
            }
        }
    }

    /// Moves or resizes a part of the game's UI.
    fn continue_ui(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        drag: &crate::ui_view::UiDrag,
        click: Option<String>,
    ) {
        let to = drag.at(p, editor.state().gizmo.snap);
        if input.primary_down {
            self.ui_preview = to;
        } else {
            self.drag = None;
            self.ui_preview = None;
            if let Some(to) = to {
                self.perform_action(editor, drag.action(editor.scene(), &to));
            } else if click.is_some() && !drag.moved(p) {
                self.perform_action(editor, view::click_action(click, false));
            } else if drag.moved(p) && !drag.moves() {
                self.status = "its panel places it: give the panel the free layout, or \
                               drag the panel"
                    .into();
                self.generation += 1;
            }
        }
    }

    /// Moves nodes in the 2D view.
    fn continue_move(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        drag: &crate::flat::FlatMove,
        click: Option<String>,
    ) {
        let Some(view) = self.view(editor) else {
            self.drag = None;
            return;
        };
        let held = input.active_modifiers();
        let gizmo = snapping(editor, held);
        let action = drag.at(&view, p, &gizmo, held.shift);
        if input.primary_down {
            self.preview = action;
        } else {
            self.drag = None;
            self.preview = None;
            if let Some(action) = action {
                self.perform_action(editor, action);
            } else if click.is_some() && !drag.moved(p) {
                self.perform_action(editor, view::click_action(click, false));
            }
        }
    }

    /// Resizes a sprite by its edges.
    fn continue_size(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        drag: &crate::flat::FlatDrag,
    ) {
        let Some(view) = self.view(editor) else {
            self.drag = None;
            return;
        };
        let held = input.active_modifiers();
        let gizmo = snapping(editor, held);
        let to = drag.at(&view, p, &gizmo, held.shift, held.alt);
        if input.primary_down {
            self.size_preview = to;
        } else {
            self.drag = None;
            self.size_preview = None;
            if let Some(to) = to {
                self.perform_action(editor, drag.action(editor.scene(), &to));
            }
        }
    }

    /// Selects what is in the box, in the 2D view.
    fn continue_band(
        &mut self,
        editor: &mut Editor,
        down: bool,
        [start, p]: [[f32; 2]; 2],
        additive: bool,
        click: Option<String>,
    ) {
        let moved = crate::flat::moved(start, p);
        if down {
            self.band = moved.then_some(p);
            return;
        }
        self.drag = None;
        self.band = None;
        if !moved {
            if click.is_some() || !editor.state().selection.is_empty() {
                self.perform_action(editor, view::click_action(click, additive));
            }
            return;
        }
        let Some(view) = self.view(editor) else {
            return;
        };
        let world = self.shown(editor);
        let locked = &editor.state().locked;
        let mut ids = self.flat_view.borrow().inside(&view, locked, [start, p]);
        let within = |v: f32, i: usize| start[i].min(p[i]) <= v && v <= start[i].max(p[i]);
        for (id, at) in &self.bare(&view, &world) {
            let at = view.project(at.translation);
            if at.is_some_and(|at| within(at[0], 0) && within(at[1], 1)) && !locked.contains(id) {
                ids.push(id.clone());
            }
        }
        let mode = if additive {
            SelectMode::Add
        } else {
            SelectMode::Replace
        };
        self.perform_action(editor, EditorAction::Select { ids, mode });
    }

    /// Turns the camera or moves it sideways.
    fn continue_camera(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        p: [f32; 2],
        start: [f32; 2],
        (pan, button): (bool, PointerButton),
    ) {
        let height = self.viewport_rect().map_or(600.0, |r| r.height);
        let action = view::camera_drag(
            &editor.state().camera,
            [p[0] - start[0], p[1] - start[1]],
            height,
            pan,
        );
        if input.button(button).down {
            let mut cam = editor.state().camera;
            apply_camera(&mut cam, &action);
            self.camera_preview = Some(cam);
        } else {
            self.drag = None;
            self.camera_preview = None;
            if p != start {
                self.perform_action(editor, action);
            }
        }
    }

    /// Highlights the gizmo handle under the pointer.
    pub(super) fn hover(&mut self, editor: &Editor, input: &UiInput) {
        if matches!(self.drag, Some(Drag::Gizmo(_))) {
            return;
        }
        let hot = (|| {
            let view = self.view(editor)?;
            let p = self.pointer(input)?;
            if !view.rect.contains(Vec2::new(p[0], p[1])) || editor.state().selection.is_empty() {
                return None;
            }
            let world = self.shown(editor);
            self.gizmo(editor, &view, &world)?.hit(&view, p)
        })();
        self.hot = hot;
        self.over = (|| {
            let view = self.view(editor)?;
            let p = self.pointer(input)?;
            let state = editor.state();
            if hot.is_some()
                || view.mode != ViewMode::TwoD
                || state.tool.is_some()
                || self.context.is_some()
                || plays_in_view(&state.play)
                || !view.rect.contains(Vec2::new(p[0], p[1]))
                || self.ui_view.borrow().pick(p, &state.locked).is_some()
            {
                return None;
            }
            let flat = self.flat_view.borrow();
            let here = flat.at(&view, &state.locked, p);
            here.first().map(|id| (*id).to_owned())
        })();
    }

    pub(super) fn viewport_press(
        &mut self,
        editor: &mut Editor,
        button: PointerButton,
        local: Vec2,
        modifiers: quasar_ui::Modifiers,
    ) {
        let Some(view) = self.view(editor) else {
            return;
        };
        let p = [view.rect.x + local.x, view.rect.y + local.y];
        // The viewport is the game's screen: a click gives it the keyboard,
        // and picks nothing.
        if plays_in_view(&editor.state().play) {
            let play = editor.state().play;
            if play.mode == PlayMode::Playing && !play.focused {
                self.perform_action(editor, EditorAction::PlayFocus { focused: true });
            }
            return;
        }
        match button {
            PointerButton::Primary if modifiers.alt => {
                self.drag = Some(Drag::Camera {
                    pan: false,
                    start: p,
                    button,
                });
            }
            PointerButton::Primary if editor.state().tool.is_some() => {
                self.drag = Some(Drag::Tool {
                    points: vec![p],
                    shift: modifiers.shift,
                    control: modifiers.control,
                });
            }
            PointerButton::Primary => {
                let world = self.world(editor);
                if let Some(g) = self.gizmo(editor, &view, &world)
                    && let Some(handle) = g.hit(&view, p)
                {
                    self.drag = Some(Drag::Gizmo(g.begin(handle, p)));
                    return;
                }
                let additive = modifiers.shift || modifiers.control;
                if self.press_ui(editor, p, additive) {
                    return;
                }
                if view.mode == ViewMode::TwoD {
                    self.press_flat(editor, &view, p, additive);
                    return;
                }
                match self.pick(editor, &view, &world, p) {
                    Some(id) => {
                        self.perform_action(editor, view::click_action(Some(id), additive));
                    }
                    None => {
                        self.drag = Some(Drag::Box {
                            start: p,
                            to: p,
                            additive,
                        });
                    }
                }
            }
            PointerButton::Secondary if view.mode == ViewMode::ThreeD => {
                self.fly.stop();
                self.drag = Some(Drag::Look { last: p });
            }
            PointerButton::Secondary | PointerButton::Middle => {
                let pan = modifiers.shift;
                self.drag = Some(Drag::Camera {
                    pan,
                    start: p,
                    button,
                });
            }
            _ => {}
        }
    }

    /// The middle of the 2D view.
    pub(super) fn looked_at(editor: &Editor) -> Option<[f32; 3]> {
        let camera = &editor.state().camera;
        let flat = camera.mode == ViewMode::TwoD;
        flat.then(|| [camera.target[0], camera.target[1], 0.0])
    }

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
    fn continue_look(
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
    fn continue_box(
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
        if !view::dragged(start, to) {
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
    fn pick(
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
        let limbs = self.limbs.borrow();
        out.extend(crate::outlines::limbs(editor, view, world, &limbs));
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
            _ => editor.shapes().lowest(editor.assets(), path),
        };
        at[1] -= low;
        Some(at.map(|v| (v * 1000.0).round() / 1000.0))
    }
}
