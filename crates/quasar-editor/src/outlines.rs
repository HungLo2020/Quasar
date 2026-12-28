//! Outlines in the viewport for what the game never draws: the shapes of
//! `Collider`s, where `Joint`s are tied, the areas of `Look`s, where
//! `NavLink`s lead, and what
//! selected `Camera`s, `Light`s and `Sound`s reach.
use crate::Editor;
use crate::view::{Rgba, ViewCamera, ViewPaint};
use crate::xform::{self, V3, Xform};
use quasar_scene::Node;
use serde_json::Value;
use std::collections::BTreeMap;

/// A collider things bump into.
pub const SOLID: Rgba = [110, 230, 140, 255];
/// A collider that is a trigger.
pub const TRIGGER: Rgba = [235, 200, 90, 255];
/// Where a joint is tied, and its axis.
pub const JOINT: Rgba = [240, 130, 220, 255];
/// What a camera sees.
pub const SIGHT: Rgba = [225, 225, 235, 255];
/// Where a light shines.
pub const SHINE: Rgba = [255, 225, 130, 255];
/// How far a sound can be heard.
pub const SOUND: Rgba = [130, 220, 230, 255];
/// The bodies of a figure that can go limp.
pub const LIMB: Rgba = [255, 160, 90, 255];
/// A way for agents.
pub const WAY: Rgba = [255, 190, 70, 255];
/// One that is switched off.
pub const SHUT: Rgba = [170, 150, 130, 255];
/// The area of a look.
pub const AREA: Rgba = [130, 190, 250, 255];

/// A body of a `Ragdoll`: a capsule that goes along Y from its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limb {
    /// In the node's space.
    pub at: Xform,
    pub radius: f32,
    pub length: f32,
}

/// Those of each node that has some.
pub type Limbs = BTreeMap<String, Vec<Limb>>;

/// The outlines of the bodies of selected nodes, which only a host that loads
/// their models knows.
pub fn limbs(
    editor: &Editor,
    view: &ViewCamera,
    world: &BTreeMap<String, Xform>,
    limbs: &Limbs,
) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    for id in &editor.state().selection {
        let (Some(x), Some(limbs)) = (world.get(id), limbs.get(id)) else {
            continue;
        };
        for limb in limbs {
            let half = limb.length / 2.0;
            let point = |p: V3| x.apply(limb.at.apply(xform::add(p, [0.0, half, 0.0])));
            let ends = capsule(limb.radius, half).into_iter();
            let lines = ends.filter_map(|(a, b)| view.project_segment(point(a), point(b)));
            out.extend(lines.map(|(a, b)| ViewPaint::Line {
                a,
                b,
                width: 1.5,
                color: LIMB,
            }));
        }
    }
    out
}

const ROUND: usize = 24;

/// The outlines of `editor`'s nodes: faint, and clear for selected ones.
/// `world` is where the nodes are (maybe a [`preview`](crate::view::preview)).
pub fn paint(
    editor: &Editor,
    view: &ViewCamera,
    world: &BTreeMap<String, Xform>,
) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let scene = editor.live_scene().unwrap_or(editor.scene());
    let selection = crate::view::id_set(&editor.state().selection);
    for node in &scene.nodes {
        let Some(x) = world.get(&node.id) else {
            continue;
        };
        let selected = selection.contains(node.id.as_str());
        let mut draw = |lines: Vec<(V3, V3)>, color: Rgba, at: &Xform| {
            let [r, g, b, _] = color;
            let color = if selected { color } else { [r, g, b, 110] };
            for (a, b) in lines {
                if let Some((a, b)) = view.project_segment(at.apply(a), at.apply(b)) {
                    out.push(ViewPaint::Line {
                        a,
                        b,
                        width: if selected { 2.0 } else { 1.0 },
                        color,
                    });
                }
            }
        };
        if let Some(collider) = node.components.get("Collider")
            && let Some((lines, at)) = collider_lines(node, collider, x)
        {
            let trigger = collider["trigger"].as_bool() == Some(true);
            draw(lines, if trigger { TRIGGER } else { SOLID }, &at);
        }
        if let Some(look) = node.components.get("Look") {
            let area = vector(&look["area"], [0.0; 3]);
            if area != [0.0; 3] {
                draw(cuboid(area), AREA, x);
            }
        }
        if let Some(link) = node.components.get("NavLink") {
            let open = link["enabled"].as_bool() != Some(false);
            let flat = view.mode == crate::ViewMode::TwoD;
            let lines = link_lines(link, x, flat);
            draw(lines, if open { WAY } else { SHUT }, &Xform::IDENTITY);
        }
        if !selected {
            continue;
        }
        if let Some(joint) = node.components.get("Joint") {
            draw(joint_lines(joint, x), JOINT, x);
        }
        if view.mode == crate::ViewMode::TwoD {
            continue; // The 2D view draws the frames and circles itself.
        }
        // These don't grow with the node.
        let place = Xform {
            scale: [1.0; 3],
            ..*x
        };
        if let Some(camera) = node.components.get("Camera") {
            draw(sight(&camera["projection"]), SIGHT, &place);
        }
        if let Some(light) = node.components.get("Light") {
            draw(shine(light), SHINE, &place);
        }
        if let Some(reach) = node
            .components
            .get("Sound")
            .map(|s| number(&s["reach"], 0.0))
            && reach > 0.0
        {
            draw(capsule(reach, 0.0), SOUND, &place);
        }
    }
    out
}

fn vector(value: &Value, default: V3) -> V3 {
    let Some(a) = value.as_array() else {
        return default;
    };
    [0, 1, 2].map(|i| a.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32)
}

fn number(value: &Value, default: f32) -> f32 {
    value.as_f64().map_or(default, |v| v as f32)
}

/// How thick `quasar-physics` makes flat shapes.
const SHEET: f32 = 0.1;

/// The outline of a collider and where it is, as `quasar-physics` places
/// it. `None` for a shape that is a model's own.
fn collider_lines(node: &Node, collider: &Value, x: &Xform) -> Option<(Vec<(V3, V3)>, Xform)> {
    let scale = x.scale.map(f32::abs);
    let mut at = Xform {
        translation: x.apply(vector(&collider["offset"], [0.0; 3])),
        rotation: x.rotation,
        scale: [1.0; 3],
    };
    let shape = &collider["shape"];
    let wide = scale[0].max(scale[2]);
    let lines = match shape["kind"].as_str().unwrap_or("auto") {
        "box" => cuboid(xform::mul3(vector(&shape["size"], [1.0; 3]), scale)),
        "sphere" => {
            let r = number(&shape["radius"], 0.5) * scale[1].max(wide);
            capsule(r, 0.0)
        }
        "capsule" => {
            let r = number(&shape["radius"], 0.5) * wide;
            capsule(
                r,
                (number(&shape["height"], 2.0) * scale[1] / 2.0 - r).max(0.0),
            )
        }
        "cylinder" => cylinder(
            number(&shape["radius"], 0.5) * wide,
            number(&shape["height"], 1.0) * scale[1] / 2.0,
        ),
        "auto" => {
            if let Some(mesh) = node.components.get("Mesh") {
                match mesh["shape"].as_str() {
                    Some("cube") => cuboid(scale),
                    Some("sphere") => capsule(0.5 * scale[1].max(wide), 0.0),
                    Some("cylinder") => cylinder(0.5 * wide, 0.5 * scale[1]),
                    Some("plane") => {
                        let down = xform::quat_rotate(x.rotation, [0.0, -SHEET / 2.0, 0.0]);
                        at.translation = xform::add(at.translation, down);
                        cuboid([scale[0], SHEET, scale[2]])
                    }
                    Some("quad") => cuboid([scale[0], scale[1], SHEET]),
                    // The default, or a model.
                    _ if mesh["shape"].is_null() => cuboid(scale),
                    _ => return None,
                }
            } else {
                let sprite = node.components.get("Sprite")?;
                let size = match sprite["size"].as_array() {
                    Some(_) => vector(&sprite["size"], [1.0; 3]),
                    None => [1.0; 3],
                };
                cuboid([size[0] * scale[0], size[1] * scale[1], SHEET])
            }
        }
        _ => return None,
    };
    Some((lines, at))
}

fn cuboid(size: V3) -> Vec<(V3, V3)> {
    let h = size.map(|s| s / 2.0);
    let corner =
        |i: usize| -> V3 { [0, 1, 2].map(|a| if i & (1 << a) == 0 { -h[a] } else { h[a] }) };
    (0..8)
        .flat_map(|i| {
            (0..3)
                .filter(move |a| i & (1 << a) == 0)
                .map(move |a| (corner(i), corner(i | (1 << a))))
        })
        .collect()
}

/// Part of a circle of radius `r` around `at`, in the plane of `u` and `v`.
fn arc(at: V3, r: f32, u: V3, v: V3, parts: std::ops::Range<usize>, out: &mut Vec<(V3, V3)>) {
    let point = |i: usize| {
        let (s, c) = (i as f32 / ROUND as f32 * std::f32::consts::TAU).sin_cos();
        xform::add(at, xform::add(xform::mul(u, c * r), xform::mul(v, s * r)))
    };
    out.extend(parts.map(|i| (point(i), point(i + 1))));
}

const X: V3 = [1.0, 0.0, 0.0];
const Y: V3 = [0.0, 1.0, 0.0];
const Z: V3 = [0.0, 0.0, 1.0];

/// `half` is half the length of the straight part; 0 is a sphere.
fn capsule(r: f32, half: f32) -> Vec<(V3, V3)> {
    let mut out = Vec::new();
    for (end, parts) in [(half, 0..ROUND / 2), (-half, ROUND / 2..ROUND)] {
        let at = [0.0, end, 0.0];
        arc(at, r, X, Y, parts.clone(), &mut out);
        arc(at, r, Z, Y, parts, &mut out);
        if half > 0.0 || end >= 0.0 {
            arc(at, r, X, Z, 0..ROUND, &mut out);
        }
    }
    if half > 0.0 {
        out.extend(sides(r, half));
    }
    out
}

fn cylinder(r: f32, half: f32) -> Vec<(V3, V3)> {
    let mut out = sides(r, half);
    for y in [half, -half] {
        arc([0.0, y, 0.0], r, X, Z, 0..ROUND, &mut out);
    }
    out
}

fn sides(r: f32, half: f32) -> Vec<(V3, V3)> {
    [[r, 0.0], [-r, 0.0], [0.0, r], [0.0, -r]]
        .map(|[x, z]| ([x, half, z], [x, -half, z]))
        .to_vec()
}

/// How far in front of a camera its view is drawn.
const SIGHT_LENGTH: f32 = 3.0;

/// What a camera sees in a window of 16 by 9, along -Z: up to
/// [`SIGHT_LENGTH`] in 3D and all of it in 2D.
fn sight(projection: &Value) -> Vec<(V3, V3)> {
    let flat = projection["kind"].as_str() == Some("orthographic");
    let (near, far, start, end) = if flat {
        let half = number(&projection["height"], 10.0) / 2.0;
        let far = number(&projection["far"], 1000.0).min(100.0);
        (number(&projection["near"], 0.0), far, half, half)
    } else {
        let far = number(&projection["far"], 500.0).min(SIGHT_LENGTH);
        let fov = number(&projection["fov_y"], 60.0).clamp(1.0, 175.0);
        (0.0, far, 0.0, far * (fov.to_radians() / 2.0).tan())
    };
    let corners = |half: f32, z: f32| {
        let wide = half * 16.0 / 9.0;
        [(-wide, -half), (wide, -half), (wide, half), (-wide, half)].map(|(x, y)| [x, y, -z])
    };
    let (front, back) = (corners(start, near), corners(end, far));
    let mut out = Vec::new();
    for i in 0..4 {
        out.push((back[i], back[(i + 1) % 4]));
        out.push((front[i], back[i]));
        if flat {
            out.push((front[i], front[(i + 1) % 4]));
        }
    }
    // Which way is up.
    let tip = [0.0, end * 1.3, -far];
    let base = |x: f32| [x * end, end * 1.05, -far];
    out.extend([(base(-0.3), base(0.3)), (base(-0.3), tip), (tip, base(0.3))]);
    out
}

/// Where a light shines, along -Z.
fn shine(light: &Value) -> Vec<(V3, V3)> {
    let range = number(&light["range"], 10.0);
    match light["kind"].as_str() {
        Some("point") => capsule(range, 0.0),
        Some("spot") => {
            let half = (number(&light["angle"], 45.0) / 2.0)
                .clamp(0.5, 89.0)
                .to_radians();
            let (r, z) = (range * half.sin(), -range * half.cos());
            let mut out = Vec::new();
            arc([0.0, 0.0, z], r, X, Y, 0..ROUND, &mut out);
            for (x, y) in [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                out.push(([0.0; 3], [x, y, z]));
            }
            out.push(([0.0; 3], [0.0, 0.0, -range]));
            out
        }
        // Sunlight has no place, only a direction.
        _ => {
            let mut out = Vec::new();
            arc([0.0; 3], 0.35, X, Y, 0..ROUND, &mut out);
            for (x, y) in [
                (0.0, 0.0),
                (0.35, 0.0),
                (-0.35, 0.0),
                (0.0, 0.35),
                (0.0, -0.35),
            ] {
                out.push(([x, y, 0.0], [x, y, -2.0]));
            }
            let tip = [0.0, 0.0, -2.4];
            for (x, y) in [(0.12, 0.0), (-0.12, 0.0), (0.0, 0.12), (0.0, -0.12)] {
                out.push((tip, [x, y, -2.0]));
            }
            out
        }
    }
}

/// An arch from one end of a link to the other in the world, with an arrow at
/// each end where agents get off.
fn link_lines(link: &Value, x: &Xform, flat: bool) -> Vec<(V3, V3)> {
    let from = x.apply([0.0; 3]);
    let to = x.apply(vector(&link["to"], [2.0, 0.0, 0.0]));
    let way = xform::sub(to, from);
    let length = xform::dot(way, way).sqrt();
    let up = if flat { [0.0; 3] } else { Y };
    let at = |part: f32| {
        let high = length * 0.8 * part * (1.0 - part);
        xform::add(
            xform::add(from, xform::mul(way, part)),
            xform::mul(up, high),
        )
    };
    let parts = (0..ROUND).map(|i| [i, i + 1].map(|i| at(i as f32 / ROUND as f32)));
    let mut out: Vec<_> = parts.map(|[a, b]| (a, b)).collect();
    // To both sides of the way, seen from above.
    let across = match flat {
        true => [-way[1], way[0], 0.0],
        false => [-way[2], 0.0, way[0]],
    };
    let across = match xform::dot(across, across) > 1e-12 {
        true => xform::normalize(across),
        false => X,
    };
    let size = (length * 0.12).min(0.3);
    let mut arrow = |tip: f32, before: f32| {
        let (tip, before) = (at(tip), at(before));
        let back = xform::mul(xform::normalize(xform::sub(before, tip)), size);
        for side in [-0.6, 0.6] {
            let side = xform::mul(across, size * side);
            out.push((tip, xform::add(xform::add(tip, back), side)));
        }
    };
    if length > 0.0 {
        arrow(1.0, 0.9);
        if link["both_ways"].as_bool() != Some(false) {
            arrow(0.0, 0.1);
        }
    }
    out
}

/// A cross where the joint is tied, and its axis, in the node's space.
fn joint_lines(joint: &Value, x: &Xform) -> Vec<(V3, V3)> {
    let at = vector(&joint["anchor"], [0.0; 3]);
    let inverse = x.scale.map(|s| if s == 0.0 { 1.0 } else { 1.0 / s });
    let line = |axis: V3, length: f32| {
        let half = xform::mul3(xform::mul(xform::normalize(axis), length), inverse);
        (xform::sub(at, half), xform::add(at, half))
    };
    let mut out = vec![line(X, 0.1), line(Y, 0.1), line(Z, 0.1)];
    let kind = &joint["joint"];
    if matches!(kind["kind"].as_str(), Some("hinge" | "slider")) {
        out.push(line(vector(&kind["axis"], Y), 0.75));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn size(lines: &[(V3, V3)]) -> V3 {
        let points = || lines.iter().flat_map(|(a, b)| [a, b]);
        [0, 1, 2].map(|i| {
            let max = points().map(|p| p[i]).fold(f32::MIN, f32::max);
            let min = points().map(|p| p[i]).fold(f32::MAX, f32::min);
            ((max - min) * 1000.0).round() / 1000.0
        })
    }

    #[test]
    fn outlines_have_the_colliders_size() {
        let x = Xform {
            scale: [2.0, 3.0, 1.0],
            ..Xform::default()
        };
        let outline = |collider: Value, mesh: Value| {
            let mut node = Node::default();
            if !mesh.is_null() {
                node.components.insert("Mesh".into(), mesh);
            }
            collider_lines(&node, &collider, &x).map(|(lines, _)| size(&lines))
        };
        let none = Value::Null;
        let shape = |s: Value| json!({ "shape": s });
        assert_eq!(
            outline(
                shape(json!({"kind": "box", "size": [1, 2, 3]})),
                none.clone()
            ),
            Some([2.0, 6.0, 3.0])
        );
        assert_eq!(
            outline(shape(json!({"kind": "capsule"})), none.clone()),
            Some([2.0, 6.0, 2.0])
        );
        assert_eq!(
            outline(
                shape(json!({"kind": "cylinder", "height": 2})),
                none.clone()
            ),
            Some([2.0, 6.0, 2.0])
        );
        assert_eq!(outline(json!({}), json!({})), Some([2.0, 3.0, 1.0]));
        assert_eq!(
            outline(json!({}), json!({"shape": "sphere"})),
            Some([3.0, 3.0, 3.0])
        );
        assert_eq!(
            outline(json!({}), json!({"shape": {"model": "a.glb"}})),
            None
        );
        assert_eq!(outline(json!({}), none), None);
    }

    #[test]
    fn links_lead_from_one_end_to_the_other() {
        let place = Xform {
            translation: [1.0, 2.0, 3.0],
            ..Xform::IDENTITY
        };
        let link = json!({"to": [4, -2, 0], "both_ways": false});
        let lines = link_lines(&link, &place, false);
        let far = |a: V3, b: V3| xform::dot(xform::sub(a, b), xform::sub(a, b));
        assert!(far(lines[0].0, [1.0, 2.0, 3.0]) < 1e-6);
        assert!(far(lines[ROUND - 1].1, [5.0, 0.0, 3.0]) < 1e-6);
        assert_eq!(lines.len(), ROUND + 2);
        assert_eq!(link_lines(&json!({}), &place, true).len(), ROUND + 4);
        // Both ends in one place.
        let none = link_lines(&json!({"to": [0, 0, 0]}), &place, false);
        assert!(
            none.iter()
                .all(|(a, b)| a == b && a.iter().all(|v| v.is_finite()))
        );
    }

    #[test]
    fn a_looks_area_shows() {
        let dir = std::env::temp_dir();
        let mut scene = quasar_scene::Scene::new("level");
        for (id, area) in [("cave", [4.0, 2.0, 2.0]), ("day", [0.0; 3])] {
            let mut node = Node {
                id: id.into(),
                ..Default::default()
            };
            node.components
                .insert("Look".into(), json!({ "area": area }));
            scene.nodes.push(node);
        }
        let mut schema = crate::DataSchema::default();
        schema
            .components
            .insert("Look".into(), json!({ "area": [0.0, 0.0, 0.0] }));
        let editor = Editor::new(scene, std::sync::Arc::new(schema), dir).unwrap();
        let camera = crate::CameraState::default();
        let rect = quasar_ui::Rect::new(0.0, 0.0, 400.0, 300.0);
        let view = ViewCamera::new(&camera, rect);
        let world = ["cave", "day"].map(|id| (id.to_owned(), Xform::default()));
        // A box has twelve edges; a look for everywhere has no outline.
        assert_eq!(paint(&editor, &view, &BTreeMap::from(world)).len(), 12);
    }
}
