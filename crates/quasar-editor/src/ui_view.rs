//! The game's on-screen UI (`UiPanel`, `UiButton`...) in the viewport:
//! picking its parts, their outlines, and moving and sizing them by hand.
//!
//! The game's renderer lays the UI out and tells the workbench where each
//! part went ([`UiView`]); a drag ends as an edit of the node's `UiPlace`,
//! the same one an inspector field or a script makes.
use crate::view::{HANDLE, Rgba, SELECTED, ViewPaint};
use crate::{EditCommand, EditorAction};
use quasar_scene::Scene;
use quasar_ui::Rect;
use serde_json::{Value, json};

/// How near a handle the pointer has to be, in pixels.
const REACH: f32 = 7.0;
/// What snapping rounds to, in points.
const STEP: f32 = 10.0;
const PLACE: &str = "UiPlace";

/// A node's part of the UI, as it was last drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct UiPart {
    /// The node (a prefab's own node for what is inside the prefab).
    pub id: String,
    /// Where it is in the window.
    pub rect: Rect,
    /// The part of it that is not cut off by a panel around it.
    pub clip: Rect,
    /// Something shows there, unlike a panel that only holds others.
    pub visible: bool,
    /// [`UiPlace::offset`](quasar_components::ui::UiPlace) moves it; a
    /// column, row or grid places what is in it itself.
    pub free: bool,
}

/// The UI as it was last drawn in the viewport.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiView {
    /// Back to front.
    pub parts: Vec<UiPart>,
    /// Pixels to a point.
    pub scale: f32,
}

/// What a drag changes: which edges follow the pointer (-1 left or top, 1
/// right or bottom), or with none, the whole part.
pub type UiEdges = [i8; 2];

/// A node's `UiPlace` numbers a drag changes.
#[derive(Clone, Debug, PartialEq)]
pub struct UiMove {
    pub id: String,
    pub offset: [f32; 2],
    pub size: [f32; 2],
}

/// A drag of a UI part in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct UiDrag {
    from: UiMove,
    edges: UiEdges,
    start: [f32; 2],
    scale: f32,
    /// Its size in points when the drag began.
    points: [f32; 2],
    /// How far along the width and height the anchor is, 0 to 1.
    anchor: [f32; 2],
    fill: [bool; 2],
    free: bool,
}

fn field<'a>(scene: &'a Scene, id: &str, name: &str) -> &'a Value {
    scene
        .node(id)
        .and_then(|n| n.components.get(PLACE))
        .map_or(&Value::Null, |p| &p[name])
}

fn pair(value: &Value) -> [f32; 2] {
    [0, 1].map(|i| value[i].as_f64().unwrap_or(0.0) as f32)
}

impl UiView {
    fn part(&self, id: &str) -> Option<&UiPart> {
        self.parts.iter().rev().find(|p| p.id == id)
    }

    /// The part in front at `point`.
    pub fn pick(&self, point: [f32; 2], locked: &[String]) -> Option<&str> {
        let point = quasar_ui::Vec2::new(point[0], point[1]);
        self.parts
            .iter()
            .rev()
            .filter(|p| p.visible && !locked.contains(&p.id))
            .find(|p| p.rect.contains(point) && p.clip.contains(point))
            .map(|p| p.id.as_str())
    }

    /// Whether `id` is at `point`, maybe behind something else.
    pub fn covers(&self, id: &str, point: [f32; 2]) -> bool {
        let point = quasar_ui::Vec2::new(point[0], point[1]);
        self.part(id).is_some_and(|p| p.rect.contains(point))
    }

    /// The edges of `id` that a drag from `point` takes, if it is on one of
    /// its handles.
    pub fn handle(&self, id: &str, point: [f32; 2]) -> Option<UiEdges> {
        let part = self.part(id)?;
        handles(part.rect)
            .into_iter()
            .find(|(at, _)| (at[0] - point[0]).abs().max((at[1] - point[1]).abs()) <= REACH)
            .map(|(_, edges)| edges)
    }

    /// Starts a drag of `id` by its `edges` (or all of it).
    pub fn begin(
        &self,
        scene: &Scene,
        id: &str,
        edges: UiEdges,
        start: [f32; 2],
    ) -> Option<UiDrag> {
        let part = self.part(id)?;
        scene.node(id)?;
        let anchor = field(scene, id, "anchor").as_str().unwrap_or("top_left");
        let along = |low: &str, high: &str| match anchor {
            a if a.contains(low) => 0.0,
            a if a.contains(high) => 1.0,
            _ => 0.5,
        };
        let fill = field(scene, id, "fill");
        let scale = self.scale.max(1e-3);
        Some(UiDrag {
            from: UiMove {
                id: id.to_owned(),
                offset: pair(field(scene, id, "offset")),
                size: pair(field(scene, id, "size")),
            },
            edges,
            start,
            scale,
            points: [part.rect.width / scale, part.rect.height / scale],
            anchor: [along("left", "right"), along("top", "bottom")],
            fill: [0, 1].map(|i| fill[i].as_bool() == Some(true)),
            free: part.free,
        })
    }

    /// Outlines and handles of the selected parts.
    pub fn paint(&self, selection: &[String]) -> Vec<ViewPaint> {
        let mut out = Vec::new();
        for part in &self.parts {
            if !selection.contains(&part.id) {
                continue;
            }
            out.push(outline(part.rect, 2.0, SELECTED));
            if selection.last() == Some(&part.id) {
                for (at, _) in handles(part.rect) {
                    let size = 7.0;
                    out.push(ViewPaint::Marker {
                        at,
                        size,
                        color: HANDLE,
                    });
                }
            }
        }
        out
    }
}

fn outline(r: Rect, width: f32, color: Rgba) -> ViewPaint {
    let (x, y) = (r.x + r.width, r.y + r.height);
    ViewPaint::Polyline {
        points: vec![[r.x, r.y], [x, r.y], [x, y], [r.x, y], [r.x, r.y]],
        width,
        color,
    }
}

fn handles(r: Rect) -> Vec<([f32; 2], UiEdges)> {
    let mut out = Vec::with_capacity(8);
    // Corners first: on a small part they are over the edges.
    for corner in [true, false] {
        for y in -1..=1i8 {
            for x in -1..=1i8 {
                if (x != 0 && y != 0) == corner && (x, y) != (0, 0) {
                    let at = |low: f32, size: f32, e: i8| low + size * (f32::from(e) + 1.0) / 2.0;
                    out.push(([at(r.x, r.width, x), at(r.y, r.height, y)], [x, y]));
                }
            }
        }
    }
    out
}

impl UiDrag {
    /// Whether it does something: a panel places what is in it itself.
    pub fn moves(&self) -> bool {
        self.edges != [0, 0] || (self.free && self.fill != [true, true])
    }

    /// Whether the pointer went far enough for a drag, not a click.
    pub fn moved(&self, point: [f32; 2]) -> bool {
        (point[0] - self.start[0]).hypot(point[1] - self.start[1]) >= 3.0
    }

    /// The edges that follow the pointer.
    pub fn edges(&self) -> UiEdges {
        self.edges
    }

    /// The node being dragged.
    pub fn id(&self) -> &str {
        &self.from.id
    }

    /// What the pointer being at `point` makes of it. `None` before it has
    /// moved.
    pub fn at(&self, point: [f32; 2], snap: bool) -> Option<UiMove> {
        if !self.moved(point) || !self.moves() {
            return None;
        }
        let moved = [0, 1].map(|i| point[i] - self.start[i]);
        let step = if snap { STEP } else { 1.0 };
        let round = |v: f32| (v / step).round() * step;
        let mut to = self.from.clone();
        for (i, moved) in moved.into_iter().enumerate() {
            let by = moved / self.scale;
            if self.edges == [0, 0] {
                if !self.fill[i] {
                    to.offset[i] = round(self.from.offset[i] + by);
                }
            } else if self.edges[i] != 0 && !self.fill[i] {
                let size = round(self.points[i] + by * f32::from(self.edges[i])).max(step);
                let grown = size - self.points[i];
                to.size[i] = size;
                if self.free {
                    // The edge across stays where it is.
                    let across = if self.edges[i] > 0 {
                        self.anchor[i]
                    } else {
                        self.anchor[i] - 1.0
                    };
                    to.offset[i] = tidy(self.from.offset[i] + grown * across);
                }
            }
        }
        (to != self.from).then_some(to)
    }

    /// The edit that keeps `to`.
    pub fn action(&self, scene: &Scene, to: &UiMove) -> EditorAction {
        let id = &to.id;
        let mut commands = Vec::new();
        let has = scene
            .node(id)
            .is_some_and(|n| n.components.contains_key(PLACE));
        if !has {
            commands.push(EditCommand::SetComponent {
                id: id.clone(),
                component: PLACE.into(),
                value: json!({"offset": to.offset, "size": to.size}),
            });
        } else {
            let fields = [
                ("offset", self.from.offset, to.offset),
                ("size", self.from.size, to.size),
            ];
            for (name, from, to) in fields {
                if from != to {
                    commands.push(EditCommand::SetField {
                        address: format!("{id}:{PLACE}.{name}"),
                        value: json!(to),
                    });
                }
            }
        }
        EditorAction::Edit(match commands.len() {
            1 => commands.remove(0),
            _ => EditCommand::Batch { commands },
        })
    }
}

/// Halves of a point are the finest an offset gets.
fn tidy(v: f32) -> f32 {
    (v * 2.0).round() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(place: Value) -> Scene {
        Scene::from_text(
            &json!({"format": 1, "nodes": [
                {"id": "play", "components": {"UiButton": {}, "UiPlace": place}}
            ]})
            .to_string(),
        )
        .unwrap()
    }

    fn view(free: bool) -> UiView {
        let part = |id: &str, r: [f32; 4], visible| UiPart {
            id: id.into(),
            rect: Rect::new(r[0], r[1], r[2], r[3]),
            clip: Rect::new(0.0, 0.0, 1000.0, 1000.0),
            visible,
            free,
        };
        UiView {
            parts: vec![
                part("all", [0.0, 0.0, 1000.0, 1000.0], false),
                part("play", [100.0, 100.0, 200.0, 80.0], true),
            ],
            scale: 2.0,
        }
    }

    #[test]
    fn picks_what_can_be_seen() {
        let v = view(true);
        assert_eq!(v.pick([150.0, 120.0], &[]), Some("play"));
        assert_eq!(v.pick([150.0, 120.0], &["play".into()]), None);
        assert_eq!(v.pick([600.0, 120.0], &[]), None);
        assert_eq!(v.handle("play", [303.0, 178.0]), Some([1, 1]));
        assert_eq!(v.handle("play", [100.0, 140.0]), Some([-1, 0]));
        assert_eq!(v.handle("play", [150.0, 120.0]), None);
        // The outline, and eight handles on the one selected last.
        assert_eq!(v.paint(&["play".into()]).len(), 9);
        assert_eq!(v.paint(&["play".into(), "all".into()]).len(), 10);
    }

    #[test]
    fn dragging_moves_and_sizes() {
        let s = scene(json!({"anchor": "bottom_right", "offset": [-20.0, -20.0]}));
        let v = view(true);
        let d = v.begin(&s, "play", [0, 0], [150.0, 120.0]).unwrap();
        assert_eq!(d.at([151.0, 120.0], false), None);
        let to = d.at([171.0, 100.0], false).unwrap();
        assert_eq!((to.offset, to.size), ([-10.0, -30.0], [0.0; 2]));
        assert_eq!(d.at([171.0, 100.0], true).unwrap().offset, [-10.0, -30.0]);
        // 100 by 40 points. The right edge goes 10 to the right, which for
        // something held at its right means moving it too.
        let d = v.begin(&s, "play", [1, 0], [300.0, 140.0]).unwrap();
        let to = d.at([320.0, 170.0], false).unwrap();
        assert_eq!((to.offset, to.size), ([-10.0, -20.0], [110.0, 0.0]));
        // The left edge does not.
        let d = v.begin(&s, "play", [-1, 0], [100.0, 140.0]).unwrap();
        let to = d.at([80.0, 140.0], false).unwrap();
        assert_eq!((to.offset, to.size), ([-20.0, -20.0], [110.0, 0.0]));
        let EditorAction::Edit(EditCommand::SetField { address, value }) = d.action(&s, &to) else {
            panic!("one field changed");
        };
        assert_eq!(address, "play:UiPlace.size");
        assert_eq!(value, json!([110.0, 0.0]));
    }

    #[test]
    fn a_column_keeps_its_order() {
        let s = scene(json!({"fill": [true, false]}));
        let v = view(false);
        let d = v.begin(&s, "play", [0, 0], [150.0, 120.0]).unwrap();
        assert!(!d.moves() && d.at([400.0, 400.0], false).is_none());
        let d = v.begin(&s, "play", [1, 1], [300.0, 180.0]).unwrap();
        let to = d.at([400.0, 200.0], false).unwrap();
        // Its width is the column's.
        assert_eq!((to.offset, to.size), ([0.0; 2], [0.0, 50.0]));
    }
}
