//! Landscape editing (feature `terrain`): the ground of a scene's `Terrain`s
//! and the plants of their `Foliage`.
//!
//! | Action | Does |
//! |---|---|
//! | `terrain.open {node?, plants?}` | makes the changes to a landscape, or to its plants, the active document |
//! | `terrain.sculpt {centers, mode?, radius?, soft?, strength?, height?, ground?}` | one stroke of a brush: raise, lower, flatten, smooth, roughen, paint, unpaint, cut or fill |
//! | `terrain.plant {centers, mode?, radius?, kind?, share?, size?, turn?}` | sows or clears plants, or puts single ones |
//! | `terrain.inspect {at}` | tells how high the ground is, what it is and what grows there |
//!
//! They work on the scene node `node`, else on the landscape that is
//! selected, or the only one. Places are `[x, z]` in the scene. Every stroke
//! is one undo step. What an action leaves out is as the tool is set
//! (`tool.set {"tool": "terrain.sculpt", "settings": {"radius": 12}}`).
//!
//! The changes are in the file that `Terrain::changes` or `Foliage::changes`
//! names, as text; the game reads it without the editor. `doc.edit` takes
//! `{"squares": {"x z": {...} | null}}`, which puts whole squares in place.
//!
//! **Viewport tools.** Both follow the pointer of a drag. With
//! `terrain.sculpt`, Shift does the opposite (lowers, takes paint away,
//! closes holes) and Ctrl smooths. With `terrain.plant`, Shift clears.
use super::nodes::{LOOK, free_file, lock, modified, set_button, tool_button};
use super::{GameApp, setting};
use crate::docs::{Document, DocumentKind, clean_path};
use crate::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
use crate::view::{HOT, ViewCamera, ViewPaint};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_components::{AssetRoot, Foliage, Terrain};
#[cfg(feature = "gui")]
use quasar_ecs::prelude::{Entity, World};
use quasar_math::Vec3;
use quasar_runtime::App;
use quasar_runtime::prelude::PreTick;
use quasar_systems::foliage::TerrainPlants;
use quasar_systems::terrain::{TerrainGenerators, TerrainLand};
use quasar_terrain::{Brush, Changes, Land, PlantKinds, Plants, Squares, Stroke};
use quasar_ui::property::PropertyValue;
use serde_json::{Map, Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime};

pub const SCULPT: &str = "terrain.sculpt";
pub const PLANT: &str = "terrain.plant";
/// What the sculpting brush can do.
pub const MODES: [&str; 9] = [
    "raise", "lower", "flatten", "smooth", "roughen", "paint", "unpaint", "cut", "fill",
];
pub const PLANT_MODES: [&str; 3] = ["sow", "clear", "add"];
/// The widest brush.
pub const MAX_RADIUS: f32 = 200.0;
/// How far a pointer reaches.
const REACH: f32 = 20_000.0;
/// Most places that a stroke touches.
const MOST: usize = 4096;

/// The two things of a landscape that are edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Ground,
    Plants,
}

impl Part {
    fn component(self) -> &'static str {
        match self {
            Self::Ground => "Terrain",
            Self::Plants => "Foliage",
        }
    }

    /// The kind of its documents.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Ground => "terrain",
            Self::Plants => "plants",
        }
    }

    /// How their names end.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Ground => ".terrain.json",
            Self::Plants => ".plants.json",
        }
    }
}

/// The open file with what was changed in a landscape or its plants.
pub struct SquaresDoc {
    pub squares: Squares,
    /// Different for each that was read.
    id: u64,
    /// Which squares were changed, one after the other.
    log: Vec<(i32, i32)>,
}

impl SquaresDoc {
    fn new(squares: Squares) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            squares,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            log: Vec::new(),
        }
    }
}

impl Document for SquaresDoc {
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let squares = op.get("squares").and_then(Value::as_object);
        let squares = squares.ok_or("give the 'squares' to change")?;
        let mut new = Vec::new();
        for (at, square) in squares {
            let place = Squares::place(at).ok_or_else(|| format!("'{at}' is not 'x z'"))?;
            if !(square.is_object() || square.is_null()) {
                return Err(format!("square {at} must be an object or null"));
            }
            new.push((at, place, (!square.is_null()).then(|| square.clone())));
        }
        let mut undo = Map::new();
        for (at, place, square) in new {
            if self.squares.0.get(&place) == square.as_ref() {
                continue;
            }
            let old = self.squares.set(place, square);
            undo.insert(at.clone(), old.unwrap_or(Value::Null));
            self.log.push(place);
        }
        if undo.is_empty() {
            return Ok(Value::Null);
        }
        Ok(json!({ "squares": undo }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.squares.to_json().into_bytes())
    }

    fn summary(&self) -> Value {
        json!({"squares": self.squares.0.len()})
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Where the changes came from that a [`Live`] has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    Nothing,
    File(Option<SystemTime>),
    /// An open document, and how much of its log.
    Doc(u64, usize),
}

/// A landscape of the scene as it is now, with what is not saved yet.
struct Live {
    of: (Terrain, Option<Foliage>),
    files: Vec<Option<SystemTime>>,
    looked: Instant,
    land: Land,
    plants: Option<Plants>,
    seen: [Seen; 2],
    /// Goes up with every change.
    version: u64,
    problems: Vec<String>,
    /// The squares of each part that could not be read, and why.
    unread: [BTreeMap<(i32, i32), String>; 2],
}

/// The landscapes of the edited scene. An extension of the [`Editor`].
#[derive(Default)]
pub struct Lands(Mutex<BTreeMap<String, Live>>);

fn component<T: serde::de::DeserializeOwned>(
    editor: &Editor,
    node: &str,
    name: &str,
) -> Result<Option<T>, String> {
    let found = editor.scene().node(node).ok_or("no such node")?;
    let read = |v: &Value| serde_json::from_value(v.clone());
    let read = found.components.get(name).map(read).transpose();
    read.map_err(|e| format!("{node}: {name}: {e}"))
}

/// The nodes with a landscape.
fn nodes(editor: &Editor) -> Vec<String> {
    let has = |n: &&quasar_scene::Node| n.components.contains_key("Terrain");
    let nodes = editor.scene().nodes.iter().filter(has);
    nodes.map(|n| n.id.clone()).collect()
}

/// The landscape that an action or a tool is about.
fn target(editor: &Editor, args: &Value) -> Result<String, String> {
    if let Some(node) = args.get("node").and_then(Value::as_str) {
        return Ok(node.to_owned());
    }
    let nodes = nodes(editor);
    let selected = &editor.state().selection;
    if let Some(node) = nodes.iter().find(|n| selected.contains(n)) {
        return Ok(node.clone());
    }
    match &nodes[..] {
        [] => Err("add a Terrain to a node first".into()),
        [only] => Ok(only.clone()),
        _ => Err("the scene has several landscapes: name a 'node'".into()),
    }
}

/// The names of the game's generators. An extension of the [`Editor`].
struct Generators(OnceLock<Vec<String>>);

/// What a `Terrain`'s `generator` can be, besides empty.
pub fn generators(editor: &Editor) -> Vec<String> {
    let names = || {
        let Some(game) = editor.extension::<GameApp>() else {
            return Vec::new();
        };
        let mut app = (game.0)();
        let all = app.world_mut().get_resource_or_init::<TerrainGenerators>();
        all.names().map(str::to_owned).collect()
    };
    let known = editor.extension::<Generators>();
    known.map_or_else(Vec::new, |known| known.0.get_or_init(names).clone())
}

/// Where the middle of a node's landscape is.
fn place(editor: &Editor, node: &str) -> Vec3 {
    let mut all = crate::xform::world_transforms(editor.scene());
    all.remove(node).unwrap_or_default().translation.into()
}

/// The file of a part, as documents name it.
fn file_of(live: &Live, part: Part) -> Option<String> {
    let changes = match part {
        Part::Ground => &live.of.0.changes,
        Part::Plants => &live.of.1.as_ref()?.changes,
    };
    clean_path(changes).ok()
}

/// Makes a landscape the way the game does, without its changes.
fn make(editor: &Editor, of: &(Terrain, Option<Foliage>)) -> Result<Live, String> {
    let mut app = match editor.extension::<GameApp>() {
        Some(game) => (game.0)(),
        None => App::new(),
    };
    app.add_plugins(quasar_systems::terrain::TerrainPlugin);
    let root = editor.assets_root();
    let world = app.world_mut();
    world.insert_resource(AssetRoot(editor.assets().clone()));
    let mut bare = of.clone();
    (bare.0.changes, bare.0.saves) = Default::default();
    let entity = world.spawn(bare.0).id();
    if let Some(mut foliage) = bare.1 {
        (foliage.changes, foliage.saves) = Default::default();
        world.entity_mut(entity).insert(foliage);
    }
    world.run_schedule(PreTick);
    let land = world
        .get::<TerrainLand>(entity)
        .ok_or("the landscape could not be made")?;
    let plants = world.get::<TerrainPlants>(entity);
    let wrong = plants.map_or(&[][..], |p| p.problems());
    let mut problems = land.problems().to_vec();
    problems.extend_from_slice(wrong);
    Ok(Live {
        of: of.clone(),
        files: files(root, of),
        looked: Instant::now(),
        land: (**land).clone(),
        plants: plants.map(|p| (**p).clone()),
        seen: [Seen::Nothing; 2],
        version: 0,
        problems,
        unread: Default::default(),
    })
}

fn files(root: &Path, of: &(Terrain, Option<Foliage>)) -> Vec<Option<SystemTime>> {
    let plants = of.1.as_ref().map(|f| &f.plants);
    let named = [Some(&of.0.heights), Some(&of.0.grounds), plants];
    let used = named.into_iter().flatten().filter(|f| !f.is_empty());
    used.map(|f| modified(&root.join(f))).collect()
}

impl Live {
    /// Reads one square.
    fn read(&mut self, part: Part, at: (i32, i32), square: Option<&Value>) {
        let text = square.map(Value::to_string);
        let read = match part {
            Part::Ground => {
                let mut changes = self.land.changes().clone();
                changes.forget(at);
                let grounds = self.land.shared_grounds();
                let read = text.map_or(Ok(()), |t| changes.read_json(at, &t, &grounds));
                self.land.set_changes(changes);
                read
            }
            Part::Plants => {
                let Some(plants) = &mut self.plants else {
                    return;
                };
                plants.forget(at);
                text.map_or(Ok(()), |t| plants.read_json(at, &t))
            }
        };
        let unread = &mut self.unread[part as usize];
        match read {
            Ok(()) => drop(unread.remove(&at)),
            Err(e) => drop(unread.insert(at, e.to_string())),
        }
    }

    /// What is wrong with it and with what was changed in it.
    fn problems(&self) -> Vec<String> {
        let unread = self.unread.iter().flatten();
        let unread = unread.map(|(at, e)| format!("{} {}: {e}", at.0, at.1));
        self.problems.iter().cloned().chain(unread).collect()
    }

    /// The names that its changes to a part can have: other ones are of
    /// something that is gone for now.
    fn names(&self, part: Part) -> BTreeSet<String> {
        match part {
            Part::Ground => {
                let grounds = self.land.grounds().grounds.iter();
                grounds.map(|g| g.name.clone()).collect()
            }
            Part::Plants => {
                let kinds = self.plants.iter().flat_map(|p| &p.kinds().plants);
                kinds.map(|p| p.name.clone()).collect()
            }
        }
    }

    fn read_all(&mut self, part: Part, squares: &Squares) {
        let old: Vec<_> = match (part, &self.plants) {
            (Part::Ground, _) => {
                self.land.set_changes(Changes::default());
                Vec::new()
            }
            (Part::Plants, Some(plants)) => plants.patches().collect(),
            (Part::Plants, None) => return,
        };
        self.unread[part as usize].clear();
        old.into_iter().for_each(|at| self.read(part, at, None));
        for (at, square) in &squares.0 {
            self.read(part, *at, Some(square));
        }
    }

    /// Takes in what the open documents, or else the files, say.
    fn follow(&mut self, editor: &Editor, look: bool) {
        for (i, part) in [Part::Ground, Part::Plants].into_iter().enumerate() {
            let file = file_of(self, part);
            let docs = editor.documents();
            let doc = file.as_ref().and_then(|f| docs.get_as::<SquaresDoc>(f));
            let before = self.seen[i];
            match (doc, before) {
                (Some(doc), Seen::Doc(id, known)) if id == doc.id && known <= doc.log.len() => {
                    if known == doc.log.len() {
                        continue;
                    }
                    for at in &doc.log[known..] {
                        self.read(part, *at, doc.squares.0.get(at));
                    }
                    self.seen[i] = Seen::Doc(id, doc.log.len());
                }
                (Some(doc), _) => {
                    self.read_all(part, &doc.squares);
                    self.seen[i] = Seen::Doc(doc.id, doc.log.len());
                }
                (None, Seen::File(_)) if !look => continue,
                (None, _) => {
                    let path = file.as_ref().map(|f| editor.assets_root().join(f));
                    let now = Seen::File(path.as_deref().and_then(modified));
                    if now == before {
                        continue;
                    }
                    let (all, wrong) = file
                        .map(|f| Squares::load(editor.assets(), &f))
                        .unwrap_or_default();
                    self.problems.extend(wrong);
                    self.read_all(part, &all);
                    self.seen[i] = now;
                }
            }
            self.version += 1;
        }
    }
}

/// Calls `f` with a node's landscape as it is now.
fn with<R>(editor: &Editor, node: &str, f: impl FnOnce(&Live) -> R) -> Result<R, String> {
    let terrain: Terrain =
        component(editor, node, "Terrain")?.ok_or_else(|| format!("'{node}' has no Terrain"))?;
    let of = (terrain, component::<Foliage>(editor, node, "Foliage")?);
    let lands = editor
        .extension::<Lands>()
        .ok_or("the terrain tools are not there")?;
    let mut lands = lock(&lands.0);
    // Files with changes are read here, and are no reason to make it anew.
    let makes = |of: &(Terrain, Option<Foliage>)| {
        let mut of = of.clone();
        of.0.changes.clear();
        if let Some(foliage) = &mut of.1 {
            foliage.changes.clear();
        }
        of
    };
    let known = lands.get_mut(node);
    let look = known.as_ref().is_none_or(|l| l.looked.elapsed() > LOOK);
    let fits = known.as_ref().is_some_and(|live| {
        makes(&live.of) == makes(&of) && (!look || live.files == files(editor.assets_root(), &of))
    });
    let live = match known {
        Some(live) if fits => live,
        old => {
            let version = old.map_or(0, |l| l.version + 1);
            let mut live = make(editor, &of)?;
            live.version = version;
            lands.insert(node.to_owned(), live);
            lands.get_mut(node).expect("put there")
        }
    };
    let look = look || live.of != of;
    live.of = of;
    if look {
        live.looked = Instant::now();
    }
    live.follow(editor, look);
    Ok(f(live))
}

/// Makes the changes to a part of a landscape the active document, with a
/// file for them if there is none yet. Returns the document's path.
pub fn open(editor: &mut Editor, node: &str, part: Part) -> Result<String, String> {
    let name = part.component();
    let changes = match part {
        Part::Ground => component::<Terrain>(editor, node, name)?.map(|t| t.changes),
        Part::Plants => component::<Foliage>(editor, node, name)?.map(|f| f.changes),
    };
    let changes = changes.ok_or_else(|| format!("'{node}' has no {name}"))?;
    let root = editor.assets_root().to_owned();
    let file = match clean_path(&changes) {
        Ok(file) if file.ends_with(".json") => file,
        old => {
            let file = free_file(&root, "lands", node, part.suffix());
            // What was in a folder so far comes along.
            let squares = old.map(|folder| Squares::load(editor.assets(), &folder).0);
            write_new(&root.join(&file), &squares.unwrap_or_default())?;
            editor.edit(vec![EditCommand::SetField {
                address: format!("{node}:{name}.changes"),
                value: json!(file),
            }])?;
            file
        }
    };
    if !editor.documents().is_open(&file) && !root.join(&file).exists() {
        write_new(&root.join(&file), &Squares::default())?;
    }
    if editor.state().document.as_deref() != Some(&file) || !editor.documents().is_open(&file) {
        editor.perform(ActionRequest::new(
            "doc.open",
            json!({"path": file, "kind": part.kind()}),
        ))?;
    }
    Ok(file)
}

fn write_new(path: &Path, squares: &Squares) -> Result<(), String> {
    crate::docs::save(path, squares.to_json().as_bytes())
}

/// Puts new squares into the document as one undo step. What the old ones
/// say of grounds and plants that are gone for now stays in them.
fn commit(
    editor: &mut Editor,
    node: &str,
    part: Part,
    mut squares: Map<String, Value>,
) -> Result<Value, String> {
    let known = with(editor, node, |live| {
        for at in squares.keys() {
            let unread = &live.unread[part as usize];
            if let Some(e) = Squares::place(at).and_then(|at| unread.get(&at)) {
                return Err(format!(
                    "the changes to square {at} can't be read and would be lost: {e}"
                ));
            }
        }
        Ok(live.names(part))
    })??;
    let path = open(editor, node, part)?;
    if let Some(doc) = editor.documents().get_as::<SquaresDoc>(&path) {
        for (at, new) in &mut squares {
            let old = Squares::place(at).and_then(|at| doc.squares.0.get(&at));
            if let Some(old) = old {
                keep_unknown(old, new, &known);
            }
        }
    }
    let count = squares.len();
    editor.edit_document(Some(&path), &json!({ "squares": squares }))?;
    Ok(json!({"path": path, "node": node, "squares": count}))
}

/// Gives `new` what the square `old` says of names that are not `known`.
fn keep_unknown(old: &Value, new: &mut Value, known: &BTreeSet<String>) {
    // The first is of the ground, the others are of plants.
    for list in ["painted", "removed", "added"] {
        let named = old.get(list).and_then(Value::as_object);
        for (name, what) in named.into_iter().flatten() {
            if known.contains(name) {
                continue;
            }
            if new.is_null() {
                *new = json!({"format": 1});
            }
            new[list][name] = what.clone();
        }
    }
}

/// What a square is after a stroke.
fn square(at: (i32, i32), text: Option<String>) -> Result<(String, Value), String> {
    let value = match text {
        Some(text) => serde_json::from_str(&text).map_err(|e| e.to_string())?,
        None => Value::Null,
    };
    Ok((format!("{} {}", at.0, at.1), value))
}

// ── What a brush is set to ─────────────────────────────────────────────

/// An action's arguments with the tool's settings behind them.
struct Settings<'a> {
    editor: &'a Editor,
    tool: &'a str,
    args: &'a Value,
}

impl Settings<'_> {
    fn get(&self, key: &str) -> Option<&Value> {
        let own = self.args.get(key).filter(|v| !v.is_null());
        own.or_else(|| setting(self.editor, self.tool, key))
    }

    fn number(&self, key: &str, standard: f32) -> f32 {
        let value = self.get(key).and_then(Value::as_f64);
        value.map_or(standard, |v| v as f32)
    }

    fn text(&self, key: &str) -> Option<String> {
        self.get(key).and_then(Value::as_str).map(str::to_owned)
    }

    fn radius(&self) -> f32 {
        self.number("radius", 8.0).clamp(0.1, MAX_RADIUS)
    }

    fn mode(&self, modes: &[&'static str]) -> Result<&'static str, String> {
        let Some(mode) = self.text("mode") else {
            return Ok(modes[0]);
        };
        let known = modes.iter().find(|m| **m == mode);
        known
            .copied()
            .ok_or_else(|| format!("'mode' is one of {}", modes.join(", ")))
    }
}

/// The places an action names.
fn centers(args: &Value) -> Result<Vec<[f32; 2]>, String> {
    let given = args.get("centers").cloned().or_else(|| {
        let one = args.get("center").or_else(|| args.get("at"))?;
        Some(json!([one]))
    });
    let given: Vec<[f32; 2]> = serde_json::from_value(given.unwrap_or(Value::Null))
        .map_err(|_| "'centers' must be a list of [x, z]")?;
    if given.is_empty() || !given.iter().flatten().all(|v| v.is_finite()) {
        return Err("'centers' must be a list of [x, z]".into());
    }
    if given.len() > MOST {
        return Err(too_many());
    }
    Ok(given)
}

fn too_many() -> String {
    format!("a stroke can have {MOST} places at most")
}

/// The places of a stroke: those given, with more between them so that it
/// has no gaps.
fn dabs(args: &Value, radius: f32) -> Result<Vec<[f32; 2]>, String> {
    let given = centers(args)?;
    let step = (radius / 3.0).max(0.25);
    let mut out = vec![given[0]];
    for next in &given[1..] {
        let mut last = out[out.len() - 1];
        let (dx, dz) = (next[0] - last[0], next[1] - last[1]);
        let steps = (dx.hypot(dz) / step).floor() as usize;
        for _ in 0..steps {
            let long = (next[0] - last[0]).hypot(next[1] - last[1]);
            let part = step / long.max(step);
            last = [
                last[0] + (next[0] - last[0]) * part,
                last[1] + (next[1] - last[1]) * part,
            ];
            out.push(last);
            if out.len() > MOST {
                return Err(too_many());
            }
        }
    }
    Ok(out)
}

// ── The actions ────────────────────────────────────────────────────────

fn sculpt(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let node = target(editor, args)?;
    let set = Settings {
        editor,
        tool: SCULPT,
        args,
    };
    let mode = set.mode(&MODES)?;
    let (radius, soft) = (set.radius(), set.number("soft", 0.7).clamp(0.0, 1.0));
    let dabs = dabs(args, radius)?;
    let middle = place(editor, &node);
    // Where a drag passes, several dabs lie on each other.
    let drags = dabs.len() > 1;
    let strength = set.number("strength", 1.0);
    let force = strength * if drags { 0.3 } else { 1.0 };
    let part = strength.clamp(0.0, 1.0) * if drags { 0.6 } else { 1.0 };
    let ground = set.text("ground");
    let height = args.get("height").and_then(Value::as_f64);
    let squares = with(editor, &node, |live| {
        let mut land = live.land.clone();
        let first = [dabs[0][0] - middle.x, dabs[0][1] - middle.z];
        let height = height.map_or_else(
            || land.surface(first[0], first[1]).0,
            |h| h as f32 - middle.y,
        );
        let stroke = match mode {
            "raise" => Stroke::Raise(force),
            "lower" => Stroke::Raise(-force),
            "flatten" => Stroke::Flatten {
                height,
                strength: part,
            },
            "smooth" => Stroke::Smooth(part),
            "roughen" => Stroke::Roughen(force),
            "paint" => {
                let grounds = &land.grounds().grounds;
                let ground = ground
                    .clone()
                    .or_else(|| Some(grounds.last()?.name.clone()));
                let ground = ground.ok_or("the landscape has no kinds of ground")?;
                if land.grounds().find(&ground).is_none() {
                    let names: Vec<_> = grounds.iter().map(|g| g.name.as_str()).collect();
                    return Err(format!("'ground' is one of {}", names.join(", ")));
                }
                Stroke::Paint {
                    ground,
                    strength: part,
                }
            }
            "unpaint" => Stroke::Unpaint(part),
            "cut" => Stroke::Cut,
            _ => Stroke::Fill,
        };
        land.take_unsaved();
        for [x, z] in &dabs {
            let at = [x - middle.x, z - middle.z];
            land.apply(&Brush { at, radius, soft }, &stroke);
        }
        let touched = land.take_unsaved();
        let text = |at: (i32, i32)| square(at, land.changes().to_json(at, land.grounds()));
        touched.into_iter().map(text).collect::<Result<_, _>>()
    })??;
    commit(editor, &node, Part::Ground, squares)
}

fn plant(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let node = target(editor, args)?;
    let set = Settings {
        editor,
        tool: PLANT,
        args,
    };
    let mode = set.mode(&PLANT_MODES)?;
    let radius = set.radius();
    let middle = place(editor, &node);
    let share = set.number("share", 1.0).clamp(0.0, 1.0);
    let (size, turn) = (set.number("size", 1.0), set.number("turn", 0.0));
    let kind = set.text("kind").filter(|k| !k.is_empty());
    let places = if mode == "add" {
        // Just those: there is one plant for each.
        centers(args)?
    } else {
        dabs(args, radius * 1.5)?
    };
    let (squares, count) = with(editor, &node, |live| {
        let mut plants = live.plants.clone().ok_or("the node has no Foliage")?;
        let names = |kinds: &PlantKinds| {
            let names: Vec<_> = kinds.plants.iter().map(|p| p.name.clone()).collect();
            names.join(", ")
        };
        let found = kind.as_ref().map(|k| {
            let all = plants.kinds();
            all.find(k)
                .ok_or_else(|| format!("'kind' is one of {}", names(all)))
        });
        let found = found.transpose()?;
        if found.is_none() && mode != "clear" {
            return Err(format!("'kind' is one of {}", names(plants.kinds())));
        }
        plants.take_unsaved();
        let mut count = 0;
        for [x, z] in &places {
            let at = [x - middle.x, z - middle.z];
            let brush = Brush {
                at,
                radius,
                soft: 0.0,
            };
            count += match (mode, found) {
                ("sow", Some(kind)) => plants.sow(&live.land, &brush, kind, share),
                ("add", Some(kind)) => {
                    let id = plants.add(kind, at, turn.to_radians(), size);
                    usize::from(id.is_some())
                }
                _ => plants.clear(&live.land, &brush, found),
            };
        }
        let touched = plants.take_unsaved();
        let text = |at: (i32, i32)| square(at, plants.to_json(at));
        let squares = touched.into_iter().map(text).collect::<Result<_, _>>()?;
        Ok::<_, String>((squares, count))
    })??;
    let mut answer = commit(editor, &node, Part::Plants, squares)?;
    answer["plants"] = json!(count);
    Ok(answer)
}

fn inspect(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let node = target(editor, args)?;
    let at: [f32; 2] = serde_json::from_value(args.get("at").cloned().unwrap_or(Value::Null))
        .map_err(|_| "'at' must be [x, z]")?;
    let middle = place(editor, &node);
    let (x, z) = (at[0] - middle.x, at[1] - middle.z);
    with(editor, &node, |live| {
        let land = &live.land;
        let (height, normal) = land.surface(x, z);
        let near = live.plants.as_ref().map(|plants| {
            let foot = Vec3::new(x, height, z);
            let near = plants.near(land, foot, 3.0, None);
            let one = |p: &quasar_terrain::Plant| {
                let kind = plants.kind(p.id).map(|k| k.name.clone());
                let at = p.at + middle;
                json!({"kind": kind, "at": at.to_array(), "size": p.size})
            };
            near.iter().take(20).map(one).collect::<Vec<_>>()
        });
        json!({
            "node": node,
            "height": height + middle.y,
            "slope": normal.y.clamp(-1.0, 1.0).acos().to_degrees(),
            "ground": land.ground(x, z),
            "hole": land.height(x, z).is_none(),
            "plants": near,
            "problems": live.problems(),
        })
    })
}

// ── The viewport tools ─────────────────────────────────────────────────

/// Where a gesture touches the ground, in the scene.
fn touched(editor: &Editor, node: &str, input: &ToolInput) -> Vec<Vec3> {
    let middle = place(editor, node);
    let all = with(editor, node, |live| {
        let hit = |ray: &([f32; 3], [f32; 3])| {
            let from = Vec3::from(ray.0) - middle;
            let hit = live.land.cast_ray(from, ray.1.into(), REACH)?;
            Some(hit.point + middle)
        };
        input.rays.iter().filter_map(hit).collect()
    });
    all.unwrap_or_default()
}

fn gesture(editor: &Editor, input: &ToolInput, tool: &'static str) -> Option<ActionRequest> {
    let node = target(editor, &Value::Null).ok()?;
    let mut centers: Vec<[f32; 2]> = Vec::new();
    for p in touched(editor, &node, input) {
        if centers.last() != Some(&[p.x, p.z]) {
            centers.push([p.x, p.z]);
        }
    }
    if centers.is_empty() {
        return None;
    }
    let args = &Value::Null;
    let set = Settings { editor, tool, args };
    let mode = if tool == SCULPT {
        let mode = set.mode(&MODES).ok()?;
        let opposite = match mode {
            "raise" => "lower",
            "lower" => "raise",
            "paint" => "unpaint",
            "unpaint" => "paint",
            "cut" => "fill",
            "fill" => "cut",
            other => other,
        };
        match (input.control, input.shift) {
            (true, _) => "smooth",
            (_, true) => opposite,
            _ => mode,
        }
    } else {
        let mode = set.mode(&PLANT_MODES).ok()?;
        if mode == "add" {
            centers.truncate(1);
        }
        if input.shift { "clear" } else { mode }
    };
    let args = json!({"node": node, "centers": centers, "mode": mode});
    Some(ActionRequest::new(tool, args))
}

/// The rim of the brush, laid on the ground.
fn paint(
    editor: &Editor,
    view: &ViewCamera,
    input: Option<&ToolInput>,
    tool: &str,
) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    let (Some(input), Ok(node)) = (input, target(editor, &Value::Null)) else {
        return out;
    };
    let all = touched(editor, &node, input);
    let args = &Value::Null;
    let radius = Settings { editor, tool, args }.radius();
    let middle = place(editor, &node);
    let Some(last) = all.last() else { return out };
    const SIDES: u32 = 48;
    let rim = with(editor, &node, |live| {
        let point = |i: u32| {
            let angle = i as f32 / SIDES as f32 * std::f32::consts::TAU;
            let (x, z) = (last.x + angle.cos() * radius, last.z + angle.sin() * radius);
            let height = live.land.surface(x - middle.x, z - middle.z).0;
            [x, height + middle.y + 0.05, z]
        };
        (0..=SIDES).map(point).collect::<Vec<_>>()
    });
    let mut line = |a: [f32; 3], b: [f32; 3]| {
        if let Some((a, b)) = view.project_segment(a, b) {
            for (width, color) in [(4.0, [30, 26, 10, 160]), (2.0, HOT)] {
                out.push(ViewPaint::Line { a, b, width, color });
            }
        }
    };
    if let Ok(rim) = rim {
        rim.windows(2).for_each(|p| line(p[0], p[1]));
    }
    for pair in all.windows(2) {
        line(pair[0].to_array(), pair[1].to_array());
    }
    out
}

/// Gives the landscapes in the viewport's world the changes that are not
/// saved yet. Returns whether there were some.
#[cfg(feature = "gui")]
pub(crate) fn show(
    editor: &Editor,
    world: &mut World,
    entities: &BTreeMap<String, Entity>,
    shown: &mut Shown,
) -> bool {
    let known: Vec<String> = match editor.extension::<Lands>() {
        Some(lands) => lock(&lands.0).keys().cloned().collect(),
        None => return false,
    };
    let mut changed = false;
    for node in known {
        let Some(entity) = entities.get(&node) else {
            continue;
        };
        let ids = |world: &World| {
            let land = world.get::<TerrainLand>(*entity)?.id();
            Some((land, world.get::<TerrainPlants>(*entity).map(|p| p.id())))
        };
        let Some(ids) = ids(world) else {
            // It is made first.
            changed = true;
            continue;
        };
        let _ = with(editor, &node, |live| {
            let now = (ids, live.version);
            if shown.0.insert(node.clone(), now) == Some(now) {
                return;
            }
            changed = true;
            if let Some(mut land) = world.get_mut::<TerrainLand>(*entity) {
                land.set_changes(live.land.changes().clone());
            }
            if let (Some(mut own), Some(plants)) =
                (world.get_mut::<TerrainPlants>(*entity), &live.plants)
            {
                own.set_changes(plants);
            }
        });
    }
    changed
}

/// What is wrong with the files of a landscape in the viewport's world, if
/// anything is.
#[cfg(feature = "gui")]
pub(crate) fn problem(world: &World, entities: &BTreeMap<String, Entity>) -> Option<String> {
    entities.iter().find_map(|(node, entity)| {
        let land = world.get::<TerrainLand>(*entity).map(|l| l.problems());
        let plants = world.get::<TerrainPlants>(*entity).map(|p| p.problems());
        let mut all = land.into_iter().chain(plants).flatten();
        all.next().map(|problem| format!("{node}: {problem}"))
    })
}

/// What [`show`] gave the viewport last.
#[cfg(feature = "gui")]
#[derive(Default)]
pub(crate) struct Shown(BTreeMap<String, ((u64, Option<u64>), u64)>);

// ── The panel ──────────────────────────────────────────────────────────

fn choices(tool: &str, key: &str, all: &[(String, Value)], now: &Value) -> Vec<PanelItem> {
    let button = |(label, value): &(String, Value)| {
        set_button(tool, label.clone(), value == now, json!({ key: value }))
    };
    vec![PanelItem::Grid {
        min_width: 84.0,
        items: all.iter().map(button).collect(),
    }]
}

/// A number among the settings of a tool.
fn number(tool: &str, label: &str, key: &str, value: f32) -> PanelItem {
    let value = PropertyValue::Number {
        // As short as it was typed.
        value: value.to_string().parse().unwrap_or_default(),
        speed: 0.05,
        integer: false,
    };
    let request = ActionRequest::new("tool.set", json!({"tool": tool, "settings": {}}));
    PanelItem::field(label, value, request, format!("settings.{key}"))
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let node = match target(editor, &Value::Null) {
        Ok(node) => node,
        Err(e) => return vec![PanelItem::heading("Landscape"), PanelItem::text(e)],
    };
    let mut items = vec![PanelItem::heading(format!("Landscape {node}"))];
    let about = with(editor, &node, |live| {
        let grounds = live.land.grounds().grounds.iter();
        let grounds: Vec<_> = grounds.map(|g| g.name.clone()).collect();
        let kinds = live.plants.as_ref().map(|p| p.kinds().plants.clone());
        let kinds = kinds.map(|k| k.into_iter().map(|p| p.name).collect::<Vec<_>>());
        (grounds, kinds, live.problems())
    });
    let (grounds, kinds, problems) = match about {
        Ok(about) => about,
        Err(e) => {
            items.push(PanelItem::text(e));
            return items;
        }
    };
    items.extend(problems.into_iter().map(PanelItem::text));
    let named = |names: &[String]| -> Vec<(String, Value)> {
        names.iter().map(|n| (n.clone(), json!(n))).collect()
    };
    let words = |all: &[&str]| -> Vec<(String, Value)> {
        all.iter().map(|m| ((*m).to_owned(), json!(m))).collect()
    };
    let args = &Value::Null;
    let at =
        |set: &Settings<'_>, key: &str, standard: Value| set.get(key).cloned().unwrap_or(standard);

    let set = Settings {
        editor,
        tool: SCULPT,
        args,
    };
    items.push(tool_button(editor, SCULPT, "Use the landscape brush"));
    let mode = at(&set, "mode", json!("raise"));
    items.extend(choices(SCULPT, "mode", &words(&MODES), &mode));
    items.push(PanelItem::Grid {
        min_width: 220.0,
        items: vec![
            number(SCULPT, "Radius", "radius", set.radius()),
            number(SCULPT, "Strength", "strength", set.number("strength", 1.0)),
            number(SCULPT, "Soft edge", "soft", set.number("soft", 0.7)),
        ],
    });
    if mode == "paint" {
        items.push(PanelItem::text("Paint with"));
        let last = grounds.last().cloned();
        let now = at(&set, "ground", json!(last));
        items.extend(choices(SCULPT, "ground", &named(&grounds), &now));
    }
    items.push(PanelItem::text(
        "Drag. Shift does the opposite, Ctrl smooths.",
    ));

    let Some(kinds) = kinds else {
        items.push(PanelItem::text("Give it a Foliage to plant things."));
        return items;
    };
    let set = Settings {
        editor,
        tool: PLANT,
        args,
    };
    items.push(tool_button(editor, PLANT, "Use the planting brush"));
    let mode = at(&set, "mode", json!("sow"));
    items.extend(choices(PLANT, "mode", &words(&PLANT_MODES), &mode));
    let kind = at(&set, "kind", Value::Null);
    items.extend(choices(PLANT, "kind", &named(&kinds), &kind));
    items.push(number(PLANT, "Radius", "radius", set.radius()));
    items.push(PanelItem::text("Drag. Shift clears."));
    items
}

/// See the [module](self).
#[derive(Clone, Copy, Debug, Default)]
pub struct TerrainPlugin;

impl EditorPlugin for TerrainPlugin {
    fn name(&self) -> &str {
        "terrain"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.set_extension(Lands::default());
        editor.set_extension(Generators(OnceLock::new()));
        for part in [Part::Ground, Part::Plants] {
            let load = |_: &Path, bytes: &[u8]| {
                let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
                let squares = Squares::from_json(text).map_err(|e| e.to_string())?;
                Ok(Box::new(SquaresDoc::new(squares)) as Box<dyn Document>)
            };
            editor.register_document(DocumentKind::new(part.kind(), part.suffix(), load))?;
        }

        let point =
            json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
        let schema = |own: Value| {
            let all = json!({
                "node": {"type": "string"},
                "center": point,
                "centers": {"type": "array", "items": point, "minItems": 1},
                "radius": {"type": "number", "exclusiveMinimum": 0},
            });
            super::schema(all, own, &[])
        };
        editor.register_action(
            ActionInfo::new(
                "terrain.open",
                "Makes the changes to a scene node's landscape (Terrain), or with plants to what grows on it (Foliage), the active document. They go into the file its 'changes' names; it gets one if it has none.",
                json!({"type": "object", "properties": {"node": {"type": "string"}, "plants": {"type": "boolean"}}, "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let node = target(editor, args)?;
                let plants = args.get("plants").and_then(Value::as_bool) == Some(true);
                let part = if plants { Part::Plants } else { Part::Ground };
                let path = open(editor, &node, part)?;
                Ok(json!({"path": path, "node": node}))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                SCULPT,
                "One stroke of a brush on a landscape, at a center or along centers ([x, z] in the scene); undoable. Modes: raise, lower, flatten (to 'height', else that of the first center), smooth, roughen, paint and unpaint (a 'ground' by name), cut and fill (holes). 'strength' is in units for raise, lower and roughen, else 0 to 1. 'soft' is how much of the brush fades. What is left out is as the terrain.sculpt tool is set.",
                schema(json!({
                    "mode": {"type": "string", "enum": MODES},
                    "soft": {"type": "number", "minimum": 0, "maximum": 1},
                    "strength": {"type": "number"},
                    "height": {"type": "number"},
                    "ground": {"type": "string"},
                })),
                false,
            ),
            sculpt,
        )?;
        editor.register_action(
            ActionInfo::new(
                PLANT,
                "Changes what grows on a landscape, at a center or along centers ([x, z] in the scene); undoable. Modes: sow ('share' of how dense the kind can be), clear (a 'kind', or everything), add (one plant at each center, with 'size' and 'turn' in degrees).",
                schema(json!({
                    "mode": {"type": "string", "enum": PLANT_MODES},
                    "kind": {"type": "string"},
                    "share": {"type": "number", "minimum": 0, "maximum": 1},
                    "size": {"type": "number", "exclusiveMinimum": 0},
                    "turn": {"type": "number"},
                })),
                false,
            ),
            plant,
        )?;
        editor.register_action(
            ActionInfo::new(
                "terrain.inspect",
                "Tells how high and steep a landscape is at a place ([x, z] in the scene), which ground it has, and the plants within 3 units.",
                json!({"type": "object", "properties": {"node": {"type": "string"}, "at": point}, "required": ["at"], "additionalProperties": false}),
                true,
            ),
            inspect,
        )?;
        editor.add_tool(
            ViewportTool::new(SCULPT, "Landscape", |e, i| gesture(e, i, SCULPT))
                .useful_when(|e| !nodes(e).is_empty())
                .with_paint(|e, v, i| paint(e, v, i, SCULPT)),
        );
        editor.add_tool(
            ViewportTool::new(PLANT, "Plants", |e, i| gesture(e, i, PLANT))
                .useful_when(|e| {
                    let mut nodes = e.scene().nodes.iter();
                    nodes.any(|n| n.components.contains_key("Foliage"))
                })
                .with_paint(|e, v, i| paint(e, v, i, PLANT)),
        );
        editor.add_panel(Panel::new("Landscape", panel));
        for (tool, component) in [(SCULPT, "Terrain"), (PLANT, "Foliage")] {
            editor.add_inspector(component, move |_, _, _| {
                let label = if tool == SCULPT {
                    "Sculpt and paint it"
                } else {
                    "Plant and clear"
                };
                let select = ActionRequest::new("tool.select", json!({ "tool": tool }));
                vec![PanelItem::button(label, select)]
            });
        }
        Ok(())
    }
}
