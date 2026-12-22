//! The actions that add nodes and arrange them: ready-made things, copies,
//! names and places in the tree.
use super::Editor;
use crate::action::EditorAction;
use crate::command::EditCommand;
use crate::kinds;
use crate::xform::{self, Finder, TRANSFORM, Xform};
use quasar_scene::{Node, Scene};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The commands that add `node`, with all that is in it, as `id` under
/// `parent`.
fn add_commands(node: &Node, id: &str, parent: Option<String>) -> Vec<EditCommand> {
    let id = || id.to_owned();
    let mut commands = vec![EditCommand::AddNode {
        id: id(),
        parent,
        name: node.name.clone(),
    }];
    for (component, value) in &node.components {
        commands.push(EditCommand::SetComponent {
            id: id(),
            component: component.clone(),
            value: value.clone(),
        });
    }
    if let Some(instance) = &node.instance {
        commands.push(EditCommand::SetInstance {
            id: id(),
            scene: Some(instance.scene.clone()),
        });
        for (key, value) in &instance.overrides {
            commands.push(EditCommand::SetOverride {
                id: id(),
                key: key.clone(),
                value: Some(value.clone()),
            });
        }
    }
    commands
}

/// The next node after `id` under the same parent that is not in `moving`.
fn next_beside(scene: &Scene, id: &str, moving: &HashSet<&str>) -> Option<String> {
    let at = scene.nodes.iter().position(|n| n.id == id)?;
    let parent = &scene.nodes[at].parent;
    let mut after = scene.nodes[at + 1..].iter();
    after
        .find(|n| n.parent == *parent && !moving.contains(n.id.as_str()))
        .map(|n| n.id.clone())
}

/// `node`'s `Transform` moved from below `from` to below `to`, so that it
/// stays where it is in the world. `None` without one, or when it is there.
fn moved(node: &Node, from: &Xform, to: &Xform) -> Option<Value> {
    if from == to {
        return None;
    }
    let old = node.components.get(TRANSFORM)?;
    let world = from.then(&Xform::from_value(old));
    Some(to.inside(&world).write(Some(old)))
}

/// IDs that are free, for many new nodes at once.
pub(super) struct Names<'a> {
    taken: HashSet<&'a str>,
    new: HashSet<String>,
    /// The number to go on from for each name.
    next: HashMap<String, usize>,
}

impl<'a> Names<'a> {
    pub(super) fn new(scene: &'a Scene) -> Self {
        Self {
            taken: scene.nodes.iter().map(|n| n.id.as_str()).collect(),
            new: HashSet::new(),
            next: HashMap::new(),
        }
    }

    fn used(&self, id: &str) -> bool {
        self.taken.contains(id) || self.new.contains(id)
    }

    /// A free ID like `id`: coin7 makes coin8, not coin72.
    fn like(&mut self, id: &str) -> String {
        let base = id.trim_end_matches(|c: char| c.is_ascii_digit());
        let base = if self.used(id) && !base.is_empty() {
            base
        } else {
            id
        };
        let from = self.next.get(base).copied().unwrap_or(1);
        let (id, number) = super::unused_id_from(base, from, |id| self.used(id));
        self.next.insert(base.to_owned(), number + 1);
        self.new.insert(id.clone());
        id
    }
}

/// Fields of the scene that have `text` as their value, as
/// `node:Component.field`.
fn mentions(scene: &Scene, text: &str) -> Vec<String> {
    fn search(value: &Value, text: &str, at: &str, out: &mut Vec<String>) {
        match value {
            Value::String(s) if s == text => out.push(at.to_owned()),
            Value::Array(all) => {
                for (i, value) in all.iter().enumerate() {
                    search(value, text, &format!("{at}.{i}"), out);
                }
            }
            Value::Object(all) => {
                for (key, value) in all {
                    search(value, text, &format!("{at}.{key}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for node in &scene.nodes {
        for (component, value) in &node.components {
            search(value, text, &format!("{}:{component}", node.id), &mut out);
        }
    }
    out
}

impl Editor {
    /// What `node.copy` copied, for `node.paste`.
    pub fn copied(&self) -> &[Node] {
        &self.copied
    }

    /// Where a node is in the world.
    fn place(&self, id: &str) -> Xform {
        let nodes = Finder::new(self.scene(), 1);
        let Some(node) = nodes.get(id) else {
            return Xform::IDENTITY;
        };
        let local = nodes.local(id).unwrap_or(Xform::IDENTITY);
        xform::parent_world(&nodes, node).then(&local)
    }

    fn check_node(&self, id: &str) -> Result<&Node, String> {
        let node = self.scene().node(id);
        node.ok_or_else(|| format!("no node '{id}'"))
    }

    /// Performs the actions of this file.
    pub(super) fn arrange(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        match action {
            A::NodeKinds {} => {
                let kinds = kinds::matching(self.schema().as_ref(), "");
                let list = kinds.iter().map(|k| {
                    json!({"kind": k.id, "name": k.name, "group": k.group, "about": k.about,
                           "components": k.components()})
                });
                Ok(json!({"kinds": list.collect::<Vec<_>>()}))
            }
            A::NodeAdd {
                kind,
                id,
                parent,
                at,
            } => self.add_kind(&kind, id, parent, at),
            A::NodeRename { id, to } => self.rename(&id, to.trim()),
            A::NodeCopy { ids } => {
                let ids = self.ids(ids)?;
                if ids.is_empty() {
                    return Err("nothing selected".into());
                }
                self.copied = self.copy(&ids);
                Ok(json!({"nodes": self.copied}))
            }
            A::NodePaste { nodes, parent } => {
                let nodes = nodes.unwrap_or_else(|| self.copied.clone());
                if nodes.is_empty() {
                    return Err("nothing to paste: copy a node first".into());
                }
                let beside = || self.scene().node(self.state.primary()?)?.parent.clone();
                let parent = parent.or_else(beside);
                self.paste(nodes, parent)
            }
            A::NodeDuplicate { ids } => {
                let ids = self.ids(ids)?;
                self.duplicate(&ids)
            }
            A::NodeReparent {
                ids,
                parent,
                before,
                keep_local,
            } => {
                let ids = self.ids(ids)?;
                self.move_nodes(&ids, parent, before, keep_local)
            }
            _ => Err("not an action of the scene tree".into()),
        }
    }

    fn add_kind(
        &mut self,
        kind: &str,
        id: Option<String>,
        parent: Option<String>,
        at: Option<[f32; 3]>,
    ) -> Result<Value, String> {
        let known = |k: &&kinds::Kind| k.fits(self.schema().as_ref());
        let kind = kinds::find(kind).filter(known).ok_or_else(|| {
            let all = kinds::matching(self.schema().as_ref(), "");
            let all: Vec<&str> = all.iter().map(|k| k.id).collect();
            format!("no kind '{kind}': there are {}", all.join(", "))
        })?;
        let mut node = kind.node();
        // How far down it reaches from its own middle.
        let mut around = node
            .components
            .get(TRANSFORM)
            .map_or(Xform::IDENTITY, Xform::from_value);
        around.translation = [0.0; 3];
        let parts = self.shapes().of(self.assets_root(), &node, &around);
        let low = crate::shapes::bounds(&parts).map_or(0.0, |(low, _)| low[1]);
        let components = kinds::placed(kind.components(), at.unwrap_or_default(), low);
        let complete = |components: serde_json::Map<String, Value>| {
            let all = components.into_iter();
            all.map(|(name, value)| {
                let value = self.complete(&name, value);
                (name, value)
            })
            .collect()
        };
        node.components = complete(components);
        // In realistic light the brightness is that of one unit away: 1 is a
        // candle.
        let realistic = |n: &Node| n.components.contains_key("Lighting3d");
        if let Some(light) = node.components.get_mut("Light")
            && let Some(bright) = match light["kind"].as_str() {
                Some("point") => Some(10.0),
                Some("spot") => Some(20.0),
                _ => None,
            }
            && self.scene().nodes.iter().any(realistic)
        {
            light["intensity"] = json!(bright);
        }
        let inside = kind.inside().map(|(name, components)| Node {
            id: self.unused_id(name),
            components: complete(components),
            ..Node::default()
        });
        if let Some(sprite) = node.components.get_mut("Sprite") {
            let front = self.front_layer();
            if front > sprite["layer"].as_i64().unwrap_or(0) {
                sprite["layer"] = json!(front);
            }
        }
        if let Some(parent) = &parent {
            self.check_node(parent)?;
            if let Some(place) = moved(&node, &Xform::IDENTITY, &self.place(parent)) {
                node.components.insert(TRANSFORM.into(), place);
            }
        }
        let id = id.unwrap_or_else(|| self.unused_id(kind.id));
        let mut commands = add_commands(&node, &id, parent);
        if let Some(inside) = &inside {
            commands.extend(add_commands(inside, &inside.id, Some(id.clone())));
        }
        self.edit(commands)?;
        self.state.selection = vec![id.clone()];
        Ok(json!({"id": id, "revision": self.session.revision()}))
    }

    /// `value` as it is, or with the other fields of `component` for a
    /// schema that wants them all.
    fn complete(&self, component: &str, value: Value) -> Value {
        let schema = self.schema();
        if schema.check(component, &value).is_ok() {
            return value;
        }
        let mut full = schema.default_value(component).map(crate::choices::tidy);
        match (&mut full, value) {
            (Some(Value::Object(full)), Value::Object(own)) => full.extend(own),
            (_, value) => return value,
        }
        full.unwrap_or_default()
    }

    fn rename(&mut self, id: &str, to: &str) -> Result<Value, String> {
        self.check_node(id)?;
        let mut still = Vec::new();
        if id != to {
            // The edit drops IDs that are gone from these.
            let state = &self.state;
            let mut lists = [&state.selection, &state.hidden, &state.locked].map(Clone::clone);
            self.edit(vec![EditCommand::SetId {
                id: id.to_owned(),
                to: to.to_owned(),
            }])?;
            for one in lists.iter_mut().flatten().filter(|one| *one == id) {
                *one = to.to_owned();
            }
            [self.state.selection, self.state.hidden, self.state.locked] = lists;
            still = mentions(self.scene(), id);
        }
        Ok(json!({"id": to, "mentions": still, "revision": self.session.revision()}))
    }

    /// `ids` and all under them, the top ones without a parent and with
    /// their place in the world.
    fn copy(&self, ids: &[String]) -> Vec<Node> {
        let nodes = Finder::new(self.scene(), usize::MAX);
        let mut out = Vec::new();
        for root in self.roots_of(ids) {
            let node = nodes.get(&root).expect("checked");
            let mut top = node.clone();
            let above = xform::parent_world(&nodes, node);
            if let Some(place) = moved(&top, &above, &Xform::IDENTITY) {
                top.components.insert(TRANSFORM.into(), place);
            }
            top.parent = None;
            out.push(top);
            let below = nodes.below(&root);
            out.extend(below.iter().filter_map(|id| nodes.get(id)).cloned());
        }
        out
    }

    /// Commands that add `nodes` with free IDs, those without a parent
    /// among them under `parent`; and the IDs of these.
    pub(super) fn add_copies(
        nodes: &[Node],
        parent: Option<&str>,
        names: &mut Names<'_>,
    ) -> (Vec<EditCommand>, Vec<String>) {
        let mut ids: BTreeMap<&str, String> = BTreeMap::new();
        for node in nodes {
            let id = names.like(&node.id);
            ids.insert(&node.id, id);
        }
        let (mut commands, mut tops) = (Vec::new(), Vec::new());
        // Parents first: a document may list them in any order.
        let mut waiting: Vec<&Node> = nodes.iter().collect();
        let mut added: HashSet<&str> = HashSet::new();
        loop {
            let before = waiting.len();
            waiting.retain(|node| {
                let above = node.parent.as_deref().filter(|p| ids.contains_key(p));
                if above.is_some_and(|p| !added.contains(p)) {
                    return true;
                }
                added.insert(&node.id);
                let id = &ids[node.id.as_str()];
                let under = match above {
                    Some(p) => Some(ids[p].clone()),
                    None => {
                        tops.push(id.clone());
                        parent.map(str::to_owned)
                    }
                };
                commands.extend(add_commands(node, id, under));
                false
            });
            // The rest, if any, are in each other.
            if waiting.is_empty() || waiting.len() == before {
                return (commands, tops);
            }
        }
    }

    fn paste(&mut self, mut nodes: Vec<Node>, parent: Option<String>) -> Result<Value, String> {
        if let Some(parent) = &parent {
            self.check_node(parent)?;
            let there = self.place(parent);
            let ids: HashSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
            for node in &mut nodes {
                let top = node.parent.as_ref().is_none_or(|p| !ids.contains(p));
                if top && let Some(place) = moved(node, &Xform::IDENTITY, &there) {
                    node.components.insert(TRANSFORM.into(), place);
                }
            }
        }
        let mut names = Names::new(self.scene());
        let (commands, tops) = Self::add_copies(&nodes, parent.as_deref(), &mut names);
        self.edit(commands)?;
        self.state.selection.clone_from(&tops);
        Ok(json!({"ids": tops, "revision": self.session.revision()}))
    }

    fn duplicate(&mut self, ids: &[String]) -> Result<Value, String> {
        let scene = self.scene();
        let nodes = Finder::new(scene, usize::MAX);
        let mut names = Names::new(scene);
        let (mut commands, mut copies) = (Vec::new(), Vec::new());
        // The copies under each parent, which go after the last original.
        let mut beside: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
        let roots = self.roots_of(ids);
        for root in &roots {
            let mut all = vec![nodes.get(root).expect("checked").clone()];
            let parent = all[0].parent.take();
            let below = nodes.below(root);
            all.extend(below.iter().filter_map(|id| nodes.get(id)).cloned());
            let (add, tops) = Self::add_copies(&all, parent.as_deref(), &mut names);
            commands.extend(add);
            beside.entry(parent).or_default().extend(tops.clone());
            copies.extend(tops);
        }
        // What follows the last original of each parent.
        let originals: HashSet<&str> = roots.iter().map(String::as_str).collect();
        let mut next: HashMap<&Option<String>, &str> = HashMap::new();
        for node in &scene.nodes {
            if originals.contains(node.id.as_str()) {
                next.remove(&node.parent);
            } else if beside.contains_key(&node.parent) {
                next.entry(&node.parent).or_insert(&node.id);
            }
        }
        for (parent, ids) in &beside {
            if let Some(next) = next.get(parent) {
                commands.push(EditCommand::Order {
                    ids: ids.clone(),
                    before: Some((*next).to_owned()),
                });
            }
        }
        self.edit(commands)?;
        self.state.selection.clone_from(&copies);
        Ok(json!({"ids": copies, "revision": self.session.revision()}))
    }

    fn move_nodes(
        &mut self,
        ids: &[String],
        parent: Option<String>,
        mut before: Option<String>,
        keep_local: bool,
    ) -> Result<Value, String> {
        let roots = self.roots_of(ids);
        if roots.is_empty() {
            return self.edit(Vec::new());
        }
        let moving: HashSet<&str> = roots.iter().map(String::as_str).collect();
        let nodes = Finder::new(self.scene(), roots.len());
        // Before one that moves too: before the next one that stays.
        if let Some(next) = before.take_if(|b| moving.contains(b.as_str())) {
            before = next_beside(self.scene(), &next, &moving);
        }
        let mut there = Xform::IDENTITY;
        if let Some(parent) = &parent {
            let mut above = Some(self.check_node(parent)?);
            while let Some(node) = above {
                if moving.contains(node.id.as_str()) {
                    return Err(format!("'{}' can't go into itself", node.id));
                }
                above = node.parent.as_deref().and_then(|p| nodes.get(p));
            }
            there = self.place(parent);
        }
        if let Some(before) = &before
            && self.check_node(before)?.parent != parent
        {
            return Err(format!("'{before}' has another parent"));
        }
        let mut commands = Vec::new();
        for id in &roots {
            let node = nodes.get(id).expect("checked");
            if node.parent != parent {
                commands.push(EditCommand::Reparent {
                    id: id.clone(),
                    parent: parent.clone(),
                });
                let from = xform::parent_world(&nodes, node);
                if !keep_local && let Some(value) = moved(node, &from, &there) {
                    commands.push(EditCommand::SetComponent {
                        id: id.clone(),
                        component: TRANSFORM.into(),
                        value,
                    });
                }
            }
        }
        commands.push(EditCommand::Order { ids: roots, before });
        self.edit(commands)
    }
}
