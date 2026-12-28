//! Seeing where agents can walk while editing (feature `navigation`).
//!
//! With the tool `navigation` the viewport shows everywhere the selected
//! `Agent` can be, or the only one of the scene. A click shows the way it
//! would take there. All of it comes from the colliders, tile maps, landscapes
//! and waters of the scene, as in the game, and follows every edit. What the
//! game only makes while it runs is not there.
//!
//! With the tool `navlink` a click puts the other end of the selected `NavLink`
//! there.
//!
//! - `navigation.path {node?, from?, to}` tells the way of an agent.
//! - `navigation.mesh {node?, file?, least?, most?}` makes a navigation mesh
//!   for an agent and writes it into a file of the asset folder.
use super::nodes::lock;
use super::play::PlayCopies;
use super::{GameApp, vec3_arg};
use crate::play::AppFactory;
use crate::plugin::{EditorPlugin, PanelItem, ToolInput, ViewportTool};
use crate::view::{Rgba, Surface, ViewCamera, ViewPaint};
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_components::{AssetRoot, GlobalTransform, InLevel};
use quasar_ecs::prelude::Entity;
use quasar_math::Vec3;
use quasar_scene::ecs::SceneId;
use quasar_scene::{AssetFiles, Scene};
use quasar_systems::navigation::{Agent, NavMesh, Navigation};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The tool, and what its button says.
const TOOL: &str = "navigation";
const COMPONENT: &str = "Agent";

/// The tool that puts the end of a link.
const LINK_TOOL: &str = "navlink";
const LINK: &str = "NavLink";

const FLOOR: Rgba = [40, 150, 255, 75];
const INNER: Rgba = [140, 205, 255, 130];
const RIM: Rgba = [170, 225, 255, 235];
const WAY: Rgba = [255, 214, 64, 255];

/// A scene as one of its agents sees it.
struct Known {
    navigation: Navigation,
    agent: Agent,
    entity: Entity,
    at: Vec3,
}

/// What a [`Known`] is made from, for any thread.
struct Recipe {
    make: AppFactory,
    assets: AssetFiles,
    scene: Scene,
    /// Files with unsaved changes, until they are read.
    _copies: Option<PlayCopies>,
    node: String,
}

impl Recipe {
    fn new(editor: &Editor, node: &str) -> Result<Self, String> {
        let game = editor.extension::<GameApp>();
        let copies = PlayCopies::of(editor)?;
        let scene = copies.as_ref().map_or(editor.scene(), |c| &c.scene);
        Ok(Self {
            make: game.ok_or("the editor does not know the game")?.0.clone(),
            assets: editor.assets().clone(),
            scene: scene.clone(),
            _copies: copies,
            node: node.to_owned(),
        })
    }

    fn cook(self) -> Result<Known, String> {
        let mut app = (self.make)();
        app.insert_resource(AssetRoot(self.assets.clone()));
        let world = app.world_mut();
        let mut nodes = (self.scene.flatten(&self.assets)).map_err(|e| e.to_string())?;
        if let Some(types) = world.get_resource::<quasar_reflect::TypeRegistry>() {
            for node in &mut nodes {
                node.components.retain(|name, _| types.get(name).is_some());
            }
        }
        quasar_scene::ecs::spawn(world, &nodes).map_err(|e| e.to_string())?;
        let mut found = world.query::<(Entity, &SceneId, &Agent)>();
        let found = found.iter(world).find(|(_, id, _)| id.0 == self.node);
        let missing = || format!("'{}' has no {COMPONENT}", self.node);
        let (entity, _, agent) = found.ok_or_else(missing)?;
        let agent = agent.clone();
        let level = |world: &quasar_ecs::prelude::World| world.get::<InLevel>(entity).copied();
        let level = level(world).unwrap_or_default();
        let navigation = Navigation::look_at(world, level);
        let place = world.get::<GlobalTransform>(entity);
        Ok(Known {
            navigation: navigation.ok_or("the game has no PhysicsPlugin")?,
            agent,
            entity,
            at: place.map_or(Vec3::ZERO, GlobalTransform::translation),
        })
    }
}

impl Known {
    fn mesh(&self, least: Vec3, most: Vec3) -> Option<NavMesh> {
        let like = Some(self.entity);
        self.navigation.mesh(&self.agent, like, least, most)
    }
}

/// Everywhere an agent can be, to look at.
struct Floor {
    mesh: NavMesh,
    surface: Arc<Surface>,
}

type Key = ((u64, u64), String);

/// What the viewport shows. An extension of the [`Editor`].
#[derive(Default)]
struct Shown(Mutex<State>);

#[derive(Default)]
struct State {
    /// What `floor` is of, or is going to be of.
    key: Option<Key>,
    coming: Option<Receiver<Result<Option<Floor>, String>>>,
    floor: Option<Floor>,
    problem: Option<String>,
    way: Option<(Key, Vec<Vec3>)>,
}

impl State {
    /// Takes in what a thread found, and tells whether none is left to wait
    /// for.
    fn has_come(&mut self, wait: Duration) -> bool {
        let Some(coming) = &self.coming else {
            return true;
        };
        match coming.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => return false,
            Ok(Ok(floor)) => (self.floor, self.problem) = (floor, None),
            Ok(Err(problem)) => (self.floor, self.problem) = (None, Some(problem)),
            Err(RecvTimeoutError::Disconnected) => {
                let problem = "the game stopped while its scene was looked at".to_owned();
                (self.floor, self.problem) = (None, Some(problem));
            }
        }
        self.coming = None;
        true
    }

    /// Starts to look at the scene anew if it changed. What was there stays
    /// until then.
    fn follow(&mut self, editor: &Editor, node: &str) {
        if !self.has_come(Duration::ZERO) {
            return;
        }
        let key = key(editor, node);
        if self.key.as_ref() == Some(&key) {
            return;
        }
        if self.key.as_ref().is_some_and(|old| old.1 != key.1) {
            self.floor = None;
        }
        self.key = Some(key);
        match Recipe::new(editor, node) {
            Ok(recipe) => {
                let (send, coming) = channel();
                std::thread::spawn(move || {
                    let floor = recipe.cook().map(|known| {
                        let mesh = known.mesh(Vec3::NEG_INFINITY, Vec3::INFINITY);
                        mesh.map(Floor::new)
                    });
                    let _ = send.send(floor);
                });
                self.coming = Some(coming);
                // Most levels are done before anyone would see it.
                self.has_come(Duration::from_millis(100));
            }
            Err(problem) => (self.floor, self.problem) = (None, Some(problem)),
        }
    }
}

fn key(editor: &Editor, node: &str) -> Key {
    (editor.scene_key(), node.to_owned())
}

impl Floor {
    fn new(mesh: NavMesh) -> Self {
        let surface = Arc::new(surface(&mesh));
        Self { mesh, surface }
    }

    /// Where a ray first meets it.
    fn hit(&self, from: Vec3, along: Vec3) -> Option<Vec3> {
        let corner = |i: u32| Vec3::from(self.mesh.vertices()[i as usize]);
        let hits = self.mesh.triangles().iter().filter_map(|t| {
            let [a, b, c] = t.map(corner);
            let (u, v) = (b - a, c - a);
            let across = along.cross(v);
            let size = u.dot(across);
            let s = (from - a).dot(across) / size;
            let up = (from - a).cross(u);
            let t = along.dot(up) / size;
            let far = v.dot(up) / size;
            (s >= 0.0 && t >= 0.0 && s + t <= 1.0 && far > 0.0).then_some(far)
        });
        hits.min_by(f32::total_cmp).map(|far| from + along * far)
    }
}

/// The triangles with thin lines between them and a clear one around them.
fn surface(mesh: &NavMesh) -> Surface {
    /// How far it is above the ground, so that it is seen.
    const ABOVE: f32 = 0.04;
    let at = |i: u32| Vec3::from(mesh.vertices()[i as usize]) + Vec3::Y * ABOVE;
    let mut out = Surface::default();
    let mut sides: HashMap<[u32; 2], u32> = HashMap::new();
    for t in mesh.triangles() {
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            *sides.entry([a.min(b), a.max(b)]).or_default() += 1;
        }
    }
    // More would be too much for the graphics card, and to look at.
    let lines = mesh.triangles().len() < 30_000;
    for t in mesh.triangles() {
        out.add(t.map(at), FLOOR);
        for i in 0..3 {
            let (a, b, c) = (t[i], t[(i + 1) % 3], at(t[(i + 2) % 3]));
            let shared = sides[&[a.min(b), a.max(b)]] > 1;
            if shared && !lines {
                continue;
            }
            let (color, wide) = if shared { (INNER, 0.015) } else { (RIM, 0.05) };
            let (a, b) = (at(a), at(b));
            let along = (b - a).normalize_or_zero();
            let inside = c - a;
            let deep = inside - along * inside.dot(along);
            // Corners as pointed as those of the triangle.
            let part = (wide / deep.length().max(1e-6)).min(1.0);
            let lift = Vec3::Y * 0.005;
            let (p, q) = (a.lerp(c, part) + lift, b.lerp(c, part) + lift);
            let (a, b) = (a + lift, b + lift);
            out.add([a, b, q], color);
            out.add([a, q, p], color);
        }
    }
    out
}

/// The nodes with an agent.
fn nodes(editor: &Editor) -> impl Iterator<Item = &str> {
    let has = |n: &&quasar_scene::Node| n.components.contains_key(COMPONENT);
    let nodes = editor.scene().nodes.iter().filter(has);
    nodes.map(|n| n.id.as_str())
}

/// The agent that is meant: the one named, the selected one, or the first.
fn target<'a>(editor: &'a Editor, args: &Value) -> Result<&'a str, String> {
    if let Some(name) = args.get("node").and_then(Value::as_str) {
        let found = nodes(editor).find(|n| *n == name);
        return found.ok_or_else(|| format!("'{name}' has no {COMPONENT}"));
    }
    let selected = &editor.state().selection;
    let chosen = nodes(editor).find(|n| selected.iter().any(|s| s == n));
    let first = chosen.or_else(|| nodes(editor).next());
    first.ok_or_else(|| "the scene has no Agent".into())
}

fn path(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let node = target(editor, args)?.to_owned();
    let to = Vec3::from(vec3_arg(args, "to")?);
    let known = Recipe::new(editor, &node)?.cook()?;
    let from = match args.get("from") {
        Some(_) => Vec3::from(vec3_arg(args, "from")?),
        None => known.at,
    };
    let like = Some(known.entity);
    let found = known.navigation.find_path(&known.agent, like, from, to);
    let (way, arrives) =
        found.ok_or_else(|| format!("'{node}' can't stand at {:?}", from.to_array()))?;
    let length: f32 = way.windows(2).map(|w| w[0].distance(w[1])).sum();
    let short = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let corners = way.iter().map(|p| p.to_array().map(short));
    let corners: Vec<[f64; 3]> = corners.collect();
    let key = key(editor, &node);
    if let Some(shown) = editor.extension::<Shown>() {
        lock(&shown.0).way = Some((key, way));
    }
    Ok(json!({"node": node, "arrives": arrives, "length": short(length), "corners": corners}))
}

fn mesh(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let node = target(editor, args)?.to_owned();
    let corner = |key: &str, all: Vec3| match args.get(key) {
        None | Some(Value::Null) => Ok(all),
        Some(_) => vec3_arg(args, key).map(Vec3::from),
    };
    let least = corner("least", Vec3::NEG_INFINITY)?;
    let most = corner("most", Vec3::INFINITY)?;
    let file = match args.get("file").and_then(Value::as_str) {
        None => None,
        Some(file) => Some(crate::docs::clean_path(file)?),
    };
    let known = Recipe::new(editor, &node)?.cook()?;
    let made = known.mesh(least, most);
    let made = made.ok_or("a 2D game has no navigation meshes")?;
    if made.triangles().is_empty() {
        return Err(format!("there is nowhere '{node}' can stand"));
    }
    if let Some(file) = &file {
        let text = serde_json::to_string(&made).map_err(|e| e.to_string())?;
        crate::docs::save(&editor.assets_root().join(file), text.as_bytes())?;
    }
    let (corners, triangles) = (made.vertices().len(), made.triangles().len());
    Ok(json!({"node": node, "file": file, "corners": corners, "triangles": triangles}))
}

fn is_active(editor: &Editor) -> bool {
    matches!(editor.state().tool.as_deref(), Some(TOOL | LINK_TOOL))
}

fn is_busy(editor: &Editor) -> bool {
    let shown = editor.extension::<Shown>().filter(|_| is_active(editor));
    shown.is_some_and(|shown| lock(&shown.0).coming.is_some())
}

fn paint(editor: &Editor, view: &ViewCamera) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let (true, Some(shown)) = (is_active(editor), editor.extension::<Shown>()) else {
        return out;
    };
    let mut state = lock(&shown.0);
    let Ok(node) = target(editor, &Value::Null) else {
        return out;
    };
    state.follow(editor, node);
    if let Some(floor) = &state.floor {
        out.push(ViewPaint::Surface(floor.surface.clone()));
    }
    if let Some((key, way)) = &state.way
        && *key == self::key(editor, node)
    {
        for ends in way.windows(2) {
            let [a, b] = [ends[0], ends[1]].map(|p| (p + Vec3::Y * 0.1).to_array());
            if let Some((a, b)) = view.project_segment(a, b) {
                out.push(ViewPaint::Line {
                    a,
                    b,
                    width: 4.0,
                    color: WAY,
                });
            }
        }
        let corners = way.iter().filter_map(|p| view.project(p.to_array()));
        out.extend(corners.map(|at| ViewPaint::Marker {
            at,
            size: 8.0,
            color: WAY,
        }));
    }
    let links = editor.state().tool.as_deref() == Some(LINK_TOOL);
    let says = match (&state.problem, &state.floor, &state.coming) {
        _ if links => Some("Click where the link leads.".to_owned()),
        (Some(problem), ..) => Some(problem.clone()),
        (None, None, Some(_)) => Some(format!("Looking where '{node}' can walk...")),
        (None, None, None) => Some("Click where it is to go.".to_owned()),
        _ => None,
    };
    out.extend(says.map(|text| ViewPaint::Text {
        at: [view.rect.x + 12.0, view.rect.y + 12.0],
        text,
        color: WAY,
    }));
    out
}

fn rounded(at: [f32; 3]) -> [f32; 3] {
    at.map(|v| (v * 1000.0).round() / 1000.0)
}

/// Where a click is on the ground that agents walk on.
fn clicked(editor: &Editor, input: &ToolInput) -> Option<[f32; 3]> {
    let ground = *input.ground.last()?;
    let (from, along) = *input.rays.last()?;
    let shown = editor.extension::<Shown>()?;
    match &lock(&shown.0).floor {
        Some(floor) => Some(floor.hit(from.into(), along.into())?.to_array()),
        None => ground,
    }
}

/// The selected node with a link.
fn link(editor: &Editor) -> Option<&str> {
    let has = |n: &&quasar_scene::Node| n.components.contains_key(LINK);
    let selected = &editor.state().selection;
    let mut links = editor.scene().nodes.iter().filter(has);
    let link = links.find(|n| selected.contains(&n.id))?;
    Some(link.id.as_str())
}

/// A click puts the end of the link there.
fn put_end(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let node = link(editor)?;
    let place = *crate::xform::world_transforms(editor.scene()).get(node)?;
    let to = rounded(place.inverse_point(clicked(editor, input)?));
    let address = format!("{node}:{LINK}.to");
    let args = json!({"op": "set_field", "address": address, "value": to});
    Some(ActionRequest::new("edit", args))
}

/// A click asks for the way there.
fn gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let node = target(editor, &Value::Null).ok()?;
    let to = rounded(clicked(editor, input)?);
    let args = json!({"node": node, "to": to});
    Some(ActionRequest::new("navigation.path", args))
}

/// See the [module](self).
#[derive(Clone, Copy, Debug, Default)]
pub struct NavigationPlugin;

impl EditorPlugin for NavigationPlugin {
    fn name(&self) -> &str {
        TOOL
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.set_extension(Shown::default());
        let point =
            json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        editor.register_action(
            ActionInfo::new(
                "navigation.path",
                "Tells the way that a node's Agent would take to a place, from where it is or 'from' another: its corners, its length and whether it arrives or only gets near. The scene is as it is now, before the game runs.",
                json!({"type": "object", "properties": {"node": {"type": "string"}, "from": point, "to": point},
                    "required": ["to"], "additionalProperties": false}),
                false,
            ),
            path,
        )?;
        editor.register_action(
            ActionInfo::new(
                "navigation.mesh",
                "Makes a navigation mesh of everywhere a node's Agent can be, in the whole scene or between the corners 'least' and 'most' of a box, and writes it into 'file' in the asset folder. Agents don't need one: it is for programs without the physics world.",
                json!({"type": "object", "properties": {"node": {"type": "string"}, "file": {"type": "string"}, "least": point, "most": point},
                    "additionalProperties": false}),
                false,
            ),
            mesh,
        )?;
        editor.add_tool(
            ViewportTool::new(TOOL, "Walkable", gesture)
                .useful_when(|e| nodes(e).next().is_some())
                .with_paint(|e, view, _| paint(e, view))
                .busy_while(is_busy)
                .with_animation(|e| is_busy(e).then_some(50)),
        );
        editor.add_tool(
            ViewportTool::new(LINK_TOOL, "Link end", put_end)
                .useful_when(|e| link(e).is_some())
                .with_paint(|e, view, _| paint(e, view))
                .busy_while(is_busy)
                .with_animation(|e| is_busy(e).then_some(50)),
        );
        editor.add_inspector(LINK, |editor, _, _| {
            vec![super::nodes::tool_button(editor, LINK_TOOL, "Set the end")]
        });
        editor.add_inspector(COMPONENT, |editor, node, _| {
            let file = format!("{node}.navmesh.json");
            let save = json!({"node": node, "file": file});
            vec![PanelItem::Row(vec![
                super::nodes::tool_button(editor, TOOL, "Show walkable"),
                PanelItem::ask(
                    "Save as mesh...",
                    ActionRequest::new("navigation.mesh", save),
                ),
            ])]
        });
        Ok(())
    }
}
