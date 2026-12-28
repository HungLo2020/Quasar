//! The viewport without a GPU: the camera's projection, picking, the grid,
//! node markers and transform gizmos.
//!
//! Everything the viewport shows is described here as a [`ViewPaint`] list
//! that the window draws (or a test reads), and every gesture on it ends
//! as one [`EditorAction`]: clicking selects with `select`, dragging a
//! gizmo handle gives one `transform.translate`, `transform.rotate` or
//! `transform.scale` on release (the drag itself only previews), and
//! orbiting, panning and zooming are `camera.*` actions. A person dragging
//! a handle and an agent sending the same action end with the same scene.
use crate::Editor;
use crate::action::{EditorAction, SelectMode};
use crate::posed::Poses;
use crate::state::{CameraState, GizmoMode, GizmoSpace, GizmoState, ViewMode};
use crate::xform::{self, V3, Xform};
use quasar_scene::Scene;
use quasar_ui::Rect;
use std::collections::BTreeMap;

/// An RGBA colour.
pub type Rgba = [u8; 4];

pub const AXIS_COLORS: [Rgba; 3] = [[235, 80, 80, 255], [120, 210, 90, 255], [80, 140, 240, 255]];
pub const HOT: Rgba = [255, 220, 90, 255];
pub const GRID_MINOR: Rgba = [44, 48, 58, 255];
pub const GRID_MAJOR: Rgba = [62, 68, 82, 255];
pub const MARKER: Rgba = [120, 200, 255, 255];
/// The squares at the edges of a selected UI part.
pub const HANDLE: Rgba = [255, 236, 200, 255];
pub const SELECTED: Rgba = [255, 176, 60, 255];
pub const LINK: Rgba = [90, 110, 140, 255];
pub const LABEL: Rgba = [205, 215, 230, 255];
pub const BACKGROUND: Rgba = [30, 33, 40, 255];

/// Pixels within which a click picks a marker.
pub const PICK_RADIUS: f32 = 12.0;
/// On-screen length of gizmo axes, in pixels.
pub const GIZMO_PIXELS: f32 = 90.0;

/// One thing to draw in the viewport, in window pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewPaint {
    Line {
        a: [f32; 2],
        b: [f32; 2],
        width: f32,
        color: Rgba,
    },
    Polyline {
        points: Vec<[f32; 2]>,
        width: f32,
        color: Rgba,
    },
    /// A filled square marker centred on `at`.
    Marker {
        at: [f32; 2],
        size: f32,
        color: Rgba,
    },
    /// An icon of `quasar-icons` centred on `at`, `size` pixels square.
    Icon {
        at: [f32; 2],
        name: &'static str,
        size: f32,
        color: Rgba,
    },
    Text {
        at: [f32; 2],
        text: String,
        color: Rgba,
    },
    /// A filled rectangle from `min` to `max` (use a translucent colour
    /// for overlays).
    Rect {
        min: [f32; 2],
        max: [f32; 2],
        color: Rgba,
    },
    /// The `source` rectangle (x, y, width, height in pixels) of a PNG
    /// file, stretched over `min`..`max` and multiplied by `tint`. The
    /// window loads each file once; a file it cannot read draws nothing.
    Image {
        file: std::path::PathBuf,
        source: [f32; 4],
        min: [f32; 2],
        max: [f32; 2],
        tint: Rgba,
        flip: ImageFlip,
    },
    /// A solid, lit box in world space from `min` to `max` (a voxel
    /// block, say). The window draws it on the GPU with depth, under the
    /// 2D overlay; a viewport without a GPU leaves it out.
    Solid {
        min: [f32; 3],
        max: [f32; 3],
        color: Rgba,
    },
    /// Triangles in world space, drawn like [`Solid`](Self::Solid) boxes but
    /// without light. The window keeps them on the GPU as long as the same
    /// ones are painted.
    Surface(std::sync::Arc<Surface>),
}

/// See [`ViewPaint::Surface`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Surface {
    /// Three for each triangle, with their colors.
    pub corners: Vec<([f32; 3], Rgba)>,
}

impl Surface {
    pub fn add(&mut self, triangle: [impl Into<[f32; 3]>; 3], color: Rgba) {
        self.corners.extend(triangle.map(|at| (at.into(), color)));
    }
}

/// How a [`ViewPaint::Image`] is mirrored: `transpose` swaps its axes
/// first (Tiled's diagonal flag), then `x` and `y` mirror it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageFlip {
    pub x: bool,
    pub y: bool,
    pub transpose: bool,
}

/// The viewport camera for one frame: [`CameraState`] fitted to a
/// rectangle of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewCamera {
    pub rect: Rect,
    pub mode: ViewMode,
    pub eye: V3,
    pub target: V3,
    pub forward: V3,
    pub right: V3,
    pub up: V3,
    /// 3D: pixels per unit at depth 1. 2D: pixels per world unit.
    pub focal: f32,
}

const NEAR: f32 = 0.05;

impl ViewCamera {
    pub fn new(camera: &CameraState, rect: Rect) -> Self {
        let h = rect.height.max(1.0);
        match camera.mode {
            ViewMode::ThreeD => {
                let eye = camera.eye();
                let forward = xform::normalize(xform::sub(camera.target, eye));
                let mut right = xform::normalize(xform::cross(forward, [0.0, 1.0, 0.0]));
                if xform::length(right) < 0.5 {
                    let (s, c) = camera.yaw.sin_cos();
                    right = [c, 0.0, -s];
                }
                let up = xform::cross(right, forward);
                Self {
                    rect,
                    mode: camera.mode,
                    eye,
                    target: camera.target,
                    forward,
                    right,
                    up,
                    focal: (h / 2.0) / (camera.fov.clamp(0.05, 3.0) / 2.0).tan(),
                }
            }
            ViewMode::TwoD => Self {
                rect,
                mode: camera.mode,
                eye: xform::add(camera.target, [0.0, 0.0, 1000.0]),
                target: camera.target,
                forward: [0.0, 0.0, -1.0],
                right: [1.0, 0.0, 0.0],
                up: [0.0, 1.0, 0.0],
                focal: h / camera.height.max(1e-3),
            },
        }
    }

    fn centre(&self) -> [f32; 2] {
        [
            self.rect.x + self.rect.width / 2.0,
            self.rect.y + self.rect.height / 2.0,
        ]
    }

    /// Camera-space coordinates (right, up, depth) of a world point.
    pub fn to_camera(&self, p: V3) -> V3 {
        let v = match self.mode {
            ViewMode::ThreeD => xform::sub(p, self.eye),
            ViewMode::TwoD => xform::sub(p, self.target),
        };
        [
            xform::dot(v, self.right),
            xform::dot(v, self.up),
            xform::dot(v, self.forward),
        ]
    }

    fn camera_to_screen(&self, c: V3) -> Option<[f32; 2]> {
        let [cx, cy] = self.centre();
        match self.mode {
            ViewMode::ThreeD => (c[2] > NEAR)
                .then(|| [cx + c[0] / c[2] * self.focal, cy - c[1] / c[2] * self.focal]),
            ViewMode::TwoD => Some([cx + c[0] * self.focal, cy - c[1] * self.focal]),
        }
    }

    /// Where a world point appears (window pixels), or `None` behind the
    /// camera.
    pub fn project(&self, p: V3) -> Option<[f32; 2]> {
        self.camera_to_screen(self.to_camera(p))
    }

    /// Depth of a point along the view (larger is farther).
    pub fn depth(&self, p: V3) -> f32 {
        self.to_camera(p)[2]
    }

    /// The world segment `a`..`b` on screen: the part of it in front of the
    /// camera and in or close to the viewport. Next to the camera a line
    /// can be millions of pixels long, more than graphics cards draw right.
    pub fn project_segment(&self, a: V3, b: V3) -> Option<([f32; 2], [f32; 2])> {
        let (mut ca, mut cb) = (self.to_camera(a), self.to_camera(b));
        if self.mode == ViewMode::ThreeD {
            if ca[2] <= NEAR && cb[2] <= NEAR {
                return None;
            }
            let clip = |p: V3, q: V3| {
                let t = (NEAR * 1.01 - p[2]) / (q[2] - p[2]);
                xform::add(p, xform::mul(xform::sub(q, p), t))
            };
            if ca[2] <= NEAR {
                ca = clip(ca, cb);
            } else if cb[2] <= NEAR {
                cb = clip(cb, ca);
            }
        }
        self.clip(self.camera_to_screen(ca)?, self.camera_to_screen(cb)?)
    }

    /// The part of a line that is less than a viewport away from the
    /// viewport.
    fn clip(&self, a: [f32; 2], b: [f32; 2]) -> Option<([f32; 2], [f32; 2])> {
        let r = self.rect;
        let (start, size) = ([r.x, r.y], [r.width.max(1.0), r.height.max(1.0)]);
        let (mut from, mut to) = (0.0_f64, 1.0_f64);
        for i in 0..2 {
            let (at, along) = (f64::from(a[i]), f64::from(b[i]) - f64::from(a[i]));
            let low = f64::from(start[i] - size[i]);
            let high = f64::from(start[i] + size[i] * 2.0);
            if along == 0.0 {
                if at < low || at > high {
                    return None;
                }
                continue;
            }
            let (one, other) = ((low - at) / along, (high - at) / along);
            from = from.max(one.min(other));
            to = to.min(one.max(other));
        }
        let point = |t: f64| {
            let part =
                |i: usize| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t) as f32;
            [part(0), part(1)]
        };
        let (first, last) = if from > 0.0 {
            (point(from), to)
        } else {
            (a, to)
        };
        (from <= to).then(|| (first, if last < 1.0 { point(last) } else { b }))
    }

    /// The world ray under a window pixel: origin and unit direction.
    pub fn ray(&self, s: [f32; 2]) -> (V3, V3) {
        let [cx, cy] = self.centre();
        let (x, y) = ((s[0] - cx) / self.focal, (cy - s[1]) / self.focal);
        match self.mode {
            ViewMode::ThreeD => {
                let d = xform::add(
                    self.forward,
                    xform::add(xform::mul(self.right, x), xform::mul(self.up, y)),
                );
                (self.eye, xform::normalize(d))
            }
            ViewMode::TwoD => {
                let o = xform::add(
                    self.target,
                    xform::add(xform::mul(self.right, x), xform::mul(self.up, y)),
                );
                (xform::add(o, [0.0, 0.0, 1000.0]), self.forward)
            }
        }
    }

    /// Pixels one world unit covers at `p`.
    pub fn pixels_per_unit(&self, p: V3) -> f32 {
        match self.mode {
            ViewMode::ThreeD => self.focal / self.depth(p).max(NEAR),
            ViewMode::TwoD => self.focal,
        }
    }

    /// Grid lines: the XZ plane in 3D, the XY plane in 2D, with major
    /// lines every tenth step and the two axes coloured.
    pub fn grid(&self) -> Vec<ViewPaint> {
        let span = match self.mode {
            ViewMode::ThreeD => xform::length(xform::sub(self.eye, self.target)) * 2.0,
            ViewMode::TwoD => self.rect.height.max(self.rect.width) / self.focal,
        }
        .max(1e-3);
        let step = 10f32.powf((span / 10.0).log10().floor());
        let count = ((span / step).ceil() as i32 + 2).min(200);
        let (u, v, a, b) = match self.mode {
            ViewMode::ThreeD => (0, 2, 0, 2),
            ViewMode::TwoD => (0, 1, 0, 1),
        };
        let base = [
            (self.target[u] / step).round() as i32,
            (self.target[v] / step).round() as i32,
        ];
        let mut out = Vec::new();
        let point = |s: f32, t: f32| {
            let mut p = [0.0; 3];
            p[a] = s;
            p[b] = t;
            p
        };
        for axis in 0..2 {
            for k in -count..=count {
                let i = base[axis] + k;
                let fixed = i as f32 * step;
                let lo = (base[1 - axis] - count) as f32 * step;
                let hi = (base[1 - axis] + count) as f32 * step;
                let (p, q) = if axis == 0 {
                    (point(fixed, lo), point(fixed, hi))
                } else {
                    (point(lo, fixed), point(hi, fixed))
                };
                let Some((sa, sb)) = self.project_segment(p, q) else {
                    continue;
                };
                // The line through 0 along the other axis is that axis.
                let color = if i == 0 {
                    let along = if axis == 0 { b } else { a };
                    let mut c = AXIS_COLORS[along];
                    c[3] = 200;
                    c
                } else if i % 10 == 0 {
                    GRID_MAJOR
                } else {
                    GRID_MINOR
                };
                out.push(ViewPaint::Line {
                    a: sa,
                    b: sb,
                    width: 1.0,
                    color,
                });
            }
        }
        out
    }
}

/// The grid under `editor`'s scene. A block world has none: its ground
/// shows where things are, and the grid would lie over it.
pub fn ground_grid(editor: &Editor, view: &ViewCamera) -> Vec<ViewPaint> {
    let blocks = |n: &quasar_scene::Node| n.components.contains_key("VoxelWorld");
    if view.mode == ViewMode::ThreeD && editor.scene().nodes.iter().any(blocks) {
        return Vec::new();
    }
    view.grid()
}

/// The levels of a scene, by the nodes that have the `Level` component, with
/// their names.
pub fn levels(scene: &Scene) -> Vec<(&str, &str)> {
    let nodes = scene.nodes.iter();
    let all = nodes.filter_map(|n| Some((n, n.components.get(LEVEL)?)));
    all.map(|(n, level)| {
        let name = level["name"].as_str().filter(|n| !n.is_empty());
        (n.id.as_str(), name.unwrap_or(&n.id))
    })
    .collect()
}

const LEVEL: &str = "Level";

/// The node of the level that a node is in; none is the main one.
pub fn level_of(scene: &Scene, id: &str) -> Option<String> {
    let index = xform::node_index(scene);
    find_level(|id| index.get(id).copied(), id, scene.nodes.len()).map(str::to_owned)
}

/// Takes at most `most` steps up, should the nodes go round in a circle.
fn find_level<'a>(
    node: impl Fn(&str) -> Option<&'a quasar_scene::Node>,
    id: &str,
    most: usize,
) -> Option<&'a str> {
    let mut next = node(id);
    for _ in 0..most {
        let node_now = next?;
        if node_now.components.contains_key(LEVEL) {
            return Some(&node_now.id);
        }
        next = node(node_now.parent.as_deref()?);
    }
    None
}

/// Nodes the viewport shows: those with a `Transform` in the level at hand,
/// by world transform. A `hidden` node hides what is below it too.
pub fn shown(
    scene: &Scene,
    poses: &Poses,
    hidden: &[String],
    level: Option<&str>,
) -> BTreeMap<String, Xform> {
    let mut world = xform::world_transforms_on(scene, poses);
    let index = xform::node_index(scene);
    if !levels(scene).is_empty() {
        let node = |id: &str| index.get(id).copied();
        world.retain(|id, _| find_level(node, id, scene.nodes.len()) == level);
    }
    let hidden = id_set(hidden);
    let is_hidden = |id: &str| {
        let mut above = Some(id);
        // At most as far up as there are nodes, should parents go in a circle.
        for _ in 0..scene.nodes.len() {
            let Some(id) = above.filter(|_| !hidden.is_empty()) else {
                return false;
            };
            if hidden.contains(id) {
                return true;
            }
            above = index.get(id).and_then(|n| n.parent.as_deref());
        }
        false
    };
    world.retain(|id, _| {
        index
            .get(id.as_str())
            .is_some_and(|n| n.components.contains_key(xform::TRANSFORM))
            && !is_hidden(id)
    });
    world
}

/// The selection action for a click: `select` (replace, or toggle with
/// Shift / Ctrl), or `select.none` on empty space.
pub fn click_action(picked: Option<String>, additive: bool) -> EditorAction {
    match (picked, additive) {
        (Some(id), add) => EditorAction::Select {
            ids: vec![id],
            mode: if add {
                SelectMode::Toggle
            } else {
                SelectMode::Replace
            },
        },
        (None, true) => EditorAction::Select {
            ids: Vec::new(),
            mode: SelectMode::Add,
        },
        (None, false) => EditorAction::SelectNone {},
    }
}

/// Names beside marks. The last win: one that would lie over another moves
/// down a line or two, else is left out.
pub(crate) fn labels(labels: Vec<([f32; 2], String, bool)>, out: &mut Vec<ViewPaint>) {
    let mut placed: Vec<[f32; 4]> = Vec::new();
    let mut shown = Vec::new();
    for (at, text, selected) in labels.into_iter().rev().take(MAX_LABELS) {
        let w = text.chars().count() as f32 * LABEL_CHAR + 4.0;
        let spot = (0..3)
            .map(|k| [at[0] + 10.0, at[1] - 4.0 + k as f32 * LABEL_LINE])
            .find(|p| {
                let rect = [p[0], p[1] - LABEL_LINE + 2.0, w, LABEL_LINE];
                !placed.iter().any(|o| overlaps(o, &rect))
            });
        let Some(spot) = spot.or(selected.then_some([at[0] + 10.0, at[1] - 4.0])) else {
            continue;
        };
        placed.push([spot[0], spot[1] - LABEL_LINE + 2.0, w, LABEL_LINE]);
        shown.extend(tag(spot, &text, if selected { SELECTED } else { LABEL }));
    }
    // Far labels first, so near ones draw on top (each backing before its
    // text).
    for pair in shown.rchunks(2) {
        out.extend(pair.iter().cloned());
    }
}

/// A name on a dark back at `at`, which is the top left of its text.
pub(crate) fn tag(at: [f32; 2], text: &str, color: Rgba) -> [ViewPaint; 2] {
    let wide = text.chars().count() as f32 * LABEL_CHAR + 4.0;
    [
        ViewPaint::Rect {
            min: [at[0] - 2.0, at[1] - 2.0],
            max: [at[0] + wide - 2.0, at[1] + 9.0],
            color: [12, 14, 18, 150],
        },
        ViewPaint::Text {
            at,
            text: text.to_owned(),
            color,
        },
    ]
}

/// Approximate size of a marker label's characters and line (the view's
/// small font), for keeping labels apart.
const LABEL_CHAR: f32 = 6.0;
const LABEL_LINE: f32 = 13.0;
/// How many nodes, nearest first, may have a label: more would hide the scene.
const MAX_LABELS: usize = 400;

/// The ids to look up many times.
pub(crate) fn id_set(ids: &[String]) -> std::collections::HashSet<&str> {
    ids.iter().map(String::as_str).collect()
}

fn overlaps(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// A gizmo handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoHandle {
    /// Along (move, scale) or about (rotate) one axis.
    Axis(usize),
    /// Move in the plane whose normal is this axis.
    Plane(usize),
    /// Move in the view plane, scale uniformly, or rotate about the view
    /// direction.
    Free,
}

/// The gizmo of the selection, placed for one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Gizmo {
    pub mode: GizmoMode,
    /// The primary selection's world position.
    pub origin: V3,
    /// Unit axes (world or the node's own).
    pub axes: [V3; 3],
    /// World length of an axis handle ([`GIZMO_PIXELS`] on screen).
    pub length: f32,
    /// The nodes it moves (the selection).
    pub ids: Vec<String>,
}

const RING_SEGMENTS: usize = 48;

impl Gizmo {
    /// The gizmo for the editor's selection, if any selected node is shown
    /// and not locked.
    pub fn for_editor(
        editor: &Editor,
        view: &ViewCamera,
        world: &BTreeMap<String, Xform>,
    ) -> Option<Self> {
        let state = editor.state();
        if state.play.mode != crate::PlayMode::Stopped {
            return None;
        }
        let locked = id_set(&state.locked);
        let ids: Vec<String> = state
            .selection
            .iter()
            .filter(|id| world.contains_key(*id) && !locked.contains(id.as_str()))
            .cloned()
            .collect();
        let primary = world.get(ids.last()?)?;
        Some(Self::new(&state.gizmo, view, primary, ids))
    }

    pub fn new(gizmo: &GizmoState, view: &ViewCamera, at: &Xform, ids: Vec<String>) -> Self {
        let mut axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        if gizmo.space == GizmoSpace::Local || gizmo.mode == GizmoMode::Scale {
            for a in &mut axes {
                *a = xform::normalize(xform::quat_rotate(at.rotation, *a));
            }
        }
        let length = GIZMO_PIXELS / view.pixels_per_unit(at.translation).max(1e-6);
        Self {
            mode: gizmo.mode,
            origin: at.translation,
            axes,
            length,
            ids,
        }
    }

    /// Axes drawn and picked: in 2D the Z axis (pointing at the camera) is
    /// left out.
    fn axis_shown(&self, view: &ViewCamera, i: usize) -> bool {
        xform::dot(self.axes[i], view.forward).abs() < 0.98
    }

    /// Rotation rings seen edge-on are left out.
    fn ring_shown(&self, view: &ViewCamera, i: usize) -> bool {
        xform::dot(self.axes[i], view.forward).abs() > 0.05
    }

    fn ring(&self, view: &ViewCamera, i: usize) -> Vec<[f32; 2]> {
        let (u, v) = (self.axes[(i + 1) % 3], self.axes[(i + 2) % 3]);
        (0..=RING_SEGMENTS)
            .filter_map(|k| {
                let t = k as f32 / RING_SEGMENTS as f32 * std::f32::consts::TAU;
                let p = xform::add(
                    self.origin,
                    xform::add(
                        xform::mul(u, t.cos() * self.length),
                        xform::mul(v, t.sin() * self.length),
                    ),
                );
                view.project(p)
            })
            .collect()
    }

    fn plane_square(&self, view: &ViewCamera, i: usize) -> Option<[[f32; 2]; 4]> {
        let (u, v) = (self.axes[(i + 1) % 3], self.axes[(i + 2) % 3]);
        let (a, b) = (self.length * 0.25, self.length * 0.45);
        let at = |s: f32, t: f32| {
            view.project(xform::add(
                self.origin,
                xform::add(xform::mul(u, s), xform::mul(v, t)),
            ))
        };
        Some([at(a, a)?, at(b, a)?, at(b, b)?, at(a, b)?])
    }

    /// The handle under `point`, if any.
    pub fn hit(&self, view: &ViewCamera, point: [f32; 2]) -> Option<GizmoHandle> {
        let o = view.project(self.origin)?;
        let near = |p: [f32; 2], r: f32| (p[0] - point[0]).hypot(p[1] - point[1]) <= r;
        match self.mode {
            GizmoMode::Move | GizmoMode::Scale => {
                if near(o, 9.0) {
                    return Some(GizmoHandle::Free);
                }
                if self.mode == GizmoMode::Move {
                    for i in 0..3 {
                        let shown = (0..3).filter(|&k| k != i).all(|k| self.axis_shown(view, k));
                        if shown
                            && let Some(q) = self.plane_square(view, i)
                            && inside(&q, point)
                        {
                            return Some(GizmoHandle::Plane(i));
                        }
                    }
                }
                (0..3)
                    .filter(|&i| self.axis_shown(view, i))
                    .filter_map(|i| {
                        let (a, b) = view.project_segment(
                            self.origin,
                            xform::add(self.origin, xform::mul(self.axes[i], self.length)),
                        )?;
                        let d = segment_distance(point, a, b);
                        (d <= 7.0).then_some((i, d))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| GizmoHandle::Axis(i))
            }
            GizmoMode::Rotate => {
                let best = (0..3)
                    .filter(|&i| self.ring_shown(view, i))
                    .filter_map(|i| {
                        let ring = self.ring(view, i);
                        let d = ring
                            .windows(2)
                            .map(|w| segment_distance(point, w[0], w[1]))
                            .fold(f32::INFINITY, f32::min);
                        (d <= 6.0).then_some((i, d))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((i, _)) = best {
                    return Some(GizmoHandle::Axis(i));
                }
                let r = (point[0] - o[0]).hypot(point[1] - o[1]);
                ((r - GIZMO_PIXELS * 1.2).abs() <= 6.0).then_some(GizmoHandle::Free)
            }
        }
    }

    /// The gizmo's lines, with `hot` highlighted.
    pub fn paint(&self, view: &ViewCamera, hot: Option<GizmoHandle>) -> Vec<ViewPaint> {
        let mut out = Vec::new();
        let Some(o) = view.project(self.origin) else {
            return out;
        };
        let color = |h: GizmoHandle, base: Rgba| if hot == Some(h) { HOT } else { base };
        match self.mode {
            GizmoMode::Move | GizmoMode::Scale => {
                #[allow(clippy::needless_range_loop)]
                for i in 0..3 {
                    if !self.axis_shown(view, i) {
                        continue;
                    }
                    let end = xform::add(self.origin, xform::mul(self.axes[i], self.length));
                    let Some((a, b)) = view.project_segment(self.origin, end) else {
                        continue;
                    };
                    let c = color(GizmoHandle::Axis(i), AXIS_COLORS[i]);
                    out.push(ViewPaint::Line {
                        a,
                        b,
                        width: 3.0,
                        color: c,
                    });
                    out.push(ViewPaint::Marker {
                        at: b,
                        size: if self.mode == GizmoMode::Scale {
                            9.0
                        } else {
                            7.0
                        },
                        color: c,
                    });
                    if self.mode == GizmoMode::Move
                        && (0..3).filter(|&k| k != i).all(|k| self.axis_shown(view, k))
                        && let Some(q) = self.plane_square(view, i)
                    {
                        let mut points = q.to_vec();
                        points.push(q[0]);
                        out.push(ViewPaint::Polyline {
                            points,
                            width: 2.0,
                            color: color(GizmoHandle::Plane(i), AXIS_COLORS[i]),
                        });
                    }
                }
                out.push(ViewPaint::Marker {
                    at: o,
                    size: 10.0,
                    color: color(GizmoHandle::Free, [230, 230, 230, 255]),
                });
            }
            GizmoMode::Rotate => {
                for i in (0..3).filter(|&i| self.ring_shown(view, i)) {
                    out.push(ViewPaint::Polyline {
                        points: self.ring(view, i),
                        width: 2.0,
                        color: color(GizmoHandle::Axis(i), AXIS_COLORS[i]),
                    });
                }
                let r = GIZMO_PIXELS * 1.2;
                let points = (0..=RING_SEGMENTS)
                    .map(|k| {
                        let t = k as f32 / RING_SEGMENTS as f32 * std::f32::consts::TAU;
                        [o[0] + r * t.cos(), o[1] + r * t.sin()]
                    })
                    .collect();
                out.push(ViewPaint::Polyline {
                    points,
                    width: 2.0,
                    color: color(GizmoHandle::Free, [200, 200, 200, 255]),
                });
            }
        }
        out
    }

    /// Starts dragging `handle` from `start` (window pixels).
    pub fn begin(&self, handle: GizmoHandle, start: [f32; 2]) -> GizmoDrag {
        GizmoDrag {
            gizmo: self.clone(),
            handle,
            start,
        }
    }
}

/// A gizmo drag in progress (see the module docs).
#[derive(Clone, Debug, PartialEq)]
pub struct GizmoDrag {
    pub gizmo: Gizmo,
    pub handle: GizmoHandle,
    pub start: [f32; 2],
}

fn snap(value: f32, step: f32, on: bool) -> f32 {
    if on && step > 0.0 {
        (value / step).round() * step
    } else {
        value
    }
}

/// `value` in steps of the largest 1, 0.1, 0.01 and so on that is at most
/// `step`: a drag makes numbers as short as the hand is exact.
fn short(value: f32, step: f32) -> f32 {
    if !(step.is_finite() && step > 0.0) {
        return value;
    }
    let digits = (-step.log10()).ceil().clamp(-3.0, 6.0) as i32;
    let ten = 10_f64.powi(digits);
    ((f64::from(value) * ten).round() / ten) as f32
}

/// Where the line of the ray meets the plane through `origin` with `normal`,
/// and how far along the ray that is: less than 0 behind its start, as for a
/// pointer above the horizon.
fn ray_plane(ray: (V3, V3), origin: V3, normal: V3) -> Option<(f32, V3)> {
    let denom = xform::dot(ray.1, normal);
    if denom.abs() < 1e-4 {
        return None;
    }
    let t = xform::dot(xform::sub(origin, ray.0), normal) / denom;
    Some((t, xform::add(ray.0, xform::mul(ray.1, t))))
}

/// The parameter along the line `origin + t * axis` closest to the ray.
fn ray_axis(ray: (V3, V3), origin: V3, axis: V3) -> Option<f32> {
    let (o, d) = ray;
    let w = xform::sub(origin, o);
    let (a, b, c) = (
        xform::dot(axis, axis),
        xform::dot(axis, d),
        xform::dot(d, d),
    );
    let (dd, e) = (xform::dot(axis, w), xform::dot(d, w));
    let denom = a * c - b * b;
    if denom.abs() < 1e-6 {
        return None;
    }
    Some((b * e - c * dd) / denom)
}

impl GizmoDrag {
    /// In the 2D view, how far a free move goes that ends on the grid.
    fn onto_grid(&self, view: &ViewCamera, now: [f32; 2], gizmo: &GizmoState) -> Option<V3> {
        let (from, to) = (view.ray(self.start).0, view.ray(now).0);
        let end = |i: usize| {
            let (at, by) = (self.gizmo.origin[i], to[i] - from[i]);
            snap(at + by, gizmo.snap_translate, true) - at
        };
        (gizmo.snap && from != to).then(|| [end(0), end(1), 0.0])
    }

    /// The action the drag makes with the pointer at `now`, or `None`
    /// while it would change nothing.
    pub fn action(
        &self,
        view: &ViewCamera,
        now: [f32; 2],
        gizmo: &GizmoState,
    ) -> Option<EditorAction> {
        let g = &self.gizmo;
        let ids = Some(g.ids.clone());
        let (r0, r1) = (view.ray(self.start), view.ray(now));
        let pixel = 1.0 / view.pixels_per_unit(g.origin).max(1e-6);
        let steps = |value, step, exact| {
            if gizmo.snap && step > 0.0 {
                snap(value, step, true)
            } else {
                short(value, exact)
            }
        };
        let action = match (g.mode, self.handle) {
            (GizmoMode::Move, GizmoHandle::Axis(i)) => {
                let a = g.axes[i];
                let t = ray_axis(r1, g.origin, a)? - ray_axis(r0, g.origin, a)?;
                let t = steps(t, gizmo.snap_translate, pixel);
                EditorAction::Translate {
                    ids,
                    delta: xform::mul(a, t),
                }
            }
            (GizmoMode::Move, h) => {
                let normal = match h {
                    GizmoHandle::Plane(i) => g.axes[i],
                    _ => view.forward,
                };
                let on_plane = |ray| {
                    let (far, at) = ray_plane(ray, g.origin, normal)?;
                    // In 2D the view has no start.
                    (far >= 0.0 || view.mode == ViewMode::TwoD).then_some(at)
                };
                let d = xform::sub(on_plane(r1)?, on_plane(r0)?);
                let mut d = d.map(|v| steps(v, gizmo.snap_translate, pixel));
                if view.mode == ViewMode::TwoD {
                    d = self.onto_grid(view, now, gizmo).unwrap_or(d);
                }
                EditorAction::Translate { ids, delta: d }
            }
            (GizmoMode::Rotate, h) => {
                let axis = match h {
                    GizmoHandle::Axis(i) => g.axes[i],
                    _ => xform::mul(view.forward, -1.0),
                };
                // Which way it is from the middle to the pointer. Above the
                // horizon that is the way the ray goes over the plane.
                let towards = |ray: (V3, V3)| {
                    let (far, at) = ray_plane(ray, g.origin, axis)?;
                    let over = xform::mul(axis, xform::dot(ray.1, axis));
                    Some(if far >= 0.0 || view.mode == ViewMode::TwoD {
                        xform::sub(at, g.origin)
                    } else {
                        xform::sub(ray.1, over)
                    })
                };
                let degrees = match (towards(r0), towards(r1)) {
                    (Some(u), Some(v)) => {
                        let angle = xform::dot(axis, xform::cross(u, v)).atan2(xform::dot(u, v));
                        angle.to_degrees()
                    }
                    // The ring is edge-on: turn by horizontal movement.
                    _ => (now[0] - self.start[0]) * 0.5,
                };
                let degrees = steps(degrees, gizmo.snap_rotate, 0.1);
                EditorAction::Rotate { ids, axis, degrees }
            }
            (GizmoMode::Scale, GizmoHandle::Axis(i)) => {
                let a = g.axes[i];
                let t0 = ray_axis(r0, g.origin, a)?;
                let t1 = ray_axis(r1, g.origin, a)?;
                if t0.abs() < 1e-6 {
                    return None;
                }
                let f = steps((t1 / t0).max(0.01), gizmo.snap_scale, 0.01).max(0.01);
                let mut factor = [1.0; 3];
                factor[i] = f;
                EditorAction::Scale { ids, factor }
            }
            (GizmoMode::Scale, _) => {
                let d = (now[0] - self.start[0]) - (now[1] - self.start[1]);
                let f = steps((1.0 + d / 100.0).max(0.01), gizmo.snap_scale, 0.01).max(0.01);
                EditorAction::Scale {
                    ids,
                    factor: [f; 3],
                }
            }
        };
        let unchanged = match &action {
            EditorAction::Translate { delta, .. } => delta.iter().all(|v| *v == 0.0),
            EditorAction::Rotate { degrees, .. } => *degrees == 0.0,
            EditorAction::Scale { factor, .. } => factor.iter().all(|v| *v == 1.0),
            _ => false,
        };
        (!unchanged).then_some(action)
    }
}

/// World transforms as they would be after a transform action (which names
/// its nodes): what the viewport draws during a gizmo drag.
pub fn preview(
    scene: &Scene,
    poses: &Poses,
    world: &BTreeMap<String, Xform>,
    action: &EditorAction,
) -> BTreeMap<String, Xform> {
    let mut out = world.clone();
    let (EditorAction::Translate { ids: Some(ids), .. }
    | EditorAction::Rotate { ids: Some(ids), .. }
    | EditorAction::Scale { ids: Some(ids), .. }) = action
    else {
        return out;
    };
    let nodes = xform::Finder::new(scene, ids.len());
    for id in xform::roots_of(scene, ids) {
        let Some(node) = nodes.get(&id) else {
            continue;
        };
        let parent = xform::parent_world_on(&nodes, poses, node);
        let local = |id: &str| {
            let value = nodes
                .get(id)
                .and_then(|n| n.components.get(xform::TRANSFORM));
            poses.local(id, value)
        };
        let mut own = local(&id);
        action.transform(&mut own, &parent);
        let mut moved = BTreeMap::from([(id.clone(), parent.then(&own))]);
        for below in nodes.below(&id) {
            let above = nodes.get(&below).and_then(|n| n.parent.as_ref());
            let above = above.and_then(|p| moved.get(p)).copied();
            let own = local(&below);
            let own = poses.bones.get(&below).map_or(own, |bone| bone.then(&own));
            moved.insert(below, above.unwrap_or_default().then(&own));
        }
        for (id, x) in moved {
            if let Some(shown) = out.get_mut(&id) {
                *shown = x;
            }
        }
    }
    out
}

/// Where the pointer meets the ground: the XZ plane (y = 0) in 3D, the
/// XY plane (z = 0) in 2D.
pub fn ground_point(view: &ViewCamera, s: [f32; 2]) -> Option<V3> {
    let normal = match view.mode {
        ViewMode::ThreeD => [0.0, 1.0, 0.0],
        ViewMode::TwoD => [0.0, 0.0, 1.0],
    };
    let (far, p) = ray_plane(view.ray(s), [0.0; 3], normal)?;
    (far >= 0.0).then(|| p.map(|v| (v * 1000.0).round() / 1000.0))
}

/// A camera drag: orbit (3D) or pan, as the action for a pointer move of
/// `delta` pixels in a view `height` pixels tall.
pub fn camera_drag(camera: &CameraState, delta: [f32; 2], height: f32, pan: bool) -> EditorAction {
    let h = height.max(1.0);
    if pan || camera.mode == ViewMode::TwoD {
        EditorAction::CameraPan {
            right: -delta[0] / h,
            up: delta[1] / h,
        }
    } else {
        EditorAction::CameraOrbit {
            yaw: -delta[0] * 0.008,
            pitch: delta[1] * 0.008,
        }
    }
}

/// The zoom action for `lines` of wheel scroll (positive zooms in).
pub fn wheel_zoom(lines: f32) -> EditorAction {
    EditorAction::CameraZoom {
        factor: 0.85f32.powf(lines.clamp(-10.0, 10.0)),
    }
}

/// Everything the viewport draws for `editor` where no game draws the scene:
/// the grid and the [`overlay`]. `world` may be a [`preview`].
pub fn paint(
    editor: &Editor,
    view: &ViewCamera,
    world: &BTreeMap<String, Xform>,
    hot: Option<GizmoHandle>,
) -> Vec<ViewPaint> {
    let mut out = ground_grid(editor, view);
    out.extend(overlay(editor, view, world, hot, false));
    out
}

/// What the viewport draws over the scene, in order: collider outlines,
/// [marks](crate::marks) and the gizmo. `drawn`: the game's renderer drew
/// the scene.
pub fn overlay(
    editor: &Editor,
    view: &ViewCamera,
    world: &BTreeMap<String, Xform>,
    hot: Option<GizmoHandle>,
    drawn: bool,
) -> Vec<ViewPaint> {
    let mut out = crate::outlines::paint(editor, view, world);
    out.extend(crate::marks::Marks::new(editor, view, world, drawn).paint());
    if let Some(g) = Gizmo::for_editor(editor, view, world) {
        out.extend(g.paint(view, hot));
    }
    out
}

/// How far the pointer moves before a press is a drag and not a click, in
/// pixels.
pub(crate) const DRAG_START: f32 = 4.0;

/// Whether the pointer went far enough from `start` for a drag.
pub(crate) fn dragged(start: [f32; 2], point: [f32; 2]) -> bool {
    (point[0] - start[0]).hypot(point[1] - start[1]) >= DRAG_START
}

pub(crate) fn segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

pub(crate) fn inside(q: &[[f32; 2]; 4], p: [f32; 2]) -> bool {
    let mut sign = 0.0f32;
    for i in 0..4 {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        let c = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if c != 0.0 {
            if sign != 0.0 && c.signum() != sign {
                return false;
            }
            sign = c.signum();
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::new(100.0, 50.0, 800.0, 600.0)
    }

    #[test]
    fn a_drag_makes_short_numbers() {
        assert_eq!(short(2.196_440_7, 0.012), 2.2);
        assert_eq!(short(2.196_440_7, 0.004), 2.196);
        assert_eq!(short(-1234.567, 30.0), -1230.0);
        assert_eq!(short(0.5, 0.0), 0.5);
        let delta = [2.2, 0.0, -0.1];
        let request = crate::ActionRequest::from(EditorAction::Translate { ids: None, delta });
        assert_eq!(request.args["delta"].to_string(), "[2.2,0.0,-0.1]");
    }

    #[test]
    fn project_and_ray_round_trip() {
        for mode in [ViewMode::ThreeD, ViewMode::TwoD] {
            let cam = CameraState {
                mode,
                target: [1.0, 2.0, -3.0],
                ..CameraState::default()
            };
            let view = ViewCamera::new(&cam, rect());
            let p = [2.5, 1.0, -2.0];
            let s = view.project(p).unwrap();
            let (o, d) = view.ray(s);
            // The point lies on its own ray.
            let along = xform::dot(xform::sub(p, o), d);
            let closest = xform::add(o, xform::mul(d, along));
            let err = xform::length(xform::sub(closest, p));
            assert!(err < 1e-3, "{mode:?}: {err}");
            // The target is at the centre.
            let c = view.project(cam.target).unwrap();
            assert!((c[0] - 500.0).abs() < 1e-3 && (c[1] - 350.0).abs() < 1e-3);
        }
    }

    #[test]
    fn two_d_is_x_right_y_up() {
        let cam = CameraState {
            mode: ViewMode::TwoD,
            height: 10.0,
            ..CameraState::default()
        };
        let view = ViewCamera::new(&cam, rect());
        let s = view.project([1.0, 1.0, 0.0]).unwrap();
        assert_eq!(s, [560.0, 290.0]);
        assert!(view.project_segment([0.0; 3], [1.0, 0.0, 5.0]).is_some());
    }

    #[test]
    fn behind_the_camera_is_clipped() {
        let view = ViewCamera::new(&CameraState::default(), rect());
        let behind = xform::add(view.eye, xform::mul(view.forward, -2.0));
        assert!(view.project(behind).is_none());
        let (a, b) = view.project_segment(behind, view.target).unwrap();
        assert!(a[0].is_finite() && b[0].is_finite());
        assert!(!view.grid().is_empty());
        for line in view.grid() {
            let ViewPaint::Line { a, b, .. } = line else {
                continue;
            };
            assert!(
                [a, b].into_iter().flatten().all(|x| x.abs() < 10_000.0),
                "{a:?} to {b:?}"
            );
        }
    }

    #[test]
    fn translate_drag_follows_the_axis() {
        let cam = CameraState {
            mode: ViewMode::TwoD,
            height: 10.0,
            ..CameraState::default()
        };
        let view = ViewCamera::new(&cam, rect());
        let g = Gizmo::new(
            &GizmoState::default(),
            &view,
            &Xform::IDENTITY,
            vec!["a".into()],
        );
        let o = view.project([0.0; 3]).unwrap();
        // On the X axis handle, halfway along.
        let on_x = [o[0] + GIZMO_PIXELS / 2.0, o[1]];
        assert_eq!(g.hit(&view, on_x), Some(GizmoHandle::Axis(0)));
        assert_eq!(g.hit(&view, o), Some(GizmoHandle::Free));
        // Z points at the 2D camera: not offered.
        for x in -8..=8 {
            for y in -8..=8 {
                let near = [o[0] + x as f32 * 12.0, o[1] + y as f32 * 12.0];
                assert_ne!(g.hit(&view, near), Some(GizmoHandle::Axis(2)));
            }
        }
        let drag = g.begin(GizmoHandle::Axis(0), on_x);
        let px = view.pixels_per_unit([0.0; 3]);
        let a = drag
            .action(
                &view,
                [on_x[0] + 2.0 * px, on_x[1] + 30.0],
                &GizmoState::default(),
            )
            .unwrap();
        let EditorAction::Translate { delta, .. } = a else {
            panic!("{a:?}")
        };
        assert!((delta[0] - 2.0).abs() < 1e-3 && delta[1] == 0.0 && delta[2] == 0.0);
        // Snapped.
        let snapping = GizmoState {
            snap: true,
            ..GizmoState::default()
        };
        let a = drag
            .action(&view, [on_x[0] + 1.3 * px, on_x[1]], &snapping)
            .unwrap();
        assert!(
            matches!(a, EditorAction::Translate { delta, .. } if (delta[0] - 1.5).abs() < 1e-4)
        );
        assert_eq!(drag.action(&view, on_x, &GizmoState::default()), None);
    }

    #[test]
    fn a_plane_drag_stops_at_the_horizon() {
        let cam = CameraState {
            pitch: 0.2,
            ..CameraState::default()
        };
        let view = ViewCamera::new(&cam, rect());
        let gizmo = GizmoState::default();
        let g = Gizmo::new(&gizmo, &view, &Xform::IDENTITY, vec!["a".into()]);
        let start = view.project([0.0; 3]).unwrap();
        let drag = g.begin(GizmoHandle::Plane(1), start);
        let to = |up: f32| drag.action(&view, [start[0], start[1] - up], &gizmo);
        assert!(to(20.0).is_some());
        assert_eq!(view.ray([start[0], 50.0]).1[1].signum(), 1.0);
        assert_eq!(to(start[1] - 50.0), None, "the pointer is in the sky");
        // A ring goes on turning there, without a jump.
        let turning = GizmoState {
            mode: GizmoMode::Rotate,
            ..gizmo
        };
        let ring = Gizmo::new(&turning, &view, &Xform::IDENTITY, vec!["a".into()]);
        let drag = ring.begin(GizmoHandle::Axis(1), [start[0] + 60.0, start[1]]);
        let degrees = |y: f32| match drag.action(&view, [start[0] + 60.0, y], &turning) {
            Some(EditorAction::Rotate { degrees, .. }) => degrees,
            other => panic!("{other:?}"),
        };
        let horizon = (50..350)
            .map(|y| y as f32)
            .find(|y| view.ray([start[0] + 60.0, *y]).1[1] < 0.0)
            .unwrap();
        let (above, below) = (degrees(horizon - 1.0), degrees(horizon + 1.0));
        assert!((above - below).abs() < 2.0, "{below} to {above}");
    }

    #[test]
    fn what_is_below_a_hidden_node_is_hidden() {
        let nodes = [("a", None), ("b", Some("a")), ("c", Some("b")), ("d", None)];
        let mut scene = Scene::new("s");
        for (id, parent) in nodes {
            scene.nodes.push(quasar_scene::Node {
                id: id.into(),
                parent: parent.map(str::to_owned),
                components: [(xform::TRANSFORM.to_owned(), serde_json::json!({}))].into(),
                ..Default::default()
            });
        }
        let shown = |hidden: &str| {
            let world = shown(&scene, &Default::default(), &[hidden.to_owned()], None);
            world.into_keys().collect::<String>()
        };
        assert_eq!(shown("a"), "d");
        assert_eq!(shown("b"), "ad");
        assert_eq!(shown("d"), "abc");
    }

    #[test]
    fn rotate_and_scale_drags() {
        let cam = CameraState {
            mode: ViewMode::TwoD,
            height: 10.0,
            ..CameraState::default()
        };
        let view = ViewCamera::new(&cam, rect());
        let o = view.project([0.0; 3]).unwrap();
        let rot = GizmoState {
            mode: GizmoMode::Rotate,
            ..GizmoState::default()
        };
        let g = Gizmo::new(&rot, &view, &Xform::IDENTITY, vec!["a".into()]);
        // The Z ring faces the 2D camera: a quarter turn counter-clockwise
        // on screen is +90 degrees about Z.
        let start = [o[0] + GIZMO_PIXELS, o[1]];
        assert_eq!(g.hit(&view, start), Some(GizmoHandle::Axis(2)));
        let a = g
            .begin(GizmoHandle::Axis(2), start)
            .action(&view, [o[0], o[1] - GIZMO_PIXELS], &rot)
            .unwrap();
        assert!(
            matches!(a, EditorAction::Rotate { degrees, axis, .. } if (degrees - 90.0).abs() < 1e-2 && axis == [0.0, 0.0, 1.0]),
            "{a:?}"
        );
        let sc = GizmoState {
            mode: GizmoMode::Scale,
            ..GizmoState::default()
        };
        let g = Gizmo::new(&sc, &view, &Xform::IDENTITY, vec!["a".into()]);
        let end = [o[0] + GIZMO_PIXELS, o[1]];
        let a = g
            .begin(GizmoHandle::Axis(0), end)
            .action(&view, [o[0] + GIZMO_PIXELS * 2.0, o[1]], &sc)
            .unwrap();
        assert!(
            matches!(a, EditorAction::Scale { factor, .. } if (factor[0] - 2.0).abs() < 1e-3 && factor[1] == 1.0)
        );
    }
}
