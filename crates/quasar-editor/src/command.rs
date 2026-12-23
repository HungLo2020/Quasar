//! Edit commands and the undoable editing session.
use crate::schema::Schema;
use crate::xform::Finder;
use quasar_scene::{AssetResolver, Instance, Node, Problem, Scene, SceneError, asset_refs};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;

/// One scene edit. The editor shell, the command line and remote control
/// all express edits as these, so a command list built one way replays the
/// same way through the others.
///
/// JSON: `{"op": "add_node", "id": "lamp", "parent": "room"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditCommand {
    /// Adds a node at the end of the document.
    AddNode {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
    },
    /// Removes a node and every node under it.
    RemoveNode { id: String },
    /// Moves a node under another (`None`: to the top level).
    Reparent {
        id: String,
        #[serde(default)]
        parent: Option<String>,
    },
    /// Puts nodes of one parent, with everything under them, right before the
    /// node `before` in the document, or (`None`) after everything else under
    /// their parent. They keep the order they have. Nodes of one parent are
    /// listed in this order.
    Order {
        ids: Vec<String>,
        #[serde(default)]
        before: Option<String>,
    },
    /// Gives a node another ID. The nodes under it stay under it.
    SetId { id: String, to: String },
    /// Sets a node's display name.
    Rename { id: String, name: String },
    /// Adds or replaces a whole component.
    SetComponent {
        id: String,
        component: String,
        value: Value,
    },
    /// Removes a component.
    RemoveComponent { id: String, component: String },
    /// Writes one field: `node:Component.field.path`.
    SetField { address: String, value: Value },
    /// Makes a node instance a scene asset (prefab), or stops it (`None`).
    SetInstance {
        id: String,
        #[serde(default)]
        scene: Option<String>,
    },
    /// Sets (or with `None` clears) a prefab override `child:Component.field`.
    SetOverride {
        id: String,
        key: String,
        #[serde(default)]
        value: Option<Value>,
    },
    /// Sets (or with `None` clears) a scene metadata entry.
    SetMetadata {
        key: String,
        #[serde(default)]
        value: Option<Value>,
    },
    /// Several commands applied all or none, and undone as one step
    /// (duplicating a subtree, moving several nodes with a gizmo).
    Batch { commands: Vec<EditCommand> },
}

impl EditCommand {
    /// A short description for people (the History panel): "Add node
    /// coin under spinner", "Set coin:Transform.scale = \[1,1,1\]".
    pub fn summary(&self) -> String {
        fn short(v: &Value) -> String {
            let t = v.to_string();
            if t.chars().count() > 40 {
                format!("{}…", t.chars().take(39).collect::<String>())
            } else {
                t
            }
        }
        match self {
            Self::AddNode { id, parent, .. } => match parent {
                Some(p) => format!("Add node {id} under {p}"),
                None => format!("Add node {id}"),
            },
            Self::RemoveNode { id } => format!("Delete {id}"),
            Self::Reparent { id, parent } => match parent {
                Some(p) => format!("Move {id} under {p}"),
                None => format!("Move {id} to the top level"),
            },
            Self::Order { ids, before } => {
                let what = match ids.as_slice() {
                    [one] => one.clone(),
                    many => format!("{} nodes", many.len()),
                };
                match before {
                    Some(other) => format!("Put {what} before {other}"),
                    None => format!("Put {what} last"),
                }
            }
            Self::SetId { id, to } => format!("Rename {id} to {to}"),
            Self::Rename { id, name } => format!("Rename {id} to \"{name}\""),
            Self::SetComponent { id, component, .. } => format!("Set {component} on {id}"),
            Self::RemoveComponent { id, component } => format!("Remove {component} from {id}"),
            Self::SetField { address, value } => format!("Set {address} = {}", short(value)),
            Self::SetInstance { id, scene } => match scene {
                Some(s) => format!("Make {id} an instance of {s}"),
                None => format!("Unpack instance {id}"),
            },
            Self::SetOverride { id, key, .. } => format!("Override {key} on {id}"),
            Self::SetMetadata { key, .. } => format!("Set scene metadata {key}"),
            Self::Batch { commands } => match commands.as_slice() {
                [] => "Nothing".to_owned(),
                [one] => one.summary(),
                // A new node and its components reads as the new node.
                [Self::AddNode { id, .. }, rest @ ..]
                    if rest
                        .iter()
                        .all(|c| matches!(c, Self::SetComponent { id: i, .. } if i == id)) =>
                {
                    commands[0].summary()
                }
                [first, ..] => format!("{} and {} more", first.summary(), commands.len() - 1),
            },
        }
    }

    /// Parses one command, or a JSON array of them.
    pub fn parse_many(text: &str) -> Result<Vec<Self>, EditError> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| EditError::Parse(e.to_string()))?;
        Self::from_value_many(value)
    }

    /// One command, or an array of them, from JSON.
    pub fn from_value_many(value: Value) -> Result<Vec<Self>, EditError> {
        let parse =
            |v: Value| serde_json::from_value(v).map_err(|e| EditError::Parse(e.to_string()));
        match value {
            Value::Array(items) => items.into_iter().map(parse).collect(),
            other => Ok(vec![parse(other)?]),
        }
    }

    /// Parses a command list: one JSON command per line; blank lines and
    /// lines starting with `#` are skipped.
    pub fn parse_lines(text: &str) -> Result<Vec<Self>, EditError> {
        let mut out = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            out.push(
                serde_json::from_str(line)
                    .map_err(|e| EditError::Parse(format!("line {}: {e}", n + 1)))?,
            );
        }
        Ok(out)
    }

    /// One line of a command list.
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("commands serialize")
    }

    /// Writes a command list (one JSON command per line).
    pub fn to_lines(commands: &[Self]) -> String {
        commands.iter().map(|c| c.to_line() + "\n").collect()
    }
}

/// Why an edit was refused. A refused edit changes nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum EditError {
    /// The command is not valid JSON or not a known command.
    Parse(String),
    /// The node does not exist.
    NoNode(String),
    /// The ID is taken, empty, or contains `/` or `:`.
    BadId(String),
    /// The component is not registered.
    UnknownComponent(String),
    /// The value does not deserialize as the component.
    BadValue { component: String, error: String },
    /// The address is not `node:Component.field`, or runs through a
    /// non-object.
    BadAddress(String),
    /// The edit would leave the scene invalid (with the problems).
    Invalid(String),
    /// Nothing to undo or redo.
    NothingTo(&'static str),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => write!(f, "bad command: {e}"),
            Self::NoNode(id) => write!(f, "no node '{id}'"),
            Self::BadId(id) => write!(f, "bad or duplicate node id '{id}'"),
            Self::UnknownComponent(c) => write!(f, "unknown component '{c}'"),
            Self::BadValue { component, error } => write!(f, "bad {component}: {error}"),
            Self::BadAddress(a) => write!(f, "bad address '{a}'"),
            Self::Invalid(e) => write!(f, "{e}"),
            Self::NothingTo(what) => write!(f, "nothing to {what}"),
        }
    }
}

impl std::error::Error for EditError {}

/// What undoes one applied command.
#[derive(Clone, Debug)]
enum Restore {
    /// Remove the node at this index (undoes an add).
    Remove(usize),
    /// Put removed nodes back at their indices (ascending).
    Insert(Vec<(usize, Node)>),
    /// Put the nodes at the indices that these cover back at the index each
    /// had.
    Order(Vec<usize>),
    /// Give the node at this index its ID back.
    Id(usize, String),
    /// Put a node back as it was.
    Node(usize, Node),
    /// Put a metadata entry back.
    Metadata(String, Option<Value>),
    /// Restore several, in this order (the reverse of applying).
    Many(Vec<Restore>),
}

/// A scene being edited: every change is a validated [`EditCommand`] with
/// undo and redo. The scene stays valid (IDs, parents, components known to
/// the schema and deserializable, asset references and prefabs resolvable)
/// after every accepted command.
///
/// Files can go missing under it all the same: a deleted prefab, another
/// branch in version control. Such a scene still opens and can be edited;
/// [`problems`](Self::problems) lists what is wrong with its assets, and only
/// a command that adds another problem is refused.
pub struct EditSession {
    scene: Scene,
    schema: Box<dyn Schema + Send + Sync>,
    assets: Box<dyn AssetResolver + Send + Sync>,
    undo: Vec<(EditCommand, Restore)>,
    redo: Vec<EditCommand>,
    revision: u64,
    saved_revision: u64,
    /// Inside a batch: validation waits for its end.
    deferring: bool,
    /// Nodes a batch edited in place (validated alone at its end), and
    /// whether it changed the hierarchy (then the whole scene is).
    touched: Vec<usize>,
    structural: bool,
    /// Where the last node was found: the commands of a batch mostly go
    /// through the scene in order.
    near: usize,
    /// Every node's ID while a long batch runs, which looks up many.
    ids: Option<HashSet<String>>,
    /// A command that is only tried: how to take it back, and the revision
    /// before it.
    trial: Option<(Restore, u64)>,
    /// What is wrong with the assets the scene uses, as last looked at.
    problems: Vec<Problem>,
}

/// What a problem is about, whichever node has it: a copy of a node with a
/// missing asset is not a new problem.
fn subject(problem: &Problem) -> String {
    match problem {
        Problem::BrokenAsset { path, .. } => path.clone(),
        Problem::BrokenInstance { scene, .. } => scene.clone(),
        Problem::BadOverride { key, .. } => format!("override {key}"),
        Problem::UnknownComponent { name, .. } => format!("component {name}"),
        other => other.to_string(),
    }
}

impl fmt::Debug for EditSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EditSession")
            .field("scene", &self.scene.name)
            .field("undo", &self.undo.len())
            .field("redo", &self.redo.len())
            .field("revision", &self.revision)
            .finish()
    }
}

impl EditSession {
    /// Starts editing `scene`, which must already be valid but for the
    /// assets it uses (see [`problems`](Self::problems)).
    pub fn new(
        scene: Scene,
        schema: impl Schema + Send + Sync + 'static,
        assets: impl AssetResolver + Send + Sync + 'static,
    ) -> Result<Self, EditError> {
        let mut session = Self {
            scene,
            schema: Box::new(schema),
            assets: Box::new(assets),
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            saved_revision: 0,
            deferring: false,
            touched: Vec::new(),
            structural: false,
            near: 0,
            ids: None,
            trial: None,
            problems: Vec::new(),
        };
        let nodes = session.scene.nodes.iter();
        let alone = nodes.map(|n| Node {
            id: n.id.clone(),
            parent: n.parent.clone(),
            ..Node::default()
        });
        let alone = Scene {
            nodes: alone.collect(),
            ..Scene::new("")
        };
        session.accept(alone.validate_with(session.assets.as_ref(), |_| true))?;
        session.problems = session.find_problems()?;
        for node in &session.scene.nodes {
            for (component, value) in &node.components {
                session.check_component(component, value)?;
            }
        }
        Ok(session)
    }

    /// What is wrong with what the scene uses, such as a prefab that was
    /// deleted or a component that the game no longer has: as it was when the scene opened, or when an edit was last
    /// refused.
    pub fn problems(&self) -> impl Iterator<Item = String> {
        self.problems.iter().map(ToString::to_string)
    }

    /// The scene as edited so far.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The schema components are checked against.
    pub fn schema(&self) -> &dyn Schema {
        self.schema.as_ref()
    }

    /// The asset resolver references are checked against.
    pub fn assets(&self) -> &dyn AssetResolver {
        self.assets.as_ref()
    }

    /// Bumped by every applied, undone or redone command.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether there are changes since [`mark_saved`](Self::mark_saved).
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// Records that the current scene was saved.
    pub fn mark_saved(&mut self) {
        self.saved_revision = self.revision;
    }

    /// Records that the scene differs from its file (a scene with unsaved
    /// edits reopened after a reload).
    pub fn mark_unsaved(&mut self) {
        self.saved_revision = u64::MAX;
    }

    /// The applied commands, oldest first (the command list that rebuilds
    /// the scene from where the session started).
    pub fn history(&self) -> Vec<EditCommand> {
        self.undo.iter().map(|(c, _)| c.clone()).collect()
    }

    /// How many commands `undo` can undo.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Forgets undone commands (another kind of edit happened after them).
    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Shows the scene as `command` would leave it, for as long as a value
    /// is dragged. It is no step to undo: trying another command, `None`, or
    /// any real change takes it back.
    pub fn try_out(&mut self, command: Option<&EditCommand>) -> Result<(), EditError> {
        self.end_trial();
        let before = self.revision;
        if let Some(command) = command {
            let restore = self.apply_checked(command)?;
            self.revision += 1;
            self.trial = Some((restore, before));
        }
        Ok(())
    }

    /// Whether a command is only being tried.
    pub fn is_trying(&self) -> bool {
        self.trial.is_some()
    }

    fn end_trial(&mut self) {
        if let Some((restore, before)) = self.trial.take() {
            self.restore(restore);
            self.revision += 1;
            if self.saved_revision == before {
                self.saved_revision = self.revision;
            }
        }
    }

    /// Applies one command, or refuses it and changes nothing.
    pub fn apply(&mut self, command: EditCommand) -> Result<(), EditError> {
        self.end_trial();
        let restore = self.apply_checked(&command)?;
        self.undo.push((command, restore));
        self.redo.clear();
        self.revision += 1;
        Ok(())
    }

    /// Applies commands in order, stopping at the first refused one (the
    /// ones before it stay applied). Returns how many applied.
    pub fn apply_all(
        &mut self,
        commands: impl IntoIterator<Item = EditCommand>,
    ) -> Result<usize, (usize, EditError)> {
        let mut n = 0;
        for c in commands {
            self.apply(c).map_err(|e| (n, e))?;
            n += 1;
        }
        Ok(n)
    }

    /// Undoes the last command.
    pub fn undo(&mut self) -> Result<EditCommand, EditError> {
        self.end_trial();
        let (command, restore) = self.undo.pop().ok_or(EditError::NothingTo("undo"))?;
        self.restore(restore);
        self.redo.push(command.clone());
        self.revision += 1;
        Ok(command)
    }

    /// Redoes the last undone command. When a file it needs is gone, it is
    /// refused and can be redone later.
    pub fn redo(&mut self) -> Result<EditCommand, EditError> {
        self.end_trial();
        let command = self.redo.pop().ok_or(EditError::NothingTo("redo"))?;
        let restore = match self.apply_checked(&command) {
            Ok(restore) => restore,
            Err(e) => {
                self.redo.push(command);
                return Err(e);
            }
        };
        self.undo.push((command.clone(), restore));
        self.revision += 1;
        Ok(command)
    }

    fn restore(&mut self, restore: Restore) {
        match restore {
            Restore::Many(all) => {
                for r in all {
                    self.restore(r);
                }
            }
            Restore::Remove(index) => {
                self.scene.nodes.remove(index);
            }
            Restore::Insert(nodes) => {
                // Each at the index it had, in one pass over the scene.
                let mut kept = std::mem::take(&mut self.scene.nodes).into_iter();
                let mut all = Vec::with_capacity(kept.len() + nodes.len());
                for (index, node) in nodes {
                    all.extend(kept.by_ref().take(index - all.len()));
                    all.push(node);
                }
                all.extend(kept);
                self.scene.nodes = all;
            }
            Restore::Order(places) => {
                if let Some(start) = places.iter().min().copied() {
                    let part = &mut self.scene.nodes[start..start + places.len()];
                    let mut nodes: Vec<_> = part.iter_mut().map(std::mem::take).collect();
                    for (place, node) in places.iter().zip(&mut nodes) {
                        part[place - start] = std::mem::take(node);
                    }
                }
            }
            Restore::Id(index, old) => self.set_id(index, old),
            Restore::Node(index, node) => self.scene.nodes[index] = node,
            Restore::Metadata(key, old) => match old {
                Some(v) => {
                    self.scene.metadata.insert(key, v);
                }
                None => {
                    self.scene.metadata.remove(&key);
                }
            },
        }
    }

    fn exists(&self, id: &str) -> bool {
        match &self.ids {
            Some(ids) => ids.contains(id),
            None => self.scene.node(id).is_some(),
        }
    }

    fn index(&mut self, id: &str) -> Result<usize, EditError> {
        let nodes = &self.scene.nodes;
        let (before, after) = nodes.split_at(self.near.min(nodes.len()));
        let found = after
            .iter()
            .position(|n| n.id == id)
            .map(|i| i + before.len())
            .or_else(|| before.iter().rposition(|n| n.id == id))
            .ok_or_else(|| EditError::NoNode(id.to_owned()))?;
        self.near = found;
        Ok(found)
    }

    fn set_id(&mut self, index: usize, id: String) {
        self.ids = None;
        let old = std::mem::replace(&mut self.scene.nodes[index].id, id.clone());
        for node in &mut self.scene.nodes {
            if node.parent.as_ref() == Some(&old) {
                node.parent = Some(id.clone());
            }
        }
    }

    fn check_component(&self, component: &str, value: &Value) -> Result<(), EditError> {
        let known = |what: &str| self.problems.iter().any(|p| subject(p) == what);
        if !self.schema.known(component) {
            // One the scene has already stays as it is written, until the
            // game has it again or someone removes it.
            return match known(&format!("component {component}")) {
                true => Ok(()),
                false => Err(EditError::UnknownComponent(component.to_owned())),
            };
        }
        self.schema
            .check(component, value)
            .map_err(|error| EditError::BadValue {
                component: component.to_owned(),
                error,
            })?;
        let mut refs = Vec::new();
        asset_refs(value, &mut refs);
        let missing = refs.iter().find(|p| !self.assets.exists(p) && !known(p));
        match missing {
            Some(missing) => Err(EditError::Invalid(format!("missing asset '{missing}'"))),
            None => Ok(()),
        }
    }

    /// Everything wrong with the scene.
    fn find_problems(&self) -> Result<Vec<Problem>, EditError> {
        let known = |name: &str| self.schema.known(name);
        match self.scene.validate_with(self.assets.as_ref(), known) {
            Ok(()) => Ok(Vec::new()),
            Err(SceneError::Invalid(problems)) => Ok(problems),
            Err(e) => Err(EditError::Invalid(e.to_string())),
        }
    }

    /// Lets the problems pass that the scene has already.
    fn accept(&self, checked: Result<(), SceneError>) -> Result<(), EditError> {
        let mut problems = match checked {
            Ok(()) => return Ok(()),
            Err(SceneError::Invalid(problems)) => problems,
            Err(e) => return Err(EditError::Invalid(e.to_string())),
        };
        let known: HashSet<String> = self.problems.iter().map(subject).collect();
        problems.retain(|p| !known.contains(&subject(p)));
        if problems.is_empty() {
            return Ok(());
        }
        let text: Vec<String> = problems.iter().map(ToString::to_string).collect();
        Err(EditError::Invalid(text.join("; ")))
    }

    /// Applies a command, or refuses it and changes nothing. A scene that was
    /// broken by a file that has gone since can still be edited.
    fn apply_checked(&mut self, command: &EditCommand) -> Result<Restore, EditError> {
        let refused = match self.apply_inner(command) {
            Err(e @ EditError::Invalid(_)) => e,
            done => return done,
        };
        let now = self.find_problems()?;
        if now == self.problems {
            return Err(refused);
        }
        self.problems = now;
        self.apply_inner(command)
    }

    fn validate(&self) -> Result<(), EditError> {
        if self.deferring {
            return Ok(());
        }
        let known = |name: &str| self.schema.known(name);
        self.accept(self.scene.validate_with(self.assets.as_ref(), known))
    }

    /// Checks one node as [`Self::validate`] would (its id, components,
    /// asset references and instance), without its parent link.
    fn validate_node(&self, index: usize) -> Result<(), EditError> {
        let mut probe = Scene::new(&self.scene.name);
        let mut node = self.scene.nodes[index].clone();
        node.parent = None;
        probe.nodes.push(node);
        let known = |name: &str| self.schema.known(name);
        self.accept(probe.validate_with(self.assets.as_ref(), known))
    }

    /// Edits one node through `edit`, validating the result; the node is
    /// put back if anything fails.
    fn edit_node(
        &mut self,
        id: &str,
        edit: impl FnOnce(&mut Node) -> Result<(), EditError>,
    ) -> Result<Restore, EditError> {
        let index = self.index(id)?;
        let old = self.scene.nodes[index].clone();
        let result = edit(&mut self.scene.nodes[index]).and_then(|()| {
            // The scene was checked before, so an edit that keeps the node's
            // place in the hierarchy can only make that node invalid:
            // check it alone (a 10,000-node scene stays under a
            // millisecond per edit).
            let node = &self.scene.nodes[index];
            let local = node.id == old.id && node.parent == old.parent;
            match (self.deferring, local) {
                (true, true) => {
                    self.touched.push(index);
                    Ok(())
                }
                (true, false) => {
                    self.structural = true;
                    Ok(())
                }
                (false, true) => self.validate_node(index),
                (false, false) => self.validate(),
            }
        });
        match result {
            Ok(()) => Ok(Restore::Node(index, old)),
            Err(e) => {
                self.scene.nodes[index] = old;
                Err(e)
            }
        }
    }

    /// Removes nodes with everything below them, as if one after the other.
    fn remove_nodes(&mut self, ids: &[&str]) -> Result<Restore, EditError> {
        self.structural = true;
        let mut below: std::collections::HashMap<&str, Vec<&str>> = Default::default();
        let mut exist = HashSet::new();
        for n in &self.scene.nodes {
            exist.insert(n.id.as_str());
            if let Some(p) = &n.parent {
                below.entry(p).or_default().push(&n.id);
            }
        }
        let mut doomed: HashSet<&str> = HashSet::new();
        for id in ids {
            // Gone with a node before it, or never there.
            if !exist.contains(id) || doomed.contains(id) {
                return Err(EditError::NoNode((*id).to_owned()));
            }
            let mut next = vec![*id];
            while let Some(id) = next.pop() {
                if let Some(id) = exist.get(id)
                    && doomed.insert(id)
                {
                    next.extend(below.get(id).into_iter().flatten());
                }
            }
        }
        let doomed: HashSet<String> = doomed.into_iter().map(str::to_owned).collect();
        let mut removed = Vec::with_capacity(doomed.len());
        let mut kept = Vec::with_capacity(self.scene.nodes.len() - doomed.len());
        let nodes = std::mem::take(&mut self.scene.nodes);
        for (i, n) in nodes.into_iter().enumerate() {
            if doomed.contains(&n.id) {
                removed.push((i, n));
            } else {
                kept.push(n);
            }
        }
        self.scene.nodes = kept;
        if let Some(ids) = &mut self.ids {
            ids.retain(|id| !doomed.contains(id));
        }
        Ok(Restore::Insert(removed))
    }

    fn apply_inner(&mut self, command: &EditCommand) -> Result<Restore, EditError> {
        match command {
            EditCommand::Batch { commands } => {
                // The scene is checked once, after the whole batch: a batch
                // may pass through states that are only valid together
                // (renaming every reference to a moved asset).
                let outer = std::mem::replace(&mut self.deferring, true);
                if !outer {
                    self.touched.clear();
                    self.structural = false;
                    if commands.len() > 16 {
                        let ids = self.scene.nodes.iter().map(|n| n.id.clone());
                        self.ids = Some(ids.collect());
                    }
                }
                let mut done = Vec::with_capacity(commands.len());
                let mut failed = None;
                let mut rest = commands.as_slice();
                while let Some(c) = rest.first() {
                    // Removals that follow each other are done together.
                    let removed: Vec<&str> = rest
                        .iter()
                        .map_while(|c| match c {
                            EditCommand::RemoveNode { id } => Some(id.as_str()),
                            _ => None,
                        })
                        .collect();
                    rest = &rest[removed.len().max(1)..];
                    let applied = if removed.is_empty() {
                        self.apply_inner(c)
                    } else {
                        self.remove_nodes(&removed)
                    };
                    match applied {
                        Ok(r) => done.push(r),
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                self.deferring = outer;
                if !outer {
                    self.ids = None;
                }
                if failed.is_none() && !outer {
                    let checked = if self.structural {
                        self.validate()
                    } else {
                        let mut touched = std::mem::take(&mut self.touched);
                        touched.sort_unstable();
                        touched.dedup();
                        touched.iter().try_for_each(|&i| self.validate_node(i))
                    };
                    if let Err(e) = checked {
                        failed = Some(e);
                    }
                }
                if let Some(e) = failed {
                    while let Some(r) = done.pop() {
                        self.restore(r);
                    }
                    return Err(e);
                }
                done.reverse();
                Ok(Restore::Many(done))
            }
            EditCommand::AddNode { id, parent, name } => {
                self.structural = true;
                if id.is_empty() || id.contains(['/', ':']) || self.exists(id) {
                    return Err(EditError::BadId(id.clone()));
                }
                if let Some(p) = parent
                    && !self.exists(p)
                {
                    return Err(EditError::NoNode(p.clone()));
                }
                self.scene.nodes.push(Node {
                    id: id.clone(),
                    parent: parent.clone(),
                    name: name.clone(),
                    ..Node::default()
                });
                self.near = self.scene.nodes.len() - 1;
                if let Some(ids) = &mut self.ids {
                    ids.insert(id.clone());
                }
                Ok(Restore::Remove(self.near))
            }
            EditCommand::RemoveNode { id } => self.remove_nodes(&[id]),
            EditCommand::Reparent { id, parent } => {
                if let Some(p) = parent
                    && !self.exists(p)
                {
                    return Err(EditError::NoNode(p.clone()));
                }
                let parent = parent.clone();
                self.edit_node(id, |n| {
                    n.parent = parent;
                    Ok(())
                })
            }
            EditCommand::Order { ids, before } => {
                self.structural = true;
                let Some(first) = ids.first() else {
                    return Err(EditError::Invalid("no nodes to put in order".into()));
                };
                let parent = {
                    let index = self.index(first)?;
                    self.scene.nodes[index].parent.clone()
                };
                let nodes = Finder::new(&self.scene, ids.len());
                let mut moved: HashSet<String> = ids.iter().cloned().collect();
                for id in ids {
                    if nodes.get(id).is_none() {
                        return Err(EditError::NoNode(id.clone()));
                    }
                    moved.extend(nodes.below(id));
                }
                let end = match (before, parent) {
                    (Some(other), _) if moved.contains(other) => {
                        let text = format!("can't go before '{other}', which moves too");
                        return Err(EditError::Invalid(text));
                    }
                    (Some(other), _) => self.index(other)?,
                    (None, Some(parent)) => {
                        let mut near: HashSet<String> = nodes.below(&parent).into_iter().collect();
                        near.insert(parent);
                        let last = self.scene.nodes.iter().rposition(|n| near.contains(&n.id));
                        last.map_or(0, |last| last + 1)
                    }
                    (None, None) => self.scene.nodes.len(),
                };
                let (mut head, mut block, mut tail) = (Vec::new(), Vec::new(), Vec::new());
                for (i, node) in self.scene.nodes.drain(..).enumerate() {
                    match (moved.contains(&node.id), i < end) {
                        (true, _) => block.push((i, node)),
                        (_, true) => head.push((i, node)),
                        (_, false) => tail.push((i, node)),
                    }
                }
                let (places, nodes): (Vec<usize>, _) =
                    head.into_iter().chain(block).chain(tail).unzip();
                self.scene.nodes = nodes;
                // Only the part that changed.
                let same = |(at, place): &(usize, &usize)| at == *place;
                let start = places.iter().enumerate().take_while(same).count();
                let rest = places.iter().enumerate().skip(start).rev();
                let end = places.len() - rest.take_while(same).count();
                Ok(Restore::Order(places[start..end].to_vec()))
            }
            EditCommand::SetId { id, to } => {
                self.structural = true;
                let index = self.index(id)?;
                if to.is_empty() || to.contains(['/', ':']) || self.scene.node(to).is_some() {
                    return Err(EditError::BadId(to.clone()));
                }
                self.set_id(index, to.clone());
                Ok(Restore::Id(index, id.clone()))
            }
            EditCommand::Rename { id, name } => {
                let name = name.clone();
                self.edit_node(id, |n| {
                    n.name = name;
                    Ok(())
                })
            }
            EditCommand::SetComponent {
                id,
                component,
                value,
            } => {
                self.check_component(component, value)?;
                let (component, value) = (component.clone(), value.clone());
                self.edit_node(id, |n| {
                    n.components.insert(component, value);
                    Ok(())
                })
            }
            EditCommand::RemoveComponent { id, component } => {
                let component = component.clone();
                self.edit_node(id, |n| {
                    n.components
                        .remove(&component)
                        .map(drop)
                        .ok_or(EditError::UnknownComponent(component))
                })
            }
            EditCommand::SetField { address, value } => {
                let bad = || EditError::BadAddress(address.clone());
                let (id, path) = address.split_once(':').ok_or_else(bad)?;
                let component = path
                    .split('.')
                    .next()
                    .filter(|c| !c.is_empty())
                    .ok_or_else(bad)?;
                let index = self.index(id)?;
                let old = self.scene.nodes[index].clone();
                if !self.scene.set(address, value.clone()) {
                    self.scene.nodes[index] = old;
                    return Err(bad());
                }
                let updated = self.scene.nodes[index].components[component].clone();
                // The rest of the scene is as it was, and valid.
                match self.check_component(component, &updated) {
                    Ok(()) => Ok(Restore::Node(index, old)),
                    Err(e) => {
                        self.scene.nodes[index] = old;
                        Err(e)
                    }
                }
            }
            EditCommand::SetInstance { id, scene } => {
                let scene = scene.clone();
                self.edit_node(id, |n| {
                    n.instance = scene.map(|scene| Instance {
                        scene,
                        overrides: n.instance.take().map(|i| i.overrides).unwrap_or_default(),
                    });
                    Ok(())
                })
            }
            EditCommand::SetOverride { id, key, value } => {
                let (key, value) = (key.clone(), value.clone());
                self.edit_node(id, |n| {
                    let instance = n.instance.as_mut().ok_or_else(|| {
                        EditError::Invalid(format!("'{}' is not a prefab instance", n.id))
                    })?;
                    match value {
                        Some(v) => {
                            instance.overrides.insert(key, v);
                        }
                        None => {
                            instance.overrides.remove(&key);
                        }
                    }
                    Ok(())
                })
            }
            EditCommand::SetMetadata { key, value } => {
                let old = match value {
                    Some(v) => self.scene.metadata.insert(key.clone(), v.clone()),
                    None => self.scene.metadata.remove(key),
                };
                Ok(Restore::Metadata(key.clone(), old))
            }
        }
    }
}
