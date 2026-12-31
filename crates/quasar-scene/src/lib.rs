//! Versioned scene documents.
//!
//! A [`Scene`] is portable data: nodes with stable authoring IDs, a
//! hierarchy, components as typed values keyed by registered name, asset
//! references, nested scenes (prefabs) with overrides, and caller metadata.
//! It does not require an ECS, a window or a renderer; the optional `ecs`
//! feature instantiates scenes into a `quasar-ecs` world through
//! `quasar-reflect` and captures them back.
//!
//! * **Format**: JSON with sorted keys and two-space indentation
//!   ([`Scene::to_text`]), so saves are deterministic and diff cleanly.
//! * **Forward compatibility**: unknown fields on the document and on nodes
//!   are kept and written back unchanged.
//! * **Versions**: [`Scene::FORMAT`] is the document format; games add their
//!   own schema version and [`Migrations`] that rewrite raw JSON before it is
//!   parsed.
//! * **Asset references** are `{"$asset": "path"}` values anywhere inside a
//!   component; [`Scene::validate`] checks them against an [`AssetResolver`].
//! * **Prefabs**: a node with `instance` expands another scene under it.
//!   Overrides are keyed by `child/path` IDs relative to the instance and a
//!   `Component.field` path. [`Scene::flatten`] expands everything into
//!   [`FlatNode`]s whose IDs are `instance/child` paths, so IDs stay portable.
//!
//! ```
//! use quasar_scene::{Scene, NoAssets};
//! use serde_json::json;
//!
//! let scene = Scene::builder("level")
//!     .node("player", |n| n.component("Transform", json!({"translation": [0, 1, 0]})))
//!     .node("camera", |n| n.parent("player").component("Camera", json!({"order": 1})))
//!     .build();
//! let text = scene.to_text();
//! let back = Scene::from_text(&text).unwrap();
//! assert_eq!(back, scene);
//! assert!(back.validate(&NoAssets).is_ok());
//! ```

#[cfg(feature = "ecs")]
pub mod ecs;
#[cfg(feature = "tools")]
pub mod remote;

pub use quasar_assets::AssetFiles;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

/// A node's authoring ID: unique within its document, stable across edits.
pub type AuthoringId = String;

/// A scene document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// The document format version ([`Scene::FORMAT`]).
    pub format: u32,
    /// The game's own schema version, for [`Migrations`].
    #[serde(default)]
    pub schema: u32,
    /// A display name.
    #[serde(default)]
    pub name: String,
    /// Caller metadata (map settings, editor state, ...).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub metadata: Map<String, Value>,
    /// Nodes in document order (parents need not come first).
    #[serde(default)]
    pub nodes: Vec<Node>,
    /// Unknown fields from newer writers, kept verbatim.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

/// One node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Node {
    /// Stable authoring ID (no `/`).
    pub id: AuthoringId,
    /// The parent's ID within the same document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<AuthoringId>,
    /// A display name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Components by registered name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, Value>,
    /// Expand another scene under this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<Instance>,
    /// Unknown fields from newer writers, kept verbatim.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// A nested scene (prefab) with overrides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    /// The scene's asset path.
    pub scene: String,
    /// `id:Component.field.path` (or `id:Component` for a whole component)
    /// to the value replacing it. `id` is a node of the instanced scene, or
    /// `inner/id` to reach into a scene that scene instances in turn.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, Value>,
}

/// A scene error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneError {
    /// Not JSON, or the document's shape is wrong (with serde's message).
    Corrupt(String),
    /// The format is newer than this reader.
    UnsupportedFormat(u32),
    /// The schema is newer than the migrations know, or a migration is
    /// missing.
    UnsupportedSchema { found: u32, latest: u32 },
    /// Validation problems (every one found, in document order).
    Invalid(Vec<Problem>),
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt(e) => write!(f, "corrupt scene: {e}"),
            Self::UnsupportedFormat(v) => {
                write!(f, "scene format {v} is newer than {}", Scene::FORMAT)
            }
            Self::UnsupportedSchema { found, latest } => {
                write!(
                    f,
                    "scene schema {found} cannot be migrated (latest {latest})"
                )
            }
            Self::Invalid(problems) => {
                write!(f, "invalid scene:")?;
                for p in problems {
                    write!(f, "\n  {p}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for SceneError {}

/// One validation problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Two nodes share an ID.
    DuplicateId(AuthoringId),
    /// An ID is empty or contains `/` or `:`.
    BadId(AuthoringId),
    /// A parent ID names no node.
    MissingParent {
        node: AuthoringId,
        parent: AuthoringId,
    },
    /// Parent links form a cycle through these nodes.
    ParentCycle(Vec<AuthoringId>),
    /// An asset reference does not resolve.
    BrokenAsset { node: AuthoringId, path: String },
    /// A prefab cannot be loaded.
    BrokenInstance {
        node: AuthoringId,
        scene: String,
        error: String,
    },
    /// Prefabs include each other.
    InstanceCycle(Vec<String>),
    /// An override names no node or component of the instance, or a place in
    /// the component that can't be written: past the end of a list, or inside
    /// a number or text.
    BadOverride { node: AuthoringId, key: String },
    /// A component name is not known to the caller (see
    /// [`Scene::validate_with`]).
    UnknownComponent { node: AuthoringId, name: String },
    /// A component has a field that its type ignores, such as a misspelled
    /// one (see [`ecs::unknown_fields`]).
    UnknownField { node: AuthoringId, field: String },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId(id) => write!(f, "duplicate node id '{id}'"),
            Self::BadId(id) => write!(f, "bad node id '{id}' (empty, or contains '/' or ':')"),
            Self::MissingParent { node, parent } => {
                write!(f, "node '{node}' has missing parent '{parent}'")
            }
            Self::ParentCycle(ids) => write!(f, "parent cycle: {}", ids.join(" -> ")),
            Self::BrokenAsset { node, path } => {
                write!(f, "node '{node}' references missing asset '{path}'")
            }
            Self::BrokenInstance { node, scene, error } => {
                write!(f, "node '{node}' instances '{scene}': {error}")
            }
            Self::InstanceCycle(scenes) => write!(f, "prefab cycle: {}", scenes.join(" -> ")),
            Self::BadOverride { node, key } => {
                write!(f, "node '{node}' overrides '{key}', which does not exist")
            }
            Self::UnknownComponent { node, name } => {
                write!(f, "node '{node}' has unknown component '{name}'")
            }
            Self::UnknownField { node, field } => {
                write!(
                    f,
                    "node '{node}' has '{field}', which its type doesn't know"
                )
            }
        }
    }
}

/// Finds assets and nested scenes for validation and flattening.
pub trait AssetResolver {
    /// Whether an asset exists.
    fn exists(&self, path: &str) -> bool;
    /// Loads a scene asset (for prefabs).
    fn scene(&self, path: &str) -> Result<Scene, SceneError>;
}

/// The prefabs of one call, each read once.
struct Prefabs<'a> {
    assets: &'a dyn AssetResolver,
    read: RefCell<BTreeMap<String, Result<Rc<Scene>, SceneError>>>,
}

impl<'a> Prefabs<'a> {
    fn new(assets: &'a dyn AssetResolver) -> Self {
        Self {
            assets,
            read: RefCell::default(),
        }
    }

    fn scene(&self, path: &str) -> Result<Rc<Scene>, SceneError> {
        if let Some(known) = self.read.borrow().get(path) {
            return known.clone();
        }
        let scene = self.assets.scene(path).map(Rc::new);
        self.read
            .borrow_mut()
            .insert(path.to_owned(), scene.clone());
        scene
    }
}

/// A resolver that knows no assets.
pub struct NoAssets;

impl AssetResolver for NoAssets {
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn scene(&self, path: &str) -> Result<Scene, SceneError> {
        Err(SceneError::Corrupt(format!("no scene '{path}'")))
    }
}

/// An in-memory resolver: a set of asset paths and scenes (tests, tools).
#[derive(Default, Clone, Debug)]
pub struct MemoryAssets {
    /// Plain assets.
    pub assets: BTreeSet<String>,
    /// Scene assets.
    pub scenes: BTreeMap<String, Scene>,
}

impl AssetResolver for MemoryAssets {
    fn exists(&self, path: &str) -> bool {
        self.assets.contains(path) || self.scenes.contains_key(path)
    }
    fn scene(&self, path: &str) -> Result<Scene, SceneError> {
        self.scenes
            .get(path)
            .cloned()
            .ok_or_else(|| SceneError::Corrupt(format!("no scene '{path}'")))
    }
}

/// The scenes among a game's files.
impl AssetResolver for AssetFiles {
    fn exists(&self, path: &str) -> bool {
        AssetFiles::exists(self, path)
    }
    fn scene(&self, path: &str) -> Result<Scene, SceneError> {
        let text = self
            .read_text(path)
            .map_err(|e| SceneError::Corrupt(e.to_string()))?;
        Scene::from_text(&text)
    }
}

/// Schema migrations: each rewrites the raw JSON of a document from one
/// schema version to the next.
#[derive(Clone, Debug, Default)]
pub struct Migrations {
    steps: BTreeMap<u32, fn(&mut Value)>,
    latest: u32,
}

impl Migrations {
    /// No migrations; schema 0 is current.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the step from `from` to `from + 1`.
    pub fn step(mut self, from: u32, migrate: fn(&mut Value)) -> Self {
        self.steps.insert(from, migrate);
        self.latest = self.latest.max(from + 1);
        self
    }

    /// The newest schema version.
    pub fn latest(&self) -> u32 {
        self.latest
    }

    /// Migrates raw JSON to the latest schema.
    pub fn apply(&self, value: &mut Value) -> Result<(), SceneError> {
        let mut schema = value.get("schema").and_then(Value::as_u64).unwrap_or(0) as u32;
        if schema > self.latest {
            return Err(SceneError::UnsupportedSchema {
                found: schema,
                latest: self.latest,
            });
        }
        while schema < self.latest {
            let step = self
                .steps
                .get(&schema)
                .ok_or(SceneError::UnsupportedSchema {
                    found: schema,
                    latest: self.latest,
                })?;
            step(value);
            schema += 1;
            if let Value::Object(map) = value {
                map.insert("schema".into(), schema.into());
            }
        }
        Ok(())
    }
}

/// Collects `{"$asset": path}` references inside a value.
pub fn asset_refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if map.len() == 1
                && let Some(Value::String(path)) = map.get("$asset")
            {
                out.push(path.clone());
                return;
            }
            for v in map.values() {
                asset_refs(v, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| asset_refs(v, out)),
        _ => {}
    }
}

/// An asset reference value: `{"$asset": path}`.
pub fn asset(path: &str) -> Value {
    let mut map = Map::new();
    map.insert("$asset".into(), Value::String(path.to_owned()));
    Value::Object(map)
}

/// Rebuilds every object with keys in sorted order.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for k in keys {
                out.insert(k.clone(), canonical(&map[k]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('/') && !id.contains(':')
}

/// A node of a flattened scene.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatNode {
    /// `instance/child/...` path from the root document.
    pub path: String,
    /// The parent's path.
    pub parent: Option<String>,
    /// A display name.
    pub name: String,
    /// Components after overrides.
    pub components: BTreeMap<String, Value>,
}

impl Scene {
    /// The document format this crate writes and the newest it reads.
    pub const FORMAT: u32 = 1;

    /// An empty scene.
    pub fn new(name: &str) -> Self {
        Self {
            format: Self::FORMAT,
            schema: 0,
            name: name.to_owned(),
            metadata: Map::new(),
            nodes: Vec::new(),
            extra: Map::new(),
        }
    }

    /// Starts a [`SceneBuilder`].
    pub fn builder(name: &str) -> SceneBuilder {
        SceneBuilder {
            scene: Self::new(name),
        }
    }

    /// Parses a document (no migrations).
    pub fn from_text(text: &str) -> Result<Self, SceneError> {
        Self::from_text_migrated(text, &Migrations::new())
    }

    /// Parses a document, migrating its schema first.
    pub fn from_text_migrated(text: &str, migrations: &Migrations) -> Result<Self, SceneError> {
        let mut value: Value =
            serde_json::from_str(text).map_err(|e| SceneError::Corrupt(e.to_string()))?;
        Self::from_value(&mut value, migrations)
    }

    fn from_value(value: &mut Value, migrations: &Migrations) -> Result<Self, SceneError> {
        let Value::Object(map) = value else {
            return Err(SceneError::Corrupt("a scene is a JSON object".into()));
        };
        let format = map
            .get("format")
            .and_then(Value::as_u64)
            .ok_or_else(|| SceneError::Corrupt("missing 'format'".into()))?;
        if format > u64::from(Self::FORMAT) {
            return Err(SceneError::UnsupportedFormat(format as u32));
        }
        // Unknown top-level fields go to `extra` (kept, written back).
        let known = ["format", "schema", "name", "metadata", "nodes", "extra"];
        let unknown: Vec<String> = map
            .keys()
            .filter(|k| !known.contains(&k.as_str()))
            .cloned()
            .collect();
        let mut extra = match map.remove("extra") {
            Some(Value::Object(e)) => e,
            Some(_) => return Err(SceneError::Corrupt("'extra' must be an object".into())),
            None => Map::new(),
        };
        for k in unknown {
            if let Some(v) = map.remove(&k) {
                extra.insert(k, v);
            }
        }
        if !extra.is_empty() {
            map.insert("extra".into(), Value::Object(extra));
        }
        migrations.apply(value)?;
        serde_json::from_value(value.clone()).map_err(|e| SceneError::Corrupt(e.to_string()))
    }

    /// Deterministic text: sorted keys, two-space indentation, trailing
    /// newline.
    pub fn to_text(&self) -> String {
        let mut value = serde_json::to_value(self).expect("scenes serialize");
        // Unknown top-level fields are written where they were found.
        if let Value::Object(map) = &mut value
            && let Some(Value::Object(extra)) = map.remove("extra")
        {
            for (k, v) in extra {
                map.insert(k, v);
            }
        }
        let mut text = serde_json::to_string_pretty(&canonical(&value)).expect("json");
        text.push('\n');
        text
    }

    /// The node with `id`.
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The node with `id`, mutably.
    pub fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    /// Reads `node:Component.field` (headless editing for tools and agents).
    pub fn get(&self, address: &str) -> Option<&Value> {
        let (id, path) = address.split_once(':')?;
        let mut parts = path.split('.');
        let mut value = self.node(id)?.components.get(parts.next()?)?;
        for p in parts {
            value = match value {
                Value::Object(m) => m.get(p)?,
                Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(value)
    }

    /// Writes `node:Component.field`; the component and intermediate objects
    /// are created as needed. Returns `false` if the node does not exist or
    /// the path runs through a non-object.
    pub fn set(&mut self, address: &str, new: Value) -> bool {
        let Some((id, path)) = address.split_once(':') else {
            return false;
        };
        let Some(node) = self.node_mut(id) else {
            return false;
        };
        apply_override(&mut node.components, path, new)
    }

    /// Checks IDs, parents, cycles, asset references and prefabs (loaded
    /// through `assets`, recursively).
    pub fn validate(&self, assets: &dyn AssetResolver) -> Result<(), SceneError> {
        self.validate_with(assets, |_| true)
    }

    /// Like [`Scene::validate`], also reporting components for which
    /// `known` returns `false`.
    pub fn validate_with(
        &self,
        assets: &dyn AssetResolver,
        known: impl Fn(&str) -> bool,
    ) -> Result<(), SceneError> {
        self.validate_from(&Prefabs::new(assets), &known)
    }

    fn validate_from(
        &self,
        prefabs: &Prefabs,
        known: &dyn Fn(&str) -> bool,
    ) -> Result<(), SceneError> {
        let mut problems = Vec::new();
        self.check(prefabs, known, &mut Vec::new(), &mut problems);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(SceneError::Invalid(problems))
        }
    }

    fn check(
        &self,
        prefabs: &Prefabs,
        known: &dyn Fn(&str) -> bool,
        stack: &mut Vec<String>,
        problems: &mut Vec<Problem>,
    ) {
        let mut seen = BTreeSet::new();
        for node in &self.nodes {
            if !valid_id(&node.id) {
                problems.push(Problem::BadId(node.id.clone()));
            }
            if !seen.insert(node.id.as_str()) {
                problems.push(Problem::DuplicateId(node.id.clone()));
            }
        }
        let parents: BTreeMap<&str, Option<&str>> = self
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.parent.as_deref()))
            .collect();
        for node in &self.nodes {
            if let Some(parent) = &node.parent
                && !parents.contains_key(parent.as_str())
            {
                problems.push(Problem::MissingParent {
                    node: node.id.clone(),
                    parent: parent.clone(),
                });
            }
        }
        // Each cycle once, starting from its smallest ID. A walk up ends
        // where an earlier one was.
        let mut walked: BTreeMap<&str, usize> = BTreeMap::new();
        for (walk, node) in self.nodes.iter().enumerate() {
            let mut chain = Vec::new();
            let mut at = Some((node.id.as_str(), node.parent.as_deref()));
            while let Some((id, parent)) = at {
                if let Some(earlier) = walked.insert(id, walk) {
                    if earlier == walk {
                        let from = chain.iter().position(|c| *c == id).unwrap();
                        let mut cycle: Vec<&str> = chain[from..].to_vec();
                        let min = cycle.iter().enumerate().min_by_key(|(_, c)| **c).unwrap().0;
                        cycle.rotate_left(min);
                        let mut ids: Vec<String> = cycle.iter().map(|s| s.to_string()).collect();
                        ids.push(ids[0].clone());
                        problems.push(Problem::ParentCycle(ids));
                    }
                    break;
                }
                chain.push(id);
                at = parent.map(|p| (p, parents.get(p).copied().flatten()));
            }
        }
        for node in &self.nodes {
            let before = problems.len();
            for (name, value) in &node.components {
                if !known(name) {
                    problems.push(Problem::UnknownComponent {
                        node: node.id.clone(),
                        name: name.clone(),
                    });
                }
                let mut refs = Vec::new();
                asset_refs(value, &mut refs);
                for path in refs {
                    if !prefabs.assets.exists(&path) {
                        problems.push(Problem::BrokenAsset {
                            node: node.id.clone(),
                            path,
                        });
                    }
                }
            }
            let Some(instance) = &node.instance else {
                continue;
            };
            if stack.contains(&instance.scene) {
                let mut cycle = stack.clone();
                cycle.push(instance.scene.clone());
                problems.push(Problem::InstanceCycle(cycle));
                continue;
            }
            let prefab = match prefabs.scene(&instance.scene) {
                Ok(p) => p,
                Err(e) => {
                    problems.push(Problem::BrokenInstance {
                        node: node.id.clone(),
                        scene: instance.scene.clone(),
                        error: e.to_string(),
                    });
                    continue;
                }
            };
            stack.push(instance.scene.clone());
            prefab.check(prefabs, known, stack, problems);
            stack.pop();
            for key in instance.overrides.keys() {
                if !override_target_exists(&prefab, key, prefabs) {
                    problems.push(Problem::BadOverride {
                        node: node.id.clone(),
                        key: key.clone(),
                    });
                }
            }
            // Whether the rest of a key can be written depends on all levels
            // together: an outer one may have changed the component's shape.
            if stack.is_empty() && problems.len() == before && writes_fields(instance, prefabs) {
                let own = Overrides::of(instance);
                let _ =
                    prefab.flatten_into(prefabs, &node.id, None, &own, &mut Vec::new(), problems);
            }
        }
    }

    /// Expands prefabs (applying overrides) into nodes with path IDs, parents
    /// before children, siblings in document order.
    pub fn flatten(&self, assets: &dyn AssetResolver) -> Result<Vec<FlatNode>, SceneError> {
        let prefabs = Prefabs::new(assets);
        self.validate_from(&prefabs, &|_| true)?;
        let mut out = Vec::new();
        let none = Overrides::default();
        let mut problems = Vec::new();
        self.flatten_into(&prefabs, "", None, &none, &mut out, &mut problems)?;
        if problems.is_empty() {
            Ok(out)
        } else {
            Err(SceneError::Invalid(problems))
        }
    }

    fn flatten_into(
        &self,
        prefabs: &Prefabs,
        prefix: &str,
        root_parent: Option<&str>,
        overrides: &Overrides,
        out: &mut Vec<FlatNode>,
        problems: &mut Vec<Problem>,
    ) -> Result<(), SceneError> {
        let path = |id: &str| {
            if prefix.is_empty() {
                id.to_owned()
            } else {
                format!("{prefix}/{id}")
            }
        };
        for node in self.ordered() {
            let mut flat = FlatNode {
                path: path(&node.id),
                parent: match &node.parent {
                    Some(p) => Some(path(p)),
                    None => root_parent.map(str::to_owned),
                },
                name: node.name.clone(),
                components: node.components.clone(),
            };
            // Overrides from enclosing instances, addressed relative to this
            // document: `id:Component.path`, or deeper `inner/id:...` (handled
            // when the inner instance is expanded).
            for (key, (value, up)) in &overrides.0 {
                if let Some((target, field)) = key.split_once(':')
                    && target == node.id
                    && !apply_override(&mut flat.components, field, value.clone())
                {
                    problems.push(bad_override(prefix, key, *up));
                }
            }
            let own_path = flat.path.clone();
            out.push(flat);
            if let Some(instance) = &node.instance {
                let prefab = prefabs.scene(&instance.scene)?;
                // Overrides for this instance: its own, then the enclosing
                // ones addressed through it (outer wins).
                let mut inner = Overrides::of(instance);
                let through = format!("{}/", node.id);
                for (key, (value, up)) in &overrides.0 {
                    if let Some(rest) = key.strip_prefix(&through) {
                        override_over(&mut inner.0, rest.to_owned(), (value.clone(), up + 1));
                    }
                }
                prefab.flatten_into(prefabs, &own_path, Some(&own_path), &inner, out, problems)?;
            }
        }
        Ok(())
    }

    /// Writes the overrides an instance of this scene has into the scene
    /// itself: what a node of it is after the instance is unpacked. Those
    /// for a scene inside this one go to that instance.
    ///
    /// Fails with a [`Problem::BadOverride`] for each one that has no place
    /// here, and then changes nothing.
    pub fn apply_overrides(
        &mut self,
        overrides: &BTreeMap<String, Value>,
    ) -> Result<(), SceneError> {
        let mut nodes = self.nodes.clone();
        let mut problems = Vec::new();
        for (key, value) in overrides {
            if !write_override(&mut nodes, key, value) {
                let target = key.split_once(':').map_or("", |(target, _)| target);
                problems.push(Problem::BadOverride {
                    node: target.to_owned(),
                    key: key.clone(),
                });
            }
        }
        if !problems.is_empty() {
            return Err(SceneError::Invalid(problems));
        }
        self.nodes = nodes;
        Ok(())
    }

    /// Nodes with parents before children, otherwise in document order.
    fn ordered(&self) -> Vec<&Node> {
        let mut out: Vec<&Node> = Vec::with_capacity(self.nodes.len());
        let nodes: BTreeMap<&str, &Node> = self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let mut placed = BTreeSet::new();
        fn place<'a>(
            nodes: &BTreeMap<&'a str, &'a Node>,
            node: &'a Node,
            placed: &mut BTreeSet<&'a str>,
            out: &mut Vec<&'a Node>,
        ) {
            if !placed.insert(node.id.as_str()) {
                return;
            }
            if let Some(parent) = node.parent.as_deref().and_then(|p| nodes.get(p)) {
                place(nodes, parent, placed, out);
            }
            out.push(node);
        }
        for node in &self.nodes {
            place(&nodes, node, &mut placed, &mut out);
        }
        out
    }
}

/// Writes `Component.field`, making what is missing on the way; `false` if
/// the path runs through something without fields.
fn apply_override(components: &mut BTreeMap<String, Value>, field: &str, new: Value) -> bool {
    let mut parts = field.split('.');
    let Some(component) = parts.next() else {
        return false;
    };
    let mut value = components
        .entry(component.to_owned())
        .or_insert(Value::Null);
    for p in parts {
        if value.is_null() {
            *value = Value::Object(Map::new());
        }
        value = match value {
            Value::Object(m) => m.entry(p.to_owned()).or_insert(Value::Null),
            Value::Array(a) => match p.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                Some(v) => v,
                None => return false,
            },
            _ => return false,
        };
    }
    *value = new;
    true
}

/// Overrides on their way to the nodes they change. With each value, how many
/// instances further out it was written.
#[derive(Default)]
struct Overrides(BTreeMap<String, (Value, usize)>);

impl Overrides {
    fn of(instance: &Instance) -> Self {
        let own = instance.overrides.iter();
        Self(own.map(|(k, v)| (k.clone(), (v.clone(), 0))).collect())
    }
}

/// Puts an outer scene's override over those of an instance: it also replaces
/// the ones inside the value it sets.
fn override_over<T>(inner: &mut BTreeMap<String, T>, key: String, value: T) {
    let inside = format!("{key}.");
    let below = inner.range(inside.clone()..).map(|(k, _)| k);
    let below: Vec<String> = below
        .take_while(|k| k.starts_with(&inside))
        .cloned()
        .collect();
    for key in below {
        inner.remove(&key);
    }
    inner.insert(key, value);
}

/// Names the instance that wrote the override: `up` further out than the one
/// at `path`.
fn bad_override(path: &str, key: &str, up: usize) -> Problem {
    let (mut node, mut key) = (path, key.to_owned());
    for _ in 0..up {
        let Some((outer, name)) = node.rsplit_once('/') else {
            break;
        };
        key = format!("{name}/{key}");
        node = outer;
    }
    Problem::BadOverride {
        node: node.to_owned(),
        key,
    }
}

/// Whether an override here or in a prefab inside writes a part of a
/// component. Only those can fail where the component exists.
fn writes_fields(instance: &Instance, prefabs: &Prefabs) -> bool {
    let field = |key: &String| key.split_once(':').is_some_and(|(_, f)| f.contains('.'));
    instance.overrides.keys().any(field)
        || prefabs.scene(&instance.scene).is_ok_and(|prefab| {
            let mut inside = prefab.nodes.iter().filter_map(|n| n.instance.as_ref());
            inside.any(|instance| writes_fields(instance, prefabs))
        })
}

/// Writes one override of an instance into the nodes of its scene, or into
/// the instance there that it goes through.
fn write_override(nodes: &mut [Node], key: &str, value: &Value) -> bool {
    let Some((target, field)) = key.split_once(':') else {
        return false;
    };
    let (head, rest) = match target.split_once('/') {
        Some((head, rest)) => (head, Some(rest)),
        None => (target, None),
    };
    let Some(node) = nodes.iter_mut().find(|n| n.id == head) else {
        return false;
    };
    match (rest, &mut node.instance) {
        (None, _) => apply_override(&mut node.components, field, value.clone()),
        (Some(rest), Some(inner)) => {
            let key = format!("{rest}:{field}");
            override_over(&mut inner.overrides, key, value.clone());
            true
        }
        (Some(_), None) => false,
    }
}

/// Whether `child/path:Component.field` names a node (and an existing
/// component) inside `prefab`, following nested instances.
fn override_target_exists(prefab: &Scene, key: &str, prefabs: &Prefabs) -> bool {
    let Some((target, field)) = key.split_once(':') else {
        return false;
    };
    let component = field.split('.').next().unwrap_or("");
    match target.split_once('/') {
        None => prefab
            .node(target)
            .is_some_and(|n| n.components.contains_key(component)),
        Some((head, rest)) => prefab
            .node(head)
            .and_then(|n| n.instance.as_ref())
            .and_then(|i| prefabs.scene(&i.scene).ok())
            .is_some_and(|inner| {
                override_target_exists(&inner, &format!("{rest}:{field}"), prefabs)
            }),
    }
}

/// Builds scenes in code.
pub struct SceneBuilder {
    scene: Scene,
}

/// Builds one node.
pub struct NodeBuilder {
    node: Node,
}

impl NodeBuilder {
    /// Sets the parent ID.
    pub fn parent(mut self, id: &str) -> Self {
        self.node.parent = Some(id.to_owned());
        self
    }

    /// Sets the display name.
    pub fn name(mut self, name: &str) -> Self {
        self.node.name = name.to_owned();
        self
    }

    /// Adds a component value.
    pub fn component(mut self, name: &str, value: Value) -> Self {
        self.node.components.insert(name.to_owned(), value);
        self
    }

    /// Adds a typed component under `name`.
    pub fn with<T: Serialize>(self, name: &str, value: &T) -> Self {
        let value = serde_json::to_value(value).expect("component serializes");
        self.component(name, value)
    }

    /// Instances another scene under this node.
    pub fn instance(mut self, scene: &str) -> Self {
        self.node.instance = Some(Instance {
            scene: scene.to_owned(),
            overrides: BTreeMap::new(),
        });
        self
    }

    /// Overrides `child:Component.field` of the instance.
    pub fn override_value(mut self, key: &str, value: Value) -> Self {
        self.node
            .instance
            .get_or_insert_with(Instance::default)
            .overrides
            .insert(key.to_owned(), value);
        self
    }
}

impl SceneBuilder {
    /// Adds a node.
    pub fn node(mut self, id: &str, f: impl FnOnce(NodeBuilder) -> NodeBuilder) -> Self {
        let node = f(NodeBuilder {
            node: Node {
                id: id.to_owned(),
                ..Node::default()
            },
        })
        .node;
        self.scene.nodes.push(node);
        self
    }

    /// Sets the game schema version.
    pub fn schema(mut self, schema: u32) -> Self {
        self.scene.schema = schema;
        self
    }

    /// Adds caller metadata.
    pub fn metadata(mut self, key: &str, value: Value) -> Self {
        self.scene.metadata.insert(key.to_owned(), value);
        self
    }

    /// The scene.
    pub fn build(self) -> Scene {
        self.scene
    }
}
