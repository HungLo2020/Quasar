//! What is flat in the 2D view: sprites, texts, tile maps and the frames of
//! cameras, which are clicked, outlined, moved and sized as they look and
//! not by a marker in their middle.
//!
//! The game's renderer tells the workbench what it drew where
//! ([`FlatView`]). A drag ends as an ordinary action: `transform.translate`
//! for moving, and an edit of `Sprite.size` and the place for sizing.
use crate::state::{GizmoState, ViewMode};
use crate::view::{HANDLE, Rgba, SELECTED, ViewCamera, ViewPaint};
use crate::xform::{self, V3, Xform};
use crate::{EditCommand, EditorAction};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What the pointer is over.
pub const HOVER: Rgba = [150, 205, 255, 220];
/// What a camera shows.
pub const CAMERA: Rgba = [215, 120, 245, 210];
/// How far a light or a sound reaches.
pub const RANGE: Rgba = [245, 215, 120, 170];
/// A box that is dragged to select what is in it.
const BAND: Rgba = [120, 180, 255, 40];

/// How near an edge or a handle the pointer has to be, in pixels.
const REACH: f32 = 6.0;
/// Something shorter than this on the screen has no handles between its
/// corners, and something much shorter has none at all.
const ROOMY: f32 = 30.0;
const SPRITE: &str = "Sprite";

/// What a [`FlatPart`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlatKind {
    Sprite,
    Text,
    /// A tile map, which is only there where it has tiles.
    Tiles,
    /// What a camera shows: only its edge is there.
    Camera,
}

/// Tells whether a tile map has a tile at a point in the world.
pub type Filled = Arc<dyn Fn(V3) -> bool + Send + Sync>;

/// Something flat, as it was last drawn.
#[derive(Clone)]
pub struct FlatPart {
    /// The node (a prefab's own node for what is inside the prefab).
    pub id: String,
    /// It is the node's own, not something inside its prefab.
    pub own: bool,
    pub kind: FlatKind,
    /// In the world: top left, top right, bottom right, bottom left.
    pub corners: [V3; 4],
    pub filled: Option<Filled>,
}

/// Everything flat, back to front.
#[derive(Clone, Default)]
pub struct FlatView {
    pub parts: Vec<FlatPart>,
}

/// Which edges a drag moves: -1 left or bottom, 1 right or top, 0 none.
pub type FlatEdges = [i8; 2];

/// The corners of a `width` by `height` rectangle around the middle of `at`.
pub fn around(at: &Xform, size: [f32; 2]) -> [V3; 4] {
    let (x, y) = (size[0] / 2.0, size[1] / 2.0);
    [[-x, y, 0.0], [x, y, 0.0], [x, -y, 0.0], [-x, -y, 0.0]].map(|p| at.apply(p))
}

type Quad = [[f32; 2]; 4];

impl FlatPart {
    fn quad(&self, view: &ViewCamera) -> Option<Quad> {
        let [a, b, c, d] = self.corners.map(|p| view.project(p));
        Some([a?, b?, c?, d?])
    }

    fn covers(&self, view: &ViewCamera, point: [f32; 2]) -> bool {
        let Some(quad) = self.quad(view) else {
            return false;
        };
        match self.kind {
            FlatKind::Camera => edge_distance(&quad, point) <= REACH,
            // Small ones can be hit too.
            FlatKind::Sprite | FlatKind::Text => {
                crate::view::inside(&quad, point) || edge_distance(&quad, point) <= 2.0
            }
            FlatKind::Tiles => {
                crate::view::inside(&quad, point)
                    && self.filled.as_ref().is_none_or(|f| f(view.ray(point).0))
            }
        }
    }

    /// Whether a drag that starts on it moves it at once. A level's ground
    /// is everywhere, so it has to be selected first.
    fn loose(&self) -> bool {
        self.kind != FlatKind::Tiles
    }
}

fn edge_distance(quad: &Quad, point: [f32; 2]) -> f32 {
    (0..4)
        .map(|i| crate::view::segment_distance(point, quad[i], quad[(i + 1) % 4]))
        .fold(f32::INFINITY, f32::min)
}

fn bounds(points: impl IntoIterator<Item = [f32; 2]>) -> [[f32; 2]; 2] {
    let none = [[f32::INFINITY; 2], [f32::NEG_INFINITY; 2]];
    points.into_iter().fold(none, |[low, high], p| {
        [
            [low[0].min(p[0]), low[1].min(p[1])],
            [high[0].max(p[0]), high[1].max(p[1])],
        ]
    })
}

fn line(quad: &Quad, width: f32, color: Rgba) -> ViewPaint {
    let mut points = quad.to_vec();
    points.push(quad[0]);
    ViewPaint::Polyline {
        points,
        width,
        color,
    }
}

impl FlatView {
    /// Whether the node shows as something flat, and needs no marker.
    pub fn has(&self, id: &str) -> bool {
        self.parts.iter().any(|p| p.id == id)
    }

    /// The nodes that [`has`](Self::has) is true for.
    pub(crate) fn ids(&self) -> std::collections::HashSet<&str> {
        self.parts.iter().map(|p| p.id.as_str()).collect()
    }

    /// The nodes at `point`, the one in front first.
    pub fn at(&self, view: &ViewCamera, locked: &[String], point: [f32; 2]) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        // The edge of a camera's frame is thin: it goes first.
        for camera in [true, false] {
            for part in self.parts.iter().rev() {
                if (part.kind == FlatKind::Camera) == camera
                    && !locked.contains(&part.id)
                    && !out.contains(&part.id.as_str())
                    && part.covers(view, point)
                {
                    out.push(&part.id);
                }
            }
        }
        out
    }

    /// Whether a drag on `id` moves it even when it was not selected.
    pub fn loose(&self, id: &str) -> bool {
        self.parts.iter().any(|p| p.id == id && p.loose())
    }

    /// The nodes in a box on the screen: all that it touches, but tile maps
    /// and cameras only when all of them is in it.
    pub fn inside(&self, view: &ViewCamera, locked: &[String], band: [[f32; 2]; 2]) -> Vec<String> {
        let [low, high] = bounds(band);
        // Each once, and no locked ones.
        let mut seen = crate::view::id_set(locked);
        let mut out: Vec<String> = Vec::new();
        for part in &self.parts {
            let Some(quad) = part.quad(view) else {
                continue;
            };
            let [from, to] = bounds(quad);
            let whole = matches!(part.kind, FlatKind::Tiles | FlatKind::Camera);
            let hit = (0..2).all(|i| {
                if whole {
                    low[i] <= from[i] && to[i] <= high[i]
                } else {
                    low[i] <= to[i] && from[i] <= high[i]
                }
            });
            if hit && seen.insert(&part.id) {
                out.push(part.id.clone());
            }
        }
        out
    }

    fn sprite(&self, id: &str) -> Option<&FlatPart> {
        self.parts
            .iter()
            .find(|p| p.id == id && p.own && p.kind == FlatKind::Sprite)
    }

    /// The edges of the sprite `id` that a drag from `point` takes, if it is
    /// on one of its handles.
    pub fn handle(&self, view: &ViewCamera, id: &str, point: [f32; 2]) -> Option<FlatEdges> {
        let quad = self.sprite(id)?.quad(view)?;
        let near = |at: &[f32; 2]| (at[0] - point[0]).hypot(at[1] - point[1]);
        handles(&quad)
            .into_iter()
            .filter(|(at, _)| near(at) <= REACH + 1.0)
            .min_by(|a, b| near(&a.0).total_cmp(&near(&b.0)))
            .map(|(_, edges)| edges)
    }

    /// Where `id` is in the world: its left bottom and right top.
    fn extent(&self, id: &str) -> Option<[[f32; 2]; 2]> {
        let mut all = self.parts.iter().filter(|p| p.id == id).peekable();
        all.peek()?;
        Some(bounds(all.flat_map(|p| p.corners.map(|c| [c[0], c[1]]))))
    }

    /// Starts moving `ids` together. The last one of them snaps.
    pub fn begin_move(
        &self,
        world: &BTreeMap<String, Xform>,
        ids: Vec<String>,
        start: [f32; 2],
    ) -> Option<FlatMove> {
        let lead = ids.last()?;
        let at = world.get(lead)?.translation;
        Some(FlatMove {
            extent: self.extent(lead).unwrap_or([[at[0], at[1]]; 2]),
            ids,
            start,
        })
    }

    /// Starts sizing the sprite `id` by its `edges`.
    pub fn begin_size(
        &self,
        scene: &Scene,
        id: &str,
        edges: FlatEdges,
        start: [f32; 2],
    ) -> Option<FlatDrag> {
        self.sprite(id)?;
        let node = scene.node(id)?;
        let world = xform::world_transforms(scene);
        let size = &node.components.get(SPRITE)?["size"];
        let side = |i: usize| size[i].as_f64().map_or(1.0, |v| v as f32);
        Some(FlatDrag {
            id: id.to_owned(),
            edges,
            start,
            size: [side(0), side(1)],
            at: *world.get(id)?,
            parent: (node.parent.as_deref())
                .and_then(|p| world.get(p).copied())
                .unwrap_or_default(),
        })
    }

    /// Outlines of the selection and of what the pointer is over, the frames
    /// of cameras, and handles.
    pub fn paint(
        &self,
        view: &ViewCamera,
        selection: &[String],
        hover: Option<&str>,
        sizes: bool,
    ) -> Vec<ViewPaint> {
        let mut out = Vec::new();
        let selected = crate::view::id_set(selection);
        for part in &self.parts {
            let Some(quad) = part.quad(view) else {
                continue;
            };
            if selected.contains(part.id.as_str()) {
                out.push(line(&quad, 2.0, SELECTED));
            } else if hover == Some(part.id.as_str()) {
                out.push(line(&quad, 1.5, HOVER));
            } else if part.kind == FlatKind::Camera {
                out.push(line(&quad, 1.5, CAMERA));
            }
        }
        if sizes
            && let Some(quad) = (selection.last())
                .and_then(|id| self.sprite(id))
                .and_then(|p| p.quad(view))
        {
            out.extend(handles(&quad).into_iter().map(|(at, _)| ViewPaint::Marker {
                at,
                size: 7.0,
                color: HANDLE,
            }));
        }
        // What the pointer is over says its name.
        if let Some(id) = hover.filter(|id| !selection.iter().any(|s| s == id))
            && let Some(quad) = (self.parts.iter().rev())
                .find(|p| p.id == id)
                .and_then(|p| p.quad(view))
        {
            let [low, _] = bounds(quad);
            let r = view.rect;
            let at = [low[0].max(r.x + 4.0), (low[1] - 14.0).max(r.y + 4.0)];
            out.extend(crate::view::tag(at, id, HOVER));
        }
        out
    }
}

/// Where the handles are, the corners first.
fn handles(quad: &Quad) -> Vec<([f32; 2], FlatEdges)> {
    let [tl, tr, br, bl] = *quad;
    let length = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let (wide, high) = (length(tl, tr), length(tl, bl));
    let mut out = Vec::new();
    if wide.max(high) < ROOMY / 2.0 {
        return out;
    }
    out.extend([(tl, [-1, 1]), (tr, [1, 1]), (br, [1, -1]), (bl, [-1, -1])]);
    let middle = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    if wide >= ROOMY {
        out.extend([(middle(tl, tr), [0, 1]), (middle(bl, br), [0, -1])]);
    }
    if high >= ROOMY {
        out.extend([(middle(tr, br), [1, 0]), (middle(tl, bl), [-1, 0])]);
    }
    out
}

/// Whether the pointer went far enough for a drag, not a click.
pub fn moved(start: [f32; 2], point: [f32; 2]) -> bool {
    (point[0] - start[0]).hypot(point[1] - start[1]) >= 3.0
}

/// A drag that moves nodes in the 2D view.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatMove {
    ids: Vec<String>,
    start: [f32; 2],
    /// Left bottom and right top of the one that snaps.
    extent: [[f32; 2]; 2],
}

impl FlatMove {
    /// The nodes it moves.
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// Whether the pointer went far enough for a drag, not a click.
    pub fn moved(&self, point: [f32; 2]) -> bool {
        moved(self.start, point)
    }

    /// What the pointer being at `point` makes of it. `straight` keeps to
    /// one direction. When snapping, an edge or the middle comes to rest on
    /// the grid, so that things of any size fit together.
    pub fn at(
        &self,
        view: &ViewCamera,
        point: [f32; 2],
        gizmo: &GizmoState,
        straight: bool,
    ) -> Option<EditorAction> {
        if !self.moved(point) || view.mode != ViewMode::TwoD {
            return None;
        }
        let mut by = xform::sub(view.ray(point).0, view.ray(self.start).0);
        if straight {
            by[usize::from(by[0].abs() >= by[1].abs())] = 0.0;
        }
        let mut delta = [0.0; 3];
        for i in 0..2 {
            if by[i] == 0.0 {
                continue;
            }
            delta[i] = if gizmo.snap && gizmo.snap_translate > 0.0 {
                let [low, high] = [self.extent[0][i], self.extent[1][i]];
                [low, (low + high) / 2.0, high]
                    .map(|v| on_grid(v + by[i], gizmo.snap_translate) - v)
                    .into_iter()
                    .min_by(|a, b| (a - by[i]).abs().total_cmp(&(b - by[i]).abs()))
                    .unwrap_or(by[i])
            } else {
                by[i]
            };
            delta[i] = tidy(delta[i]);
        }
        (delta != [0.0; 3]).then(|| EditorAction::Translate {
            ids: Some(self.ids.clone()),
            delta,
        })
    }
}

fn on_grid(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

/// A thousandth is the finest a place or size gets from a drag.
fn tidy(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

/// What a drag makes of a sprite.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatSize {
    pub id: String,
    pub size: [f32; 2],
    /// Its middle in the world.
    pub middle: V3,
    /// The `translation` that puts it there.
    pub place: V3,
}

/// A drag that sizes a sprite.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatDrag {
    id: String,
    edges: FlatEdges,
    start: [f32; 2],
    size: [f32; 2],
    at: Xform,
    parent: Xform,
}

impl FlatDrag {
    /// The edges that follow the pointer.
    pub fn edges(&self) -> FlatEdges {
        self.edges
    }

    /// What the pointer being at `point` makes of it. `shape` keeps its
    /// proportions, and `both` its middle, moving the edges across as well.
    pub fn at(
        &self,
        view: &ViewCamera,
        point: [f32; 2],
        gizmo: &GizmoState,
        shape: bool,
        both: bool,
    ) -> Option<FlatSize> {
        if !moved(self.start, point) || view.mode != ViewMode::TwoD {
            return None;
        }
        let edges = self.edges.map(f32::from);
        // The point of the sprite that is held, in the world.
        let held = [
            edges[0] * self.size[0] / 2.0,
            edges[1] * self.size[1] / 2.0,
            0.0,
        ];
        let by = xform::sub(view.ray(point).0, view.ray(self.start).0);
        let mut to = xform::add(self.at.apply(held), by);
        let step = gizmo.snap_translate;
        let mut least = 0.01;
        if gizmo.snap && step > 0.0 {
            to = [on_grid(to[0], step), on_grid(to[1], step), to[2]];
            least = step;
        }
        let to = self.at.inverse_point(to);
        let mut size = self.size;
        for i in 0..2 {
            if edges[i] == 0.0 {
                continue;
            }
            size[i] = if both {
                2.0 * to[i] * edges[i]
            } else {
                to[i] * edges[i] + self.size[i] / 2.0
            }
            .max(least);
        }
        if shape {
            let grown = |i: usize| size[i] / self.size[i].max(1e-6);
            let factor = match self.edges {
                [_, 0] => grown(0),
                [0, _] => grown(1),
                _ => grown(0).max(grown(1)),
            };
            size = self.size.map(|s| s * factor);
        }
        let size = size.map(tidy);
        if size == self.size {
            return None;
        }
        let middle = if both {
            [0.0; 3]
        } else {
            [0, 1, 2].map(|i| match i {
                2 => 0.0,
                i => edges[i] * (size[i] - self.size[i]) / 2.0,
            })
        };
        let middle = self.at.apply(middle);
        Some(FlatSize {
            id: self.id.clone(),
            size,
            middle,
            place: self
                .parent
                .inverse_point(middle)
                .map(|v| (v * 1e5).round() / 1e5),
        })
    }

    /// The edit that keeps `to`.
    pub fn action(&self, scene: &Scene, to: &FlatSize) -> EditorAction {
        let field = |name: &str, value: Value| EditCommand::SetField {
            address: format!("{}:{name}", self.id),
            value,
        };
        let size = field("Sprite.size", json!(to.size.map(plain)));
        let old = scene
            .get(&format!("{}:Transform.translation", self.id))
            .cloned();
        let place = json!(to.place.map(plain));
        if xform::length(xform::sub(to.middle, self.at.translation)) < 1e-6
            || old.as_ref() == Some(&place)
        {
            return EditorAction::Edit(size);
        }
        EditorAction::Edit(EditCommand::Batch {
            commands: vec![size, field("Transform.translation", place)],
        })
    }
}

/// The number as it reads best in a scene file.
fn plain(value: f32) -> f64 {
    (f64::from(value) * 1e5).round() / 1e5
}

/// The box that is being dragged to select what is in it.
pub fn band(from: [f32; 2], to: [f32; 2]) -> [ViewPaint; 2] {
    let [min, max] = bounds([from, to]);
    let quad = [min, [max[0], min[1]], max, [min[0], max[1]]];
    let fill = ViewPaint::Rect {
        min,
        max,
        color: BAND,
    };
    [fill, line(&quad, 1.0, HOVER)]
}

/// How far the selected lights and sounds of a scene reach.
pub fn ranges(
    scene: &Scene,
    view: &ViewCamera,
    world: &BTreeMap<String, Xform>,
    selection: &[String],
) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let nodes = xform::Finder::new(scene, selection.len());
    for id in selection {
        let (Some(node), Some(at)) = (nodes.get(id), world.get(id)) else {
            continue;
        };
        let number = |component: &str, field: &str, default: f64| {
            let value = node.components.get(component)?;
            Some(value[field].as_f64().unwrap_or(default) as f32)
        };
        let light = number("Light2d", "range", 8.0);
        let beam = number("Light2d", "angle", 360.0).unwrap_or(360.0);
        for (radius, beam) in [(light, beam), (number("Sound", "reach", 0.0), 360.0)] {
            let Some(radius) = radius.filter(|r| *r > 0.0) else {
                continue;
            };
            let turn = xform::quat_rotate(at.rotation, [1.0, 0.0, 0.0]);
            let middle = turn[1].atan2(turn[0]);
            let half = beam.clamp(0.0, 360.0).to_radians() / 2.0;
            let mut points: Vec<V3> = (0..=48)
                .map(|k| {
                    let angle = middle - half + 2.0 * half * k as f32 / 48.0;
                    let (s, c) = angle.sin_cos();
                    xform::add(at.translation, [c * radius, s * radius, 0.0])
                })
                .collect();
            if beam < 360.0 {
                points.insert(0, at.translation);
                points.push(at.translation);
            }
            out.push(ViewPaint::Polyline {
                points: points.into_iter().filter_map(|p| view.project(p)).collect(),
                width: 1.5,
                color: RANGE,
            });
        }
    }
    out
}

/// The left bottom and right top of nodes and of everything below them, or of
/// the whole scene without `ids`.
pub fn extent(scene: &Scene, assets: &std::path::Path, ids: &[String]) -> Option<[[f32; 2]; 2]> {
    let world = xform::world_transforms(scene);
    let nodes = xform::Finder::new(scene, usize::MAX);
    let ids = crate::view::id_set(ids);
    let wanted = |id: &str| {
        let mut next = Some(id);
        for _ in 0..scene.nodes.len() {
            let Some(id) = next else { break };
            if ids.contains(id) {
                return true;
            }
            next = nodes.get(id).and_then(|n| n.parent.as_deref());
        }
        ids.is_empty()
    };
    let pair = |v: &Value| [0, 1].map(|i| v[i].as_f64().unwrap_or(1.0) as f32);
    let mut corners = Vec::new();
    for node in &scene.nodes {
        let Some(at) = world.get(&node.id).filter(|_| wanted(&node.id)) else {
            continue;
        };
        let part = |name: &str| node.components.get(name);
        if let Some(sprite) = part(SPRITE) {
            corners.extend(around(at, pair(&sprite["size"])));
        } else if let Some(map) = part("TileMap")
            && let Some([wide, high]) =
                (map["map"].as_str()).and_then(|path| crate::assets::map_shape(&assets.join(path)))
        {
            let tile = map["tile_size"].as_f64().unwrap_or(1.0) as f32;
            corners.extend([at.translation, at.apply([wide * tile, -high * tile, 0.0])]);
        } else if part("Camera").is_none() || ids.contains(node.id.as_str()) {
            corners.push(at.translation);
        }
    }
    (!corners.is_empty()).then(|| bounds(corners.into_iter().map(|c| [c[0], c[1]])))
}

/// Turns the editor's `view` to a scene that was just opened. For a 2D
/// camera that is the 2D view, a little larger than what the camera shows.
/// A scene without a camera leaves the view as it is.
pub fn look_at(scene: &Scene, view: &mut crate::CameraState) {
    let world = xform::world_transforms(scene);
    let cameras = scene.nodes.iter().filter_map(|n| {
        let camera = n.components.get("Camera")?;
        let at = world.get(&n.id)?;
        let active = camera["active"].as_bool() != Some(false);
        active.then(|| (camera["order"].as_i64().unwrap_or(0), camera, at))
    });
    let Some((_, camera, at)) = cameras.min_by_key(|(order, ..)| *order) else {
        return;
    };
    let lens = &camera["projection"];
    let ahead = xform::quat_rotate(at.rotation, [0.0, 0.0, -1.0]);
    if lens["kind"] != "orthographic" || ahead[2] > -0.99 {
        view.mode = ViewMode::ThreeD;
        return;
    }
    *view = crate::CameraState {
        mode: ViewMode::TwoD,
        target: [at.translation[0], at.translation[1], 0.0],
        height: lens["height"].as_f64().unwrap_or(20.0) as f32 * 1.25,
        ..*view
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CameraState;
    use quasar_ui::Rect;

    /// 100 pixels to a unit; the middle of the window is the origin.
    fn view() -> ViewCamera {
        let camera = CameraState {
            mode: ViewMode::TwoD,
            height: 6.0,
            ..Default::default()
        };
        ViewCamera::new(&camera, Rect::new(0.0, 0.0, 800.0, 600.0))
    }

    fn part(id: &str, kind: FlatKind, at: [f32; 2], size: [f32; 2]) -> FlatPart {
        let at = Xform {
            translation: [at[0], at[1], 0.0],
            ..Xform::IDENTITY
        };
        FlatPart {
            id: id.into(),
            own: true,
            kind,
            corners: around(&at, size),
            filled: None,
        }
    }

    fn flat() -> FlatView {
        let mut ground = part("ground", FlatKind::Tiles, [0.0, 0.0], [8.0, 6.0]);
        ground.filled = Some(Arc::new(|p: V3| p[1] < 0.0));
        FlatView {
            parts: vec![
                ground,
                part("tree", FlatKind::Sprite, [1.0, 1.0], [2.0, 2.0]),
                part("hero", FlatKind::Sprite, [0.5, 0.5], [1.0, 1.0]),
                part("eye", FlatKind::Camera, [0.0, 0.0], [6.0, 4.0]),
            ],
        }
    }

    fn scene() -> Scene {
        let text = json!({"format": 1, "nodes": [
            {"id": "all", "components": {"Transform": {"translation": [0.0, 0.5, 0.0]}}},
            {"id": "hero", "parent": "all", "components": {
                "Transform": {"translation": [0.5, 0.0, 0.0]},
                "Sprite": {"size": [1.0, 1.0]}}},
            {"id": "eye", "components": {
                "Transform": {"translation": [3.0, 2.0, 50.0]},
                "Camera": {"projection": {"kind": "orthographic", "height": 12.0}}}}
        ]});
        Scene::from_text(&text.to_string()).unwrap()
    }

    #[test]
    fn picks_what_is_seen_front_first() {
        let (v, f) = (view(), flat());
        assert_eq!(f.at(&v, &[], [450.0, 250.0]), ["hero", "tree"]);
        assert_eq!(f.at(&v, &["hero".into()], [450.0, 250.0]), ["tree"]);
        // Only where there are tiles, and only the edge of a camera.
        assert_eq!(f.at(&v, &[], [300.0, 200.0]), [""; 0]);
        assert_eq!(f.at(&v, &[], [300.0, 400.0]), ["ground"]);
        assert_eq!(f.at(&v, &[], [100.0, 400.0]), ["eye", "ground"]);
        assert!(f.loose("hero") && !f.loose("ground"));
    }

    #[test]
    fn a_box_selects_what_it_touches() {
        let (v, f) = (view(), flat());
        let inside = |band| f.inside(&v, &[], band);
        assert_eq!(inside([[590.0, 90.0], [610.0, 110.0]]), ["tree"]);
        assert_eq!(inside([[480.0, 280.0], [350.0, 330.0]]), ["tree", "hero"]);
        assert_eq!(inside([[0.0, 0.0], [800.0, 600.0]]).len(), 4);
    }

    #[test]
    fn edges_and_middles_come_to_rest_on_the_grid() {
        let (v, f) = (view(), flat());
        let world = BTreeMap::from([("hero".to_owned(), Xform::IDENTITY)]);
        let drag = f
            .begin_move(&world, vec!["hero".into()], [450.0, 250.0])
            .unwrap();
        let free = GizmoState::default();
        let delta = |to, gizmo: &GizmoState, straight| match drag.at(&v, to, gizmo, straight) {
            Some(EditorAction::Translate { delta, .. }) => delta,
            other => panic!("{other:?}"),
        };
        assert_eq!(drag.at(&v, [451.0, 250.0], &free, false), None);
        assert_eq!(delta([473.0, 200.0], &free, false), [0.23, 0.5, 0.0]);
        assert_eq!(delta([473.0, 200.0], &free, true), [0.0, 0.5, 0.0]);
        let snap = GizmoState {
            snap: true,
            snap_translate: 1.0,
            ..free
        };
        // From 0..1 to 0.23..1.23: the edges fit where they were.
        assert_eq!(delta([473.0, 150.0], &snap, false), [0.0, 1.0, 0.0]);
        assert_eq!(delta([490.0, 250.0], &snap, false), [0.5, 0.0, 0.0]);
    }

    #[test]
    fn dragging_an_edge_leaves_the_other_one_where_it_is() {
        let (v, f, s) = (view(), flat(), scene());
        let free = GizmoState::default();
        assert_eq!(f.handle(&v, "hero", [500.0, 201.0]), Some([1, 1]));
        assert_eq!(f.handle(&v, "hero", [400.0, 250.0]), Some([-1, 0]));
        assert_eq!(f.handle(&v, "hero", [450.0, 250.0]), None);
        assert_eq!(f.handle(&v, "ground", [0.0, 0.0]), None);

        let drag = f.begin_size(&s, "hero", [1, 0], [500.0, 250.0]).unwrap();
        let to = drag
            .at(&v, [550.0, 270.0], &free, false, false)
            .expect("larger");
        assert_eq!((to.size, to.place), ([1.5, 1.0], [0.75, 0.0, 0.0]));
        let EditorAction::Edit(EditCommand::Batch { commands }) = drag.action(&s, &to) else {
            panic!("its size and place");
        };
        assert_eq!(commands.len(), 2);

        // Around its middle, only the size changes.
        let to = drag.at(&v, [550.0, 250.0], &free, false, true).unwrap();
        assert_eq!((to.size, to.place), ([2.0, 1.0], [0.5, 0.0, 0.0]));
        assert!(matches!(
            drag.action(&s, &to),
            EditorAction::Edit(EditCommand::SetField { .. })
        ));

        // In proportion, and on the grid.
        let drag = f.begin_size(&s, "hero", [-1, -1], [400.0, 300.0]).unwrap();
        let to = drag.at(&v, [300.0, 300.0], &free, true, false).unwrap();
        assert_eq!((to.size, to.place), ([2.0, 2.0], [0.0, -0.5, 0.0]));
        let snap = GizmoState { snap: true, ..free };
        let to = drag.at(&v, [317.0, 330.0], &snap, false, false).unwrap();
        assert_eq!(to.size, [2.0, 1.5]);
    }

    #[test]
    fn a_focus_fits_what_is_below_a_node_too() {
        let of = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|i| (*i).to_owned()).collect();
            extent(&scene(), "".as_ref(), &ids)
        };
        assert_eq!(of(&["hero"]), Some([[0.0, 0.0], [1.0, 1.0]]));
        assert_eq!(of(&["all"]), Some([[0.0, 0.0], [1.0, 1.0]]));
        assert_eq!(of(&["eye"]), Some([[3.0, 2.0]; 2]));
        assert_eq!(of(&[]), of(&["all"]));
        assert_eq!(of(&["nobody"]), None);
    }

    #[test]
    fn the_view_opens_where_a_2d_camera_is() {
        let mut camera = CameraState::default();
        look_at(&scene(), &mut camera);
        assert_eq!((camera.mode, camera.height), (ViewMode::TwoD, 15.0));
        assert_eq!(camera.target, [3.0, 2.0, 0.0]);
        look_at(&Scene::new("empty"), &mut camera);
        assert_eq!(camera.mode, ViewMode::TwoD);
    }
}
