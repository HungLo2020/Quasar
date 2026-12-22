//! What the viewport shows of nodes besides the game's own picture: icons
//! for things that can't be seen (lights, cameras, sounds, groups), a box
//! around what is selected, and names. Clicks find nodes by the same marks
//! ([`Marks::pick`]).
use crate::Editor;
use crate::shapes::{self, Placed};
use crate::view::{self, LABEL, LINK, MARKER, PICK_RADIUS, Rgba, SELECTED, ViewCamera, ViewPaint};
use crate::xform::{self, V3, Xform};
use quasar_scene::{Node, Scene};
use serde_json::Value;
use std::collections::BTreeMap;

/// The size of an icon in the viewport, in pixels.
pub const ICON: f32 = 20.0;
/// The name of the icon for a node that only holds others.
pub const GROUP: &str = "circle";

/// The components that say what a node is, the most telling first, and
/// the icons for them (names of `quasar-icons`).
const KINDS: &[(&str, &str)] = &[
    ("Camera", "camera"),
    ("Light2d", "light"),
    ("Lighting2d", "light"),
    ("Character", "user"),
    ("Agent", "user"),
    ("VoxelWorld", "mountain"),
    ("Terrain", "mountain"),
    ("Foliage", "mountain"),
    ("Water", "mountain"),
    ("TileWorld", "grid"),
    ("TileMap", "grid"),
    ("Mesh", "cube"),
    ("Sprite", "image"),
    ("Text", "text"),
    ("Particles", "particles"),
    ("Sound", "sound"),
    ("Sky", "sun"),
    ("Lighting3d", "sun"),
    ("BouncedLight", "light"),
    ("ReflectionProbe", "image"),
    ("DayTime", "clock"),
    ("Look", "image"),
    ("Level", "home"),
    ("Collider", "cube"),
    ("Body", "cube"),
];

/// The icon that stands for a node in the viewport and the scene tree.
pub fn icon(node: &Node) -> &'static str {
    if let Some(light) = node.components.get("Light") {
        return match light["kind"].as_str() {
            Some("point" | "spot") => "light",
            _ => "sun",
        };
    }
    let has = |name: &str| node.components.contains_key(name);
    if let Some((_, icon)) = KINDS.iter().find(|(name, _)| has(name)) {
        return icon;
    }
    if node.instance.is_some() {
        "package"
    } else if node.components.keys().any(|name| name.starts_with("Ui")) {
        "panel"
    } else {
        GROUP
    }
}

/// Lights show their colour; others are plain.
fn icon_color(node: &Node) -> Rgba {
    let light = ["Light", "Light2d"].iter();
    let Some(light) = light.filter_map(|name| node.components.get(*name)).next() else {
        return MARKER;
    };
    let color: V3 = xform::read_n(light.get("color"), [1.0, 0.97, 0.92]);
    let most = color.iter().fold(1e-3_f32, |a, b| a.max(*b));
    // As a screen shows linear light, and never too dark to see.
    let shown = color.map(|c| ((c / most).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8);
    [shown[0].max(70), shown[1].max(70), shown[2].max(70), 255]
}

/// The viewport's marks for a frame.
pub struct Marks<'a> {
    editor: &'a Editor,
    scene: &'a Scene,
    view: &'a ViewCamera,
    /// Where the nodes are (maybe a [`preview`](view::preview)).
    world: &'a BTreeMap<String, Xform>,
    /// The game's renderer shows the scene; without one, every node needs
    /// a mark.
    drawn: bool,
}

impl<'a> Marks<'a> {
    pub fn new(
        editor: &'a Editor,
        view: &'a ViewCamera,
        world: &'a BTreeMap<String, Xform>,
        drawn: bool,
    ) -> Self {
        Self {
            editor,
            scene: editor.live_scene().unwrap_or(editor.scene()),
            view,
            world,
            drawn,
        }
    }

    /// The picture shows this node, so that it needs no icon.
    fn visible(&self, node: &Node) -> bool {
        self.drawn
            && self
                .editor
                .shapes()
                .visible(self.editor.assets_root(), node)
    }

    fn on_screen(&self, at: [f32; 2]) -> bool {
        let r = self.view.rect;
        let (x, y) = (at[0] - r.x, at[1] - r.y);
        x > -16.0 && y > -16.0 && x < r.width + 16.0 && y < r.height + 16.0
    }

    /// The node under `point`: the icon nearest to it, else the thing in
    /// front there. Locked nodes are left out, and clicks go through them.
    pub fn pick(&self, point: [f32; 2]) -> Option<String> {
        let locked = view::id_set(&self.editor.state().locked);
        let index = xform::node_index(self.scene);
        let nodes: Vec<(&String, &Xform, &Node)> = self
            .world
            .iter()
            .filter(|(id, _)| !locked.contains(id.as_str()))
            .filter_map(|(id, x)| Some((id, x, *index.get(id.as_str())?)))
            .collect();
        let icon = nodes
            .iter()
            .filter(|(_, _, node)| !self.visible(node))
            .filter_map(|(id, x, _)| {
                let s = self.view.project(x.translation)?;
                let d = (s[0] - point[0]).hypot(s[1] - point[1]);
                (d <= PICK_RADIUS).then(|| (id, d, self.view.depth(x.translation)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)));
        if let Some((id, ..)) = icon {
            return Some((*id).clone());
        }
        let (from, way) = self.view.ray(point);
        nodes
            .iter()
            .filter_map(|(id, x, node)| {
                let parts = self.editor.shapes().of(self.editor.assets_root(), node, x);
                let near = parts.iter().filter_map(|p| p.hit(from, way));
                Some((id, near.min_by(f32::total_cmp)?))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| (*id).clone())
    }

    /// The nodes whose middle is between two corners of a rectangle on
    /// screen.
    pub fn inside(&self, a: [f32; 2], b: [f32; 2]) -> Vec<String> {
        let within = |p: [f32; 2]| (0..2).all(|i| p[i] >= a[i].min(b[i]) && p[i] <= a[i].max(b[i]));
        let locked = view::id_set(&self.editor.state().locked);
        let index = xform::node_index(self.scene);
        self.world
            .iter()
            .filter(|(id, _)| !locked.contains(id.as_str()))
            .filter(|(id, x)| {
                let Some(node) = index.get(id.as_str()) else {
                    return false;
                };
                let parts = self.editor.shapes().of(self.editor.assets_root(), node, x);
                let middle = match shapes::bounds(&parts) {
                    Some((low, high)) => xform::mul(xform::add(low, high), 0.5),
                    None => x.translation,
                };
                self.view.project(middle).is_some_and(within)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The box around a selected node, turned as it is. A node without a
    /// shape gets one around what is in it.
    fn around(&self, nodes: &xform::Finder<'_>, id: &str, x: &Xform) -> Vec<ViewPaint> {
        let parts = solid_in(self.editor, nodes, self.world, id);
        let corners = parts.iter().flat_map(Placed::corners);
        match shapes::extent(corners.map(|c| x.inverse_point(c))) {
            Some(ends) => shapes::outline(self.view, ends, x, 1.5, SELECTED),
            None => Vec::new(),
        }
    }

    /// The boxes that a selected `ReflectionProbe` and `BouncedLight` cover.
    fn reach(&self, node: Option<&Node>, x: &Xform) -> Vec<ViewPaint> {
        let Some(node) = node else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut outline = |size: V3, at: &Xform| {
            if size != [0.0; 3] {
                let ends = (size.map(|a| a * -0.5), size.map(|a| a * 0.5));
                out.extend(shapes::outline(self.view, ends, at, 1.0, LINK));
            }
        };
        if let Some(probe) = node.components.get("ReflectionProbe") {
            outline(xform::read_n(probe.get("size"), [10.0, 4.0, 10.0]), x);
        }
        if let Some(light) = node.components.get("BouncedLight") {
            // This one doesn't turn and grow with its node.
            let at = Xform {
                translation: x.translation,
                ..Xform::IDENTITY
            };
            outline(xform::read_n(light.get("area"), [0.0; 3]), &at);
        }
        out
    }

    /// Everything, from back to front.
    pub fn paint(&self) -> Vec<ViewPaint> {
        let mut out = Vec::new();
        let selected = &self.editor.state().selection;
        let selection = view::id_set(selected);
        let index = xform::node_index(self.scene);
        // Lines from children to parents: of the selection, or of all when
        // nothing else shows what belongs together.
        for (id, x) in self.world {
            let Some(parent) = index.get(id.as_str()).and_then(|n| n.parent.as_ref()) else {
                continue;
            };
            let wanted = !self.drawn
                || selection.contains(id.as_str())
                || selection.contains(parent.as_str());
            if wanted
                && let Some(px) = self.world.get(parent)
                && let Some((a, b)) = self.view.project_segment(px.translation, x.translation)
            {
                out.push(ViewPaint::Line {
                    a,
                    b,
                    width: 1.0,
                    color: LINK,
                });
            }
        }
        let nodes = xform::Finder::new(self.scene, selected.len());
        for id in selected.iter().rev().take(MAX_BOXES) {
            if let Some(x) = self.world.get(id) {
                out.extend(self.around(&nodes, id, x));
                out.extend(self.reach(index.get(id.as_str()).copied(), x));
            }
        }
        // Far to near, selected last, so near and selected ones are on top.
        let mut ordered: Vec<_> = self
            .world
            .iter()
            .filter_map(|(id, x)| {
                let at = self.view.project(x.translation)?;
                self.on_screen(at).then(|| {
                    let selected = selection.contains(id.as_str());
                    (id, at, self.view.depth(x.translation), selected)
                })
            })
            .collect();
        ordered.sort_by(|a, b| a.3.cmp(&b.3).then(b.2.total_cmp(&a.2)));
        let mut labels: Vec<([f32; 2], String, bool)> = Vec::new();
        for (id, at, _, selected) in ordered {
            let Some(node) = index.get(id.as_str()) else {
                continue;
            };
            let visible = self.visible(node);
            if !visible {
                let name = icon(node);
                if name == GROUP {
                    out.push(ViewPaint::Marker {
                        at,
                        size: if selected { 9.0 } else { 7.0 },
                        color: if selected { SELECTED } else { MARKER },
                    });
                } else {
                    out.push(ViewPaint::Icon {
                        at,
                        name,
                        size: ICON,
                        color: if selected { SELECTED } else { icon_color(node) },
                    });
                }
            }
            if !self.drawn || (selected && !visible) {
                let name = if node.name.is_empty() { id } else { &node.name };
                labels.push((at, name.to_owned(), selected));
            }
        }
        view::labels(labels, &mut out);
        out
    }
}

/// How many of the selected nodes get a box, the last ones first: more are
/// only a tangle.
const MAX_BOXES: usize = 500;

/// What is solid of `id`, or, if it has no shape of its own, of the nodes
/// in it.
pub fn solid(
    editor: &Editor,
    scene: &Scene,
    world: &BTreeMap<String, Xform>,
    id: &str,
) -> Vec<Placed> {
    solid_in(editor, &xform::Finder::new(scene, 0), world, id)
}

fn solid_in(
    editor: &Editor,
    nodes: &xform::Finder<'_>,
    world: &BTreeMap<String, Xform>,
    id: &str,
) -> Vec<Placed> {
    let (shapes, assets) = (editor.shapes(), editor.assets_root());
    let one = |id: &str| match (nodes.get(id), world.get(id)) {
        (Some(node), Some(x)) => shapes.of(assets, node, x),
        _ => Vec::new(),
    };
    let own = one(id);
    if !own.is_empty() {
        return own;
    }
    let below = nodes.below(id);
    below.iter().flat_map(|id| one(id)).collect()
}

/// Where a ray first meets something that isn't in `except`: how far away
/// and which node.
pub fn meets(
    editor: &Editor,
    world: &BTreeMap<String, Xform>,
    (from, way): (V3, V3),
    except: &[String],
) -> Option<(f32, String)> {
    let (shapes, assets) = (editor.shapes(), editor.assets_root());
    let nodes = editor.scene().nodes.iter();
    nodes
        .filter(|node| !except.contains(&node.id))
        .filter_map(|node| {
            let parts = shapes.of(assets, node, world.get(&node.id)?);
            let near = parts.iter().filter_map(|p| p.hit(from, way));
            Some((near.min_by(f32::total_cmp)?, node.id.clone()))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// How far `id` is above what is below it, or above the ground at height 0;
/// less than nothing if it is in it.
pub fn above_ground(
    editor: &Editor,
    world: &BTreeMap<String, Xform>,
    id: &str,
) -> Result<f32, String> {
    let scene = editor.scene();
    let nodes = xform::Finder::new(scene, 0);
    let mut own = nodes.below(id);
    own.push(id.to_owned());
    let parts = own
        .iter()
        .flat_map(|id| match (nodes.get(id), world.get(id)) {
            (Some(node), Some(x)) => editor.shapes().of(editor.assets_root(), node, x),
            _ => Vec::new(),
        });
    let at = world.get(id).map_or([0.0; 3], |x| x.translation);
    let (low, high) = shapes::bounds(&parts.collect::<Vec<_>>()).unwrap_or((at, at));
    // From its top, so that a thing stuck in the floor comes out of it, at
    // its middle and near its corners: a crate may stand on an edge.
    let spots = [(0.5, 0.5), (0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.9, 0.9)];
    let below = spots.iter().filter_map(|(u, v)| {
        let x = low[0] + (high[0] - low[0]) * u;
        let z = low[2] + (high[2] - low[2]) * v;
        let ray = ([x, high[1] + 1e-3, z], [0.0, -1.0, 0.0]);
        Some(high[1] + 1e-3 - meets(editor, world, ray, &own)?.0)
    });
    let ground = match below.max_by(f32::total_cmp) {
        Some(height) => height,
        None if scene.nodes.iter().any(|n| {
            let has = |name: &&str| n.components.contains_key(*name);
            ["Terrain", "VoxelWorld"].iter().any(has)
        }) =>
        {
            return Err("only meshes, models and prefabs can be dropped on".into());
        }
        None => 0.0,
    };
    Ok(low[1] - ground)
}

/// How a drag changes the selection, in a few numbers beside the pointer.
pub fn readout(action: &crate::EditorAction, at: [f32; 2]) -> Option<ViewPaint> {
    use crate::EditorAction as A;
    let short = |v: f32| {
        let v = (v * 100.0).round() / 100.0;
        format!("{}", if v == 0.0 { 0.0 } else { v })
    };
    let text = match action {
        A::Translate { delta, .. } => {
            let moved = ["x", "y", "z"]
                .iter()
                .zip(delta)
                .filter(|(_, d)| **d != 0.0);
            let moved: Vec<String> = moved
                .map(|(axis, d)| format!("{axis} {}", short(*d)))
                .collect();
            moved.join("   ")
        }
        A::Rotate { degrees, .. } => format!("{}°", short(*degrees)),
        A::Scale { factor, .. } => {
            let same = factor.iter().all(|f| *f == factor[0]);
            let one = factor.iter().find(|f| **f != 1.0).unwrap_or(&1.0);
            format!("× {}", short(if same { factor[0] } else { *one }))
        }
        _ => return None,
    };
    Some(ViewPaint::Text {
        at: [at[0] + 18.0, at[1] - 18.0],
        text,
        color: LABEL,
    })
}

/// The components that the game's picture shows.
const SEEN: &[&str] = &[
    "Mesh",
    "Sprite",
    "Text",
    "TileMap",
    "TileWorld",
    "VoxelWorld",
    "Terrain",
    "Foliage",
    "Water",
];

/// Whether the picture shows a component: not a mesh without a model, or a
/// text without letters.
pub(crate) fn seen(name: &str, value: &Value) -> bool {
    SEEN.contains(&name)
        && value["shape"]["model"].as_str() != Some("")
        && (name != "Text" || value["text"].as_str() != Some(""))
}
