//! The actions that add nodes and arrange them: ready-made things, copies,
//! names and places in the tree.
use super::Editor;
use crate::action::EditorAction;
use crate::command::EditCommand;
use crate::kinds;
use crate::xform::{self, TRANSFORM, Xform};
use quasar_scene::{Node, Scene};
use serde_json::{Value, json};
use std::collections::BTreeMap;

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

/// The next node after `id` under the same parent.
fn next_beside(scene: &Scene, id: &str) -> Option<String> {
    let at = scene.nodes.iter().position(|n| n.id == id)?;
    let parent = &scene.nodes[at].parent;
    let mut after = scene.nodes[at + 1..].iter();
    after.find(|n| n.parent == *parent).map(|n| n.id.clone())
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
        let local = xform::local(self.scene(), id).unwrap_or(Xform::IDENTITY);
        xform::parent_world(self.scene(), id).then(&local)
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
        node.components = components
            .into_iter()
            .map(|(name, value)| {
                let value = self.complete(&name, value);
                (name, value)
            })
            .collect();
        if let Some(parent) = &parent {
            self.check_node(parent)?;
            if let Some(place) = moved(&node, &Xform::IDENTITY, &self.place(parent)) {
                node.components.insert(TRANSFORM.into(), place);
            }
        }
        let id = id.unwrap_or_else(|| self.unused_id(kind.id, &[]));
        self.edit(add_commands(&node, &id, parent))?;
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
        let scene = self.scene();
        let mut out = Vec::new();
        for root in self.roots_of(ids) {
            let mut top = scene.node(&root).expect("checked").clone();
            let above = xform::parent_world(scene, &root);
            if let Some(place) = moved(&top, &above, &Xform::IDENTITY) {
                top.components.insert(TRANSFORM.into(), place);
            }
            top.parent = None;
            out.push(top);
            let below = xform::below(scene, &root);
            out.extend(below.iter().filter_map(|id| scene.node(id)).cloned());
        }
        out
    }

    /// Commands that add `nodes` with free IDs, those without a parent
    /// among them under `parent`; and the IDs of these. `taken` are IDs that
    /// earlier commands of the same edit use.
    fn add_copies(
        &self,
        nodes: &[Node],
        parent: Option<&str>,
        taken: &mut Vec<String>,
    ) -> (Vec<EditCommand>, Vec<String>) {
        let mut ids: BTreeMap<&str, String> = BTreeMap::new();
        for node in nodes {
            // coin7 makes coin8, not coin72.
            let base = node.id.trim_end_matches(|c: char| c.is_ascii_digit());
            let used = self.scene().node(&node.id).is_some() || taken.contains(&node.id);
            let base = if used && !base.is_empty() {
                base
            } else {
                &node.id
            };
            let id = self.unused_id(base, taken);
            taken.push(id.clone());
            ids.insert(&node.id, id);
        }
        let (mut commands, mut tops) = (Vec::new(), Vec::new());
        // Parents first: a document may list them in any order.
        let mut waiting: Vec<&Node> = nodes.iter().collect();
        let mut added: Vec<&str> = Vec::new();
        loop {
            let before = waiting.len();
            waiting.retain(|node| {
                let above = node.parent.as_deref().filter(|p| ids.contains_key(p));
                if above.is_some_and(|p| !added.contains(&p)) {
                    return true;
                }
                added.push(&node.id);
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
            let ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
            for node in &mut nodes {
                let top = node.parent.as_ref().is_none_or(|p| !ids.contains(p));
                if top && let Some(place) = moved(node, &Xform::IDENTITY, &there) {
                    node.components.insert(TRANSFORM.into(), place);
                }
            }
        }
        let (commands, tops) = self.add_copies(&nodes, parent.as_deref(), &mut Vec::new());
        self.edit(commands)?;
        self.state.selection.clone_from(&tops);
        Ok(json!({"ids": tops, "revision": self.session.revision()}))
    }

    fn duplicate(&mut self, ids: &[String]) -> Result<Value, String> {
        let scene = self.scene();
        let (mut commands, mut copies, mut taken) = (Vec::new(), Vec::new(), Vec::new());
        for root in self.roots_of(ids) {
            let mut nodes = vec![scene.node(&root).expect("checked").clone()];
            let parent = nodes[0].parent.take();
            let below = xform::below(scene, &root);
            nodes.extend(below.iter().filter_map(|id| scene.node(id)).cloned());
            let (add, tops) = self.add_copies(&nodes, parent.as_deref(), &mut taken);
            commands.extend(add);
            if let Some(next) = next_beside(scene, &root) {
                commands.extend(tops.iter().map(|id| EditCommand::Order {
                    id: id.clone(),
                    before: Some(next.clone()),
                }));
            }
            copies.extend(tops);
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
        // Before one that moves too: before the next one that stays.
        while let Some(next) = before.take_if(|b| roots.contains(b)) {
            before = next_beside(self.scene(), &next);
        }
        let mut there = Xform::IDENTITY;
        if let Some(parent) = &parent {
            let mut above = Some(self.check_node(parent)?);
            while let Some(node) = above {
                if roots.contains(&node.id) {
                    return Err(format!("'{}' can't go into itself", node.id));
                }
                above = node.parent.as_ref().and_then(|p| self.scene().node(p));
            }
            there = self.place(parent);
        }
        if let Some(before) = &before
            && self.check_node(before)?.parent != parent
        {
            return Err(format!("'{before}' has another parent"));
        }
        let mut commands = Vec::new();
        for id in roots {
            let node = self.check_node(&id)?;
            if node.parent != parent {
                commands.push(EditCommand::Reparent {
                    id: id.clone(),
                    parent: parent.clone(),
                });
                let from = xform::parent_world(self.scene(), &id);
                if !keep_local && let Some(value) = moved(node, &from, &there) {
                    commands.push(EditCommand::SetComponent {
                        id: id.clone(),
                        component: TRANSFORM.into(),
                        value,
                    });
                }
            }
            commands.push(EditCommand::Order {
                id,
                before: before.clone(),
            });
        }
        self.edit(commands)
    }
}
