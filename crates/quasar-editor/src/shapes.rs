//! The solid shape of a node, for picking it where it is drawn, framing it
//! and putting things down on it. No GPU: a [`Shape`] is triangles, of a
//! built-in mesh or read from a model file.
//!
//! [`Shapes`] reads each model once, and again when its file changes; so it
//! does for the names of a model's clips and bones, and shaders.
use crate::view::{Rgba, ViewCamera, ViewPaint};
use crate::xform::{self, V3, Xform};
use quasar_assets::{AssetCache, AssetFiles};
use quasar_scene::{AssetResolver, Node, Scene, SceneError};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Triangle = [V3; 3];
/// The names of clips or bones, and when their files changed and how long they were.
type Names = (Vec<Option<(std::time::SystemTime, u64)>>, Vec<String>);

/// Triangles in a node's own space, and the box around them.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub min: V3,
    pub max: V3,
    triangles: Vec<Triangle>,
}

impl Shape {
    /// `None` for no triangles.
    pub fn new(triangles: Vec<Triangle>) -> Option<Self> {
        let (min, max) = extent(triangles.iter().flatten().copied())?;
        let finite = min.iter().chain(&max).all(|v| v.is_finite());
        finite.then_some(Self {
            min,
            max,
            triangles,
        })
    }

    /// How far along `way` (in lengths of it) a ray from `from` meets the
    /// shape first, from either side.
    pub fn hit(&self, from: V3, way: V3) -> Option<f32> {
        if !meets_box(self.min, self.max, from, way) {
            return None;
        }
        self.triangles
            .iter()
            .filter_map(|t| meets_triangle(t, from, way))
            .min_by(f32::total_cmp)
    }
}

/// The lowest and the highest of each coordinate of `points`.
pub fn extent(mut points: impl Iterator<Item = V3>) -> Option<(V3, V3)> {
    let first = points.next()?;
    Some(points.fold((first, first), |(mut low, mut high), p| {
        for i in 0..3 {
            low[i] = low[i].min(p[i]);
            high[i] = high[i].max(p[i]);
        }
        (low, high)
    }))
}

fn corners((min, max): (V3, V3)) -> [V3; 8] {
    std::array::from_fn(|i| std::array::from_fn(|k| if i >> k & 1 == 0 { min[k] } else { max[k] }))
}

/// The edges on screen of the box from `min` to `max`, placed `at`.
pub fn outline(
    view: &ViewCamera,
    ends: (V3, V3),
    at: &Xform,
    width: f32,
    color: Rgba,
) -> Vec<ViewPaint> {
    let c = corners(ends).map(|c| at.apply(c));
    let mut out = Vec::new();
    for i in 0..8 {
        for k in (0..3).filter(|k| i >> k & 1 == 0) {
            if let Some((a, b)) = view.project_segment(c[i], c[i | 1 << k]) {
                out.push(ViewPaint::Line { a, b, width, color });
            }
        }
    }
    out
}

fn meets_box(min: V3, max: V3, from: V3, way: V3) -> bool {
    let (mut enter, mut leave) = (0.0_f32, f32::INFINITY);
    for i in 0..3 {
        // Flat shapes have a box without thickness.
        let (low, high) = (min[i] - 1e-4, max[i] + 1e-4);
        if way[i].abs() < 1e-12 {
            if from[i] < low || from[i] > high {
                return false;
            }
            continue;
        }
        let (a, b) = ((low - from[i]) / way[i], (high - from[i]) / way[i]);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    enter <= leave
}

/// Möller and Trumbore's test, for both sides of the triangle.
fn meets_triangle([a, b, c]: &Triangle, from: V3, way: V3) -> Option<f32> {
    let (ab, ac) = (xform::sub(*b, *a), xform::sub(*c, *a));
    let p = xform::cross(way, ac);
    let det = xform::dot(ab, p);
    if det == 0.0 {
        return None;
    }
    let s = xform::sub(from, *a);
    let u = xform::dot(s, p) / det;
    let q = xform::cross(s, ab);
    let v = xform::dot(way, q) / det;
    let t = xform::dot(ac, q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

/// A shape and where it is.
#[derive(Clone, Debug)]
pub struct Placed {
    pub shape: Arc<Shape>,
    pub at: Xform,
}

impl Placed {
    /// How far away a ray (with `way` one long) meets it.
    pub fn hit(&self, from: V3, way: V3) -> Option<f32> {
        // The same line in the shape's space, where distances along it stay
        // the same numbers.
        let start = self.at.inverse_point(from);
        let end = self.at.inverse_point(xform::add(from, way));
        self.shape.hit(start, xform::sub(end, start))
    }

    /// The corners of its box in the world.
    pub fn corners(&self) -> [V3; 8] {
        corners((self.shape.min, self.shape.max)).map(|c| self.at.apply(c))
    }
}

/// The box around `parts` in the world.
pub fn bounds(parts: &[Placed]) -> Option<(V3, V3)> {
    extent(parts.iter().flat_map(Placed::corners))
}

/// The shapes of the nodes of a project (see the module docs).
#[derive(Default)]
pub struct Shapes {
    models: Mutex<AssetCache<Arc<Shape>>>,
    prefabs: Mutex<AssetCache<Arc<Scene>>>,
    clips: Mutex<BTreeMap<PathBuf, Names>>,
    bones: Mutex<BTreeMap<PathBuf, Names>>,
    #[cfg(feature = "gui")]
    shaders: Mutex<AssetCache<quasar_render_3d::MaterialShader>>,
}

impl std::fmt::Debug for Shapes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shapes").finish_non_exhaustive()
    }
}

impl Shapes {
    fn scene(&self, files: &AssetFiles, path: &str) -> Result<Arc<Scene>, String> {
        let mut all = self.prefabs.lock().unwrap_or_else(|e| e.into_inner());
        let read = |files: &AssetFiles, path: &str| files.scene(path).map(Arc::new);
        let found = all.get(files, path, |f, p| read(f, p).map_err(|e| e.to_string()));
        found.content.clone()
    }

    /// The names of the clips in the model or sprite sheet at `path` in the
    /// asset folder `root`; none when it can't be read.
    pub fn clip_names(&self, root: &Path, path: &str) -> Vec<String> {
        let read = |root: &Path, path: &str| {
            let clips = crate::assets::clips(root, path)?;
            Ok(clips.into_iter().map(|clip| clip.name).collect())
        };
        names(&self.clips, (root, path), read)
    }

    /// The shader of materials at `path`, WGSL or a graph, or what is wrong with it.
    #[cfg(feature = "gui")]
    pub fn shader(
        &self,
        files: &AssetFiles,
        path: &str,
    ) -> Result<quasar_render_3d::MaterialShader, String> {
        let mut all = self.shaders.lock().unwrap_or_else(|e| e.into_inner());
        let found = all.get(files, path, |files, path| {
            let mut read = |path: &str| files.read_text(path).map_err(|e| e.message().to_owned());
            let text = quasar_shader_graph::source_of(path, &mut read)?;
            quasar_render_3d::MaterialShader::new(&text).map_err(|e| e.to_string())
        });
        found.content.clone()
    }

    /// The names of the bones in the model at `path` in the asset folder
    /// `root`, or of all its nodes when it has no bones; none when it can't be
    /// read.
    pub fn bone_names(&self, root: &Path, path: &str) -> Vec<String> {
        names(&self.bones, (root, path), crate::assets::bones)
    }
}

/// What `known` has for the file `path` in `root`, read again when it changed.
fn names(
    known: &Mutex<BTreeMap<PathBuf, Names>>,
    (root, path): (&Path, &str),
    read: impl Fn(&Path, &str) -> Result<Vec<String>, String>,
) -> Vec<String> {
    let stamp = crate::assets::stamp(root, path);
    let file = root.join(path);
    let mut all = known.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((seen, names)) = all.get(&file)
        && *seen == stamp
    {
        return names.clone();
    }
    let names = read(root, path).unwrap_or_default();
    all.insert(file, (stamp, names.clone()));
    names
}

/// The project's scenes, each read once.
struct Prefabs<'a> {
    shapes: &'a Shapes,
    files: &'a AssetFiles,
}

impl AssetResolver for Prefabs<'_> {
    fn exists(&self, path: &str) -> bool {
        self.files.exists(path)
    }
    fn scene(&self, path: &str) -> Result<Scene, SceneError> {
        let scene = self.shapes.scene(self.files, path);
        scene.map(|s| (*s).clone()).map_err(SceneError::Corrupt)
    }
}

impl Shapes {
    /// What has a shape of `node`, which stands at `at`: its mesh, sprite or
    /// text, and what is inside it if it is a prefab. Nothing for lights,
    /// cameras and other things without a shape.
    pub fn of(&self, assets: &AssetFiles, node: &Node, at: &Xform) -> Vec<Placed> {
        let mut out = Vec::new();
        self.own(assets, &node.components, at, &mut out);
        if let Some(instance) = &node.instance {
            self.prefab(assets, instance, at, &mut out);
        }
        out
    }

    fn prefab(
        &self,
        assets: &AssetFiles,
        instance: &quasar_scene::Instance,
        at: &Xform,
        out: &mut Vec<Placed>,
    ) {
        let resolver = Prefabs {
            shapes: self,
            files: assets,
        };
        // The scene's own expansion puts overrides and prefabs in prefabs in
        // their places.
        let mut alone = Scene::new("shape");
        alone.nodes.push(Node {
            id: "it".into(),
            instance: Some(instance.clone()),
            ..Node::default()
        });
        let Ok(nodes) = alone.flatten(&resolver) else {
            return;
        };
        let mut places: BTreeMap<&str, Xform> = BTreeMap::new();
        for node in &nodes {
            let own = node.components.get(xform::TRANSFORM);
            let own = own.map(Xform::from_value).unwrap_or_default();
            let place = match node.parent.as_deref().and_then(|p| places.get(p)) {
                Some(parent) => parent.then(&own),
                None => *at,
            };
            places.insert(&node.path, place);
            self.own(assets, &node.components, &place, out);
        }
    }

    /// The height of the lowest point of a model or a scene file, in its own
    /// space; 0 if it has no shape.
    pub fn lowest(&self, assets: &AssetFiles, file: &str) -> f32 {
        let mut node = Node::default();
        if file.ends_with(".scene.json") {
            node.instance = Some(quasar_scene::Instance {
                scene: file.into(),
                overrides: BTreeMap::new(),
            });
        } else {
            let mesh = serde_json::json!({"shape": {"model": file}});
            node.components.insert("Mesh".into(), mesh);
        }
        bounds(&self.of(assets, &node, &Xform::IDENTITY)).map_or(0.0, |(low, _)| low[1])
    }

    /// Whether a picture of the scene shows something of `node`.
    pub fn visible(&self, assets: &AssetFiles, node: &Node) -> bool {
        let has = |node: &Node| {
            let mut all = node.components.iter();
            all.any(|(name, value)| crate::marks::seen(name, value))
        };
        has(node)
            || node.instance.as_ref().is_some_and(|instance| {
                let inside = self.scene(assets, &instance.scene);
                // What prefabs in it show isn't looked at.
                inside.is_ok_and(|s| s.nodes.iter().any(|n| has(n) || n.instance.is_some()))
            })
    }

    /// The shapes of one node's own components.
    fn own(
        &self,
        assets: &AssetFiles,
        components: &BTreeMap<String, Value>,
        at: &Xform,
        out: &mut Vec<Placed>,
    ) {
        if let Some(shape) = self.mesh(assets, components.get("Mesh")) {
            out.push(Placed { shape, at: *at });
        }
        let mut card = |[width, height]: [f32; 2]| {
            out.push(Placed {
                shape: built_in("quad"),
                at: Xform {
                    scale: xform::mul3(at.scale, [width, height, 1.0]),
                    ..*at
                },
            });
        };
        if let Some(sprite) = components.get("Sprite") {
            card(xform::read_n(sprite.get("size"), [1.0; 2]));
        }
        if let Some(text) = components.get("Text") {
            let letters = text["text"].as_str().unwrap_or("Text").chars().count();
            let height = text["size"].as_f64().unwrap_or(0.5) as f32;
            // About as wide as the letters are.
            card([height * 0.5 * letters.max(1) as f32, height]);
        }
    }

    fn mesh(&self, assets: &AssetFiles, mesh: Option<&Value>) -> Option<Arc<Shape>> {
        let shape = mesh?.get("shape");
        if let Some(model) = shape.and_then(|s| s["model"].as_str()) {
            if model.is_empty() {
                return None;
            }
            let mut all = self.models.lock().unwrap_or_else(|e| e.into_inner());
            let found = all.get(assets, model, |files, model| {
                let shape = Shape::new(crate::assets::model_triangles(files, model)?);
                shape.map(Arc::new).ok_or_else(|| "has no shape".into())
            });
            return found.content.clone().ok();
        }
        Some(built_in(shape.and_then(Value::as_str).unwrap_or("cube")))
    }
}

/// The shapes of `quasar_components::Shape`.
fn built_in(name: &str) -> Arc<Shape> {
    static ALL: std::sync::OnceLock<BTreeMap<&str, Arc<Shape>>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| {
        let ring = |i: usize, r: f32, y: f32| {
            let angle = i as f32 / 24.0 * std::f32::consts::TAU;
            [r * angle.cos(), y, r * angle.sin()]
        };
        let quad = |[a, b, c, d]: [V3; 4]| [[a, b, c], [a, c, d]];
        // Rings of (radius, height), joined.
        let turned = |rings: &[(f32, f32)]| -> Vec<Triangle> {
            let mut out = Vec::new();
            for pair in rings.windows(2) {
                let ((r, y), (s, z)) = (pair[0], pair[1]);
                for i in 0..24 {
                    out.extend(quad([
                        ring(i, r, y),
                        ring(i + 1, r, y),
                        ring(i + 1, s, z),
                        ring(i, s, z),
                    ]));
                }
            }
            out
        };
        let h = 0.5;
        let mut cube = Vec::new();
        for axis in 0..3 {
            for side in [-h, h] {
                let corner = |u: f32, v: f32| {
                    let mut p = [side; 3];
                    p[(axis + 1) % 3] = u;
                    p[(axis + 2) % 3] = v;
                    p
                };
                cube.extend(quad([
                    corner(-h, -h),
                    corner(h, -h),
                    corner(h, h),
                    corner(-h, h),
                ]));
            }
        }
        let globe: Vec<(f32, f32)> = (0..=12)
            .map(|i| {
                let angle = i as f32 / 12.0 * std::f32::consts::PI;
                (h * angle.sin(), -h * angle.cos())
            })
            .collect();
        let plane = quad([[-h, 0.0, -h], [h, 0.0, -h], [h, 0.0, h], [-h, 0.0, h]]);
        let card = quad([[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0], [-h, h, 0.0]]);
        [
            ("cube", cube),
            ("sphere", turned(&globe)),
            ("cylinder", turned(&[(0.0, -h), (h, -h), (h, h), (0.0, h)])),
            ("plane", plane.to_vec()),
            ("quad", card.to_vec()),
        ]
        .into_iter()
        .map(|(name, t)| (name, Arc::new(Shape::new(t).expect("has triangles"))))
        .collect()
    });
    all.get(name).unwrap_or(&all["cube"]).clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(mesh: Value) -> Node {
        let mut node = Node {
            id: "it".into(),
            ..Node::default()
        };
        node.components.insert("Mesh".into(), mesh);
        node
    }

    #[test]
    fn a_ray_meets_the_built_in_shapes_where_they_are_drawn() {
        let shapes = Shapes::default();
        let at = Xform {
            translation: [10.0, 0.0, 0.0],
            scale: [2.0, 4.0, 2.0],
            ..Xform::IDENTITY
        };
        let down = |shape: &str, x: f32| {
            let parts = shapes.of(
                &AssetFiles::from("."),
                &node(json!({ "shape": shape })),
                &at,
            );
            parts[0].hit([x, 10.0, 0.1], [0.0, -1.0, 0.0])
        };
        let near = |a: Option<f32>, b: f32| (a.unwrap() - b).abs() < 0.05;
        assert!(near(down("cube", 10.9), 8.0));
        assert!(near(down("cylinder", 10.5), 8.0));
        assert!(near(down("plane", 10.9), 10.0));
        assert!(near(down("sphere", 10.0), 8.0));
        // Beside the round ones, but in their box.
        let corner = |shape: &str| {
            let parts = shapes.of(
                &AssetFiles::from("."),
                &node(json!({ "shape": shape })),
                &at,
            );
            parts[0].hit([10.9, 10.0, 0.9], [0.0, -1.0, 0.0])
        };
        assert!(corner("cube").is_some());
        assert_eq!(corner("sphere"), None);
        assert_eq!(corner("cylinder"), None);
        assert_eq!(down("cube", 11.1), None);
        // Behind is not in front.
        let parts = shapes.of(&AssetFiles::from("."), &node(json!({})), &at);
        assert_eq!(parts[0].hit([10.0, 10.0, 0.0], [0.0, 1.0, 0.0]), None);
        let (low, high) = bounds(&parts).unwrap();
        assert_eq!((low, high), ([9.0, -2.0, -1.0], [11.0, 2.0, 1.0]));
    }

    #[test]
    fn a_prefab_is_as_solid_as_what_is_in_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("lamp.scene.json"),
            r#"{"format": 1, "name": "lamp", "nodes": [
                {"id": "post", "components": {"Transform": {"translation": [0, 2, 0]}, "Mesh": {}}},
                {"id": "top", "parent": "post", "components": {
                    "Transform": {"translation": [0, 3, 0]}, "Mesh": {"shape": "sphere"}}}
            ]}"#,
        )
        .unwrap();
        let assets = AssetFiles::folder(dir.path());
        let mut lamp = Node {
            id: "lamp".into(),
            instance: Some(quasar_scene::Instance {
                scene: "lamp.scene.json".into(),
                overrides: BTreeMap::new(),
            }),
            ..Node::default()
        };
        let shapes = Shapes::default();
        let at = Xform {
            translation: [5.0, 0.0, 0.0],
            ..Xform::IDENTITY
        };
        let parts = shapes.of(&assets, &lamp, &at);
        assert_eq!(bounds(&parts).unwrap().0, [4.5, 1.5, -0.5]);
        assert_eq!(bounds(&parts).unwrap().1[1], 5.5);
        lamp.instance
            .as_mut()
            .unwrap()
            .overrides
            .insert("post:Transform.translation".into(), json!([0.0, 0.0, 0.0]));
        let parts = shapes.of(&assets, &lamp, &at);
        assert_eq!(bounds(&parts).unwrap().0[1], -0.5);
    }
}
