//! Behaviour trees (`.tree.json`, feature `behaviour-trees`): what characters
//! do. While the game plays, the panel shows what the selected one is doing.
//!
//! Nodes are numbered from the top down, each before what is in it, from 0; a
//! choice of a utility node counts as one. Actions are for the open tree unless
//! `path` is given, and for the selected node unless `node` is. Undoable:
//!
//! - `tree.add {kind, action?}` puts a node into the selected one, or after it if
//!   nothing fits in there
//! - `tree.wrap {kind}` puts a new node around it, `tree.unwrap` takes it away
//!   from around what is in it, `tree.remove` removes it with what is in it
//! - `tree.move {node, into, before?}`
//! - `tree.set {field, value}`: `seconds`, `action`, `action.speed`, `if.0.below`
//! - `tree.fact.add {fact?}`, `tree.fact.remove {at}`: the conditions of a `when`,
//!   or what a choice is scored by
//!
//! Not undoable: `tree.new {path, node?}`, `tree.select {node}` and
//! `tree.describe`, with the actions and facts of the game.
use super::fields::tidy;
use super::{GameApp, doc_path, schema, whole};
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem, PanelTree, PanelTreeRow, RowTone};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_systems::behaviour_trees::{BehaviourTrees, Memory, Status, WrittenNode};
use quasar_ui::property::PropertyValue;
use serde_json::{Map, Value, json};
use std::any::Any;
use std::sync::OnceLock;

mod item;
use item::{Inside, Item, call_fields, call_name, inside, set_at, tree_text};

pub const KIND: &str = "tree";
/// What the files of trees end with.
pub use quasar_systems::behaviour_trees::SUFFIX;
/// The panel's title, and the state key of the selected node.
pub const PANEL: &str = "Behaviour";
const SELECTED: &str = "tree";
/// The component that names a tree, and the one with what it does.
const COMPONENT: &str = "BehaviourTree";
const STATE: &str = "BehaviourTreeState";

/// Every kind of node, and what it does.
const KINDS: &[(&str, &str)] = &[
    ("do", "an action of the game"),
    ("sequence", "one after the other, until one fails"),
    ("selector", "the first that doesn't fail"),
    ("when", "only while conditions hold"),
    ("utility", "the choice with the best score"),
    ("parallel", "all at the same time"),
    ("wait", "nothing for a while"),
    ("cooldown", "not again for a while"),
    ("time_limit", "fails if it takes too long"),
    ("repeat", "again and again"),
    ("try", "done even if it fails"),
    ("not", "done if it fails"),
];

/// An open tree.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeDoc {
    /// The JSON of its first node.
    pub tree: Value,
}

fn read(tree: Value) -> Result<Value, String> {
    serde_json::from_value::<WrittenNode>(tree.clone()).map_err(|e| e.to_string())?;
    Ok(tidy(&tree))
}

impl Document for TreeDoc {
    /// `{"tree": <the whole tree>}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let tree = op.get("tree").ok_or("a tree op has 'tree'")?;
        let tree = read(tree.clone())?;
        if tree == self.tree {
            return Ok(Value::Null);
        }
        Ok(json!({ "tree": std::mem::replace(&mut self.tree, tree) }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok((tree_text(&self.tree) + "\n").into_bytes())
    }

    fn summary(&self) -> Value {
        json!({ "tree": self.tree })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The actions and facts of the game: an extension of the [`Editor`]. They are
/// looked up when they are first needed.
struct Game(OnceLock<BehaviourTrees>);

fn game(editor: &Editor) -> Option<&BehaviourTrees> {
    let game = editor.extension::<Game>()?;
    let trees = game.0.get_or_init(|| {
        let Some(GameApp(make)) = editor.extension::<GameApp>() else {
            return BehaviourTrees::default();
        };
        let trees = make().world_mut().remove_resource::<BehaviourTrees>();
        trees.unwrap_or_default()
    });
    Some(trees)
}

type Names = Vec<(String, Value)>;

fn known(editor: &Editor) -> (Names, Names) {
    fn own<'a>(all: impl Iterator<Item = (&'a str, &'a Value)>) -> Names {
        all.map(|(name, fields)| (name.to_owned(), tidy(fields)))
            .collect()
    }
    game(editor).map_or_else(Default::default, |g| (own(g.actions()), own(g.facts())))
}

/// The names of the actions of the game.
pub(crate) fn action_names(editor: &Editor) -> Vec<String> {
    let (actions, _) = known(editor);
    actions.into_iter().map(|(name, _)| name).collect()
}

/// What a file has for the action or fact `name`.
fn call(all: &Names, name: &str) -> Value {
    let fields = all.iter().find(|(n, _)| n == name).map(|(_, f)| f);
    match fields.and_then(Value::as_object) {
        Some(fields) if !fields.is_empty() => json!({ name: fields }),
        _ => json!(name),
    }
}

/// The problem that the game has with a tree.
fn problem(editor: &Editor, tree: &Value) -> Option<String> {
    let game = game(editor)?;
    // An editor without the game's code knows none.
    if game.actions().next().is_none() && game.facts().next().is_none() {
        return None;
    }
    game.check(&tree.to_string()).err()
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a TreeDoc, String> {
    super::doc_for(
        editor,
        args,
        "open a behaviour tree first (doc.open a .tree.json)",
    )
}

/// The selected node.
fn selected(editor: &Editor, count: usize) -> usize {
    let node = editor.tool_settings(SELECTED).get("node");
    let node = node.and_then(Value::as_u64).unwrap_or(0) as usize;
    node.min(count.saturating_sub(1))
}

fn select(editor: &mut Editor, node: usize) -> Result<Value, String> {
    editor.set_tool_settings(SELECTED, json!({ "node": node }))
}

/// The number in the argument `key`, which a row of the panel gives as text.
fn number(args: &Value, key: &str) -> Result<Option<usize>, String> {
    match &args[key] {
        Value::String(text) if text.is_empty() => Ok(None),
        Value::String(text) => (text.parse().map(Some)).map_err(|_| format!("no node '{text}'")),
        _ => Ok(whole(args, key)?.map(|n| n as usize)),
    }
}

/// Changes the tree as one step to undo. `change` gets the node that it is about
/// and returns the one to select, by its [`Item::id`].
fn edit(
    editor: &mut Editor,
    args: &Value,
    change: impl FnOnce(&mut Item, usize) -> Result<usize, String>,
) -> Result<Value, String> {
    let old = doc_for(editor, args)?.tree.clone();
    let mut item = Item::read(&old);
    let count = item.count();
    let node = number(args, "node")?.unwrap_or_else(|| selected(editor, count));
    if node >= count {
        return Err(format!("there is no node {node}; the tree has {count}"));
    }
    let next = change(&mut item, node)?;
    let place = item.place(next).unwrap_or(0);
    let tree = read(item.write())?;
    // What was wrong before may stay so while it is put right.
    if let Some(problem) = problem(editor, &tree)
        && self::problem(editor, &old).is_none()
    {
        return Err(problem);
    }
    editor.edit_document(doc_path(args), &json!({ "tree": tree }))?;
    select(editor, place)?;
    Ok(json!({ "node": place }))
}

fn new_tree(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = doc_path(args).ok_or("give the 'path' of the new tree")?;
    let mut path = crate::docs::clean_path(path)?;
    if !path.ends_with(SUFFIX) {
        path += SUFFIX;
    }
    let file = editor.assets_root().join(&path);
    if file.exists() {
        return Err(format!("{path} is there already"));
    }
    let node = args.get("node").and_then(Value::as_str).map(str::to_owned);
    if let Some(id) = &node {
        let has = |n: &quasar_scene::Node| n.components.contains_key(COMPONENT);
        if !editor.scene().node(id).is_some_and(has) {
            return Err(format!("{id} has no {COMPONENT}"));
        }
    }
    let empty = json!({"kind": "selector", "of": []});
    crate::docs::save(&file, (tree_text(&empty) + "\n").as_bytes())?;
    if let Some(id) = node {
        editor.edit(vec![EditCommand::SetField {
            address: format!("{id}:{COMPONENT}.file"),
            value: json!(path),
        }])?;
    }
    select(editor, 0)?;
    Ok(json!({ "path": path }))
}

/// The JSON of a new node.
fn new_node(editor: &Editor, kind: &str, action: Option<&str>) -> Result<Value, String> {
    let (actions, facts) = known(editor);
    let first = |all: &Names| all.first().map(|(name, _)| name.clone());
    Ok(match kind {
        "do" => {
            let name = action.map(str::to_owned).or_else(|| first(&actions));
            let name = name.ok_or("the game has no actions yet: App::add_action")?;
            json!({"kind": kind, "action": call(&actions, &name)})
        }
        "when" => {
            let fact = first(&facts).ok_or("the game has no facts yet: App::add_fact")?;
            json!({"kind": kind, "if": [{"fact": call(&facts, &fact)}]})
        }
        "wait" => json!({"kind": kind, "seconds": 1}),
        "time_limit" | "cooldown" => json!({"kind": kind, "seconds": 5}),
        _ if KINDS.iter().any(|(name, _)| *name == kind) => json!({ "kind": kind }),
        _ => {
            let kinds: Vec<_> = KINDS.iter().map(|(name, _)| *name).collect();
            return Err(format!("no kind '{kind}': there are {}", kinds.join(", ")));
        }
    })
}

fn kind_arg(args: &Value) -> Result<&str, String> {
    Ok(args["kind"].as_str().ok_or("'kind' is required")?)
}

fn add_node(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let action = args["action"].as_str().filter(|a| !a.is_empty());
    // An action alone says enough.
    let kind = if action.is_some() {
        "do"
    } else {
        kind_arg(args)?
    };
    let new = Item::read(&new_node(editor, kind, action)?);
    edit(editor, args, |tree, node| Ok(tree.add(node, new)))
}

fn wrap(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let new = Item::read(&new_node(editor, kind_arg(args)?, None)?);
    edit(editor, args, |tree, node| tree.wrap(node, new))
}

fn set(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let field = args["field"].as_str().ok_or("'field' is required")?;
    let (actions, facts) = known(editor);
    let mut value = args["value"].clone();
    // Another action or fact comes with fields of its own.
    if let Some(name) = value.as_str() {
        match field.rsplit('.').next() {
            Some("action") => value = call(&actions, name),
            Some("fact") => value = call(&facts, name),
            Some("curve") => value = curve(name)?,
            Some("pick") => {
                value = match name {
                    "weighted" => json!({"kind": name, "among": 3}),
                    _ => json!({ "kind": name }),
                }
            }
            // These can be left empty.
            Some("above" | "below" | "needs" | "times") => {
                let number = name.trim();
                value = match number.is_empty() {
                    true => Value::Null,
                    false => serde_json::from_str(number)
                        .ok()
                        .filter(Value::is_number)
                        .ok_or_else(|| format!("'{number}' is not a number"))?,
                };
            }
            _ => {}
        }
    }
    let path: Vec<&str> = field.split('.').collect();
    edit(editor, args, |tree, node| {
        let item = tree.find(node).ok_or("no such node")?;
        if matches!(field, "kind" | "of" | "then") {
            return Err(format!("'{field}' is changed with tree.add and tree.wrap"));
        }
        set_at(&mut item.fields, &path, value)?;
        Ok(node)
    })
}

/// A curve of this kind to begin with.
fn curve(kind: &str) -> Result<Value, String> {
    Ok(match kind {
        "linear" | "smooth" => json!({ "kind": kind }),
        "power" => json!({"kind": kind, "exponent": 2}),
        "logistic" => json!({"kind": kind, "middle": 0.5, "steepness": 10}),
        "step" => json!({"kind": kind, "at": 0.5}),
        "points" => json!({"kind": kind, "points": [[0, 0], [1, 1]]}),
        _ => {
            return Err(format!(
                "no curve '{kind}': there are {}",
                CURVES.join(", ")
            ));
        }
    })
}

const CURVES: [&str; 6] = ["linear", "power", "smooth", "logistic", "step", "points"];

/// The list of facts that a node has.
fn facts_key(kind: &str) -> Result<&'static str, String> {
    match kind {
        "when" => Ok("if"),
        "choice" => Ok("score"),
        _ => Err(format!(
            "a {kind} node has no facts; a when node or a choice has"
        )),
    }
}

fn add_fact(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let (_, facts) = known(editor);
    let name = args["fact"].as_str().filter(|f| !f.is_empty());
    let name = name.map(str::to_owned);
    let name = name.or_else(|| facts.first().map(|(name, _)| name.clone()));
    let name = name.ok_or("the game has no facts yet: App::add_fact")?;
    let fact = json!({ "fact": call(&facts, &name) });
    edit(editor, args, |tree, node| {
        let item = tree.find(node).ok_or("no such node")?;
        let list = item.fields.entry(facts_key(&item.kind)?);
        if let Some(list) = list.or_insert_with(|| json!([])).as_array_mut() {
            list.push(fact);
        }
        Ok(node)
    })
}

fn remove_fact(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let at = whole(args, "at")?.ok_or("'at' is required")? as usize;
    edit(editor, args, |tree, node| {
        let item = tree.find(node).ok_or("no such node")?;
        let list = item.fields.get_mut(facts_key(&item.kind)?);
        match list.and_then(Value::as_array_mut) {
            Some(list) if at < list.len() => {
                list.remove(at);
                Ok(node)
            }
            _ => Err(format!("it has no fact {at}")),
        }
    })
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct TreesPlugin;

impl EditorPlugin for TreesPlugin {
    fn name(&self) -> &str {
        "trees"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.set_extension(Game(OnceLock::new()));
        let load = |_: &std::path::Path, bytes: &[u8]| {
            let tree = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(TreeDoc { tree: read(tree)? }) as Box<dyn Document>)
        };
        editor.register_document(
            DocumentKind::new(KIND, SUFFIX, load)
                .with_panel(PANEL)
                .live(),
        )?;
        let node = json!({"type": "integer", "minimum": 0, "description": "the number of a node; the selected one when left out"});
        let args = |own: Value, required: &[&str]| {
            schema(
                json!({"path": {"type": "string"}, "node": node}),
                own,
                required,
            )
        };
        let kinds: Vec<&str> = KINDS.iter().map(|(name, _)| *name).collect();
        let about: Vec<String> = (KINDS.iter())
            .map(|(name, what)| format!("{name}: {what}"))
            .collect();
        let kind = json!({"type": "string", "enum": kinds, "description": about.join("; ")});
        let text = json!({"type": "string"});
        type Run = fn(&mut Editor, &Value) -> Result<Value, String>;
        let actions: [(&str, &str, Value, Run); 11] = [
            (
                "tree.new",
                "Writes a new behaviour tree. With `node`, the ID of a node of the scene with a BehaviourTree, that uses it.",
                schema(
                    json!({"path": text, "node": {"type": "string"}}),
                    json!({}),
                    &["path"],
                ),
                new_tree,
            ),
            (
                "tree.select",
                "Selects a node of the open behaviour tree.",
                args(json!({}), &["node"]),
                |editor, args| {
                    let count = Item::read(&doc_for(editor, args)?.tree).count();
                    let node = number(args, "node")?.ok_or("'node' is required")?;
                    if node >= count {
                        return Err(format!("there is no node {node}; the tree has {count}"));
                    }
                    select(editor, node)
                },
            ),
            (
                "tree.describe",
                "The nodes of a behaviour tree with their numbers, what is wrong with it, and the actions and facts of the game with their fields.",
                args(json!({}), &[]),
                describe,
            ),
            (
                "tree.add",
                "Puts a node into the selected one of a behaviour tree, or after it if nothing fits in there; undoable.",
                args(
                    json!({"kind": kind, "action": {"type": "string", "description": "the name of an action of the game, for a do node"}}),
                    &["kind"],
                ),
                add_node,
            ),
            (
                "tree.wrap",
                "Puts a new node around one of a behaviour tree; undoable.",
                args(json!({ "kind": kind }), &["kind"]),
                wrap,
            ),
            (
                "tree.unwrap",
                "Puts what is in a node of a behaviour tree in its place; undoable.",
                args(json!({}), &[]),
                |editor, args| edit(editor, args, |tree, node| tree.unwrap(node)),
            ),
            (
                "tree.remove",
                "Removes a node of a behaviour tree with all that is in it; undoable.",
                args(json!({}), &[]),
                |editor, args| edit(editor, args, |tree, node| Ok(tree.remove(node))),
            ),
            (
                "tree.move",
                "Moves a node of a behaviour tree into another one, before one that is in it or to the end; undoable.",
                args(
                    json!({"into": {"type": ["integer", "string"]}, "before": {"type": ["integer", "string", "null"]}}),
                    &["node", "into"],
                ),
                |editor, args| {
                    let into = number(args, "into")?.ok_or("'into' is required")?;
                    let before = number(args, "before")?;
                    edit(editor, args, |tree, node| tree.shift(node, into, before))
                },
            ),
            (
                "tree.set",
                "Changes a field of a node of a behaviour tree, such as `seconds`, `action`, `action.speed`, `if.0.below` or `score.1.curve`; null leaves it out. Undoable.",
                args(json!({"field": text, "value": {}}), &["field"]),
                set,
            ),
            (
                "tree.fact.add",
                "Adds a condition to a when node of a behaviour tree, or something that a choice is scored by; undoable.",
                args(json!({ "fact": text }), &[]),
                add_fact,
            ),
            (
                "tree.fact.remove",
                "Removes a condition of a when node, or something that a choice is scored by; undoable.",
                args(json!({"at": {"type": "integer", "minimum": 0}}), &["at"]),
                remove_fact,
            ),
        ];
        for (name, about, schema, run) in actions {
            let info = ActionInfo::new(name, about, schema, false);
            let info = if name == "tree.set" {
                info.with_trial()
            } else {
                info
            };
            editor.register_action(info, run)?;
        }
        editor.add_panel(Panel::new(PANEL, panel));
        editor.add_inspector(COMPONENT, |_, id, value| {
            match value["file"].as_str().unwrap_or_default() {
                "" => vec![PanelItem::ask(
                    "New behaviour tree…",
                    ActionRequest::new(
                        "tree.new",
                        json!({"path": format!("trees/{id}{SUFFIX}"), "node": id}),
                    ),
                )],
                file => vec![PanelItem::button(
                    "Edit tree",
                    ActionRequest::new("doc.open", json!({ "path": file })),
                )],
            }
        });
        Ok(())
    }
}

fn describe(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = doc_for(editor, args)?;
    let tree = Item::read(&doc.tree);
    let mut nodes = Vec::new();
    tree.each(0, &mut |item, depth| {
        nodes.push(json!({
            "node": item.id, "depth": depth, "kind": item.kind, "label": label(item),
        }));
    });
    let (actions, facts) = known(editor);
    let all = |names: Names| Value::Object(names.into_iter().collect::<Map<_, _>>());
    Ok(json!({
        "nodes": nodes,
        "problem": problem(editor, &doc.tree),
        "actions": all(actions),
        "facts": all(facts),
    }))
}

/// `value` as a word in a label.
fn short(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        // Without the `.0` of whole numbers.
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), |n| n.to_string()),
        Value::Array(all) => {
            let all: Vec<String> = all.iter().map(short).collect();
            format!("[{}]", all.join(", "))
        }
        value => value.to_string(),
    }
}

/// An action or a fact with its fields.
fn call_label(call: &Value) -> String {
    let mut out = call_name(call).to_owned();
    let fields = call_fields(call).into_iter().flatten();
    let fields: Vec<String> = fields
        .filter(|(_, v)| !v.is_null() && *v != "")
        .map(|(name, v)| format!("{name} {}", short(v)))
        .collect();
    if !fields.is_empty() {
        out += &format!(" ({})", fields.join(", "));
    }
    out
}

fn check_label(check: &Value) -> String {
    let mut out = call_label(&check["fact"]);
    for (key, sign) in [("above", ">"), ("below", "<")] {
        if !check[key].is_null() {
            out += &format!(" {sign} {}", short(&check[key]));
        }
    }
    if check["not"] == true {
        out.insert_str(0, "not ");
    }
    out
}

/// What a row of the panel says.
fn label(item: &Item) -> String {
    let field = |name: &str| item.fields.get(name).unwrap_or(&Value::Null);
    let list = |name: &str, label: fn(&Value) -> String, and: &str| {
        let all = field(name).as_array().into_iter().flatten();
        all.map(label).collect::<Vec<_>>().join(and)
    };
    match item.kind.as_str() {
        "do" => call_label(field("action")),
        "when" => format!("when {}", list("if", check_label, " and ")),
        "choice" => match list("score", |c| call_name(&c["fact"]).to_owned(), ", ") {
            none if none.is_empty() => "choice".into(),
            facts => format!("choice by {facts}"),
        },
        "wait" | "cooldown" | "time_limit" => {
            let kind = item.kind.replace('_', " ");
            format!("{kind} {} s", short(field("seconds")))
        }
        "repeat" if !field("times").is_null() => format!("repeat {} times", field("times")),
        "parallel" if !field("needs").is_null() => format!("parallel, needs {}", field("needs")),
        kind => kind.to_owned(),
    }
}

fn icon(kind: &str) -> &'static str {
    match kind {
        "do" => "play",
        "sequence" => "arrow-down",
        "selector" => "help",
        "when" => "filter",
        "utility" | "choice" => "list",
        "parallel" => "menu",
        "wait" | "cooldown" | "time_limit" => "clock",
        "repeat" => "refresh",
        _ => "circle",
    }
}

/// The node of the scene that the panel shows the tree of, and what it is doing
/// in the running game.
fn who<'a>(editor: &'a Editor, path: &str) -> Option<(&'a str, Option<Memory>)> {
    let scene = editor.live_scene().unwrap_or(editor.scene());
    let uses = |n: &&quasar_scene::Node| {
        let tree = n.components.get(COMPONENT);
        tree.is_some_and(|t| t["file"].as_str() == Some(path))
    };
    let chosen = editor.state().primary().and_then(|id| scene.node(id));
    let node = (chosen.filter(uses)).or_else(|| scene.nodes.iter().find(uses))?;
    let state = editor.live_scene().and(node.components.get(STATE));
    let memory = state.and_then(|s| serde_json::from_value(s.clone()).ok());
    Some((node.id.as_str(), memory))
}

fn act(action: &str, args: Value) -> ActionRequest {
    ActionRequest::new(action, args)
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let Some((path, doc)) = editor.active_as::<TreeDoc>() else {
        let new = json!({"path": "trees/new.tree.json", "node": null});
        return vec![
            PanelItem::heading("Behaviour trees"),
            PanelItem::text("Double-click a .tree.json in Assets to edit it here,"),
            PanelItem::text("or make one:"),
            PanelItem::ask("New behaviour tree…", act("tree.new", new)),
        ];
    };
    let dirty = editor.documents().is_dirty(path);
    let tree = Item::read(&doc.tree);
    let at = selected(editor, tree.count());
    let who = who(editor, path);
    let memory = who.as_ref().and_then(|(_, memory)| memory.as_ref());
    let mut items = vec![PanelItem::heading(format!(
        "{path}{}",
        if dirty { " *" } else { "" }
    ))];
    items.push(PanelItem::text(match &who {
        None => "Nothing in the scene uses it.".to_owned(),
        Some((id, Some(_))) => format!("What {id} is doing now:"),
        Some((id, None)) => format!("{id} uses it. Play shows what it does."),
    }));
    if let Some(problem) = problem(editor, &doc.tree) {
        items.push(PanelItem::text(format!("Problem: {problem}")));
    }
    items.push(PanelItem::Grid {
        min_width: 90.0,
        items: vec![
            PanelItem::button("Save", act("doc.save", json!({ "path": path }))),
            PanelItem::ask("Add…", act("tree.add", json!({"kind": "do", "action": ""}))),
            PanelItem::ask("Wrap in…", act("tree.wrap", json!({"kind": "when"}))),
            PanelItem::button("Unwrap", act("tree.unwrap", json!({}))),
            PanelItem::button("Remove", act("tree.remove", json!({}))),
        ],
    });
    let mut rows = Vec::new();
    tree.each(0, &mut |item, depth| {
        let status = memory.map(|m| m.status(item.id));
        let mut text = label(item);
        if item.kind == "choice"
            && let Some(score) = memory.and_then(|m| m.score(item.id))
        {
            text = format!("{score:.2}  {text}");
        }
        rows.push(PanelTreeRow {
            name: item.id.to_string(),
            label: text,
            icon: icon(&item.kind),
            depth,
            on: item.id == at,
            into: match inside(&item.kind) {
                Inside::Nothing => false,
                Inside::Many => true,
                Inside::One(_) => item.children.is_empty(),
            },
            tone: match status {
                None => RowTone::Usual,
                Some(Status::Idle) => RowTone::Dim,
                Some(Status::Running) => RowTone::Good,
                Some(Status::Done) => RowTone::Usual,
                Some(Status::Failed) => RowTone::Bad,
            },
        });
    });
    let shown = PanelItem::Tree(Box::new(PanelTree {
        rows,
        select: act("tree.select", json!({})),
        shift: act("tree.move", json!({})),
    }));
    let fields = tree
        .get(at)
        .map_or_else(Vec::new, |item| fields(editor, item));
    items.push(PanelItem::Grid {
        min_width: 300.0,
        items: vec![PanelItem::Column(vec![shown]), PanelItem::Column(fields)],
    });
    items
}

/// A choice from names; one that isn't there is shown as it is.
fn choice(names: impl Iterator<Item = String>, now: &str) -> PropertyValue {
    let mut options: Vec<String> = names.collect();
    let selected = options.iter().position(|n| n == now).unwrap_or_else(|| {
        options.insert(0, now.to_owned());
        0
    });
    PropertyValue::Choice { options, selected }
}

/// `time_limit` as "Time limit".
fn title(name: &str) -> String {
    let mut letters = name.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect::<String>().replace('_', " ")
}

/// What the selected node can be changed by.
fn fields(editor: &Editor, item: &Item) -> Vec<PanelItem> {
    let (actions, facts) = known(editor);
    let about = KINDS.iter().find(|(name, _)| *name == item.kind);
    let about = about.map_or("scored by facts, each from 0 to 1", |(_, about)| *about);
    let mut out = vec![
        PanelItem::heading(title(&item.kind)),
        PanelItem::text(about),
    ];
    let get = |name: &str| item.fields.get(name).unwrap_or(&Value::Null);
    let set = |field: &str| act("tree.set", json!({"node": item.id, "field": field}));
    let field = |label: &str, value: PropertyValue, path: &str| {
        PanelItem::field(label, value, set(path), "value")
    };
    let number = |value: &Value, usual: f64| PropertyValue::Number {
        value: value.as_f64().unwrap_or(usual),
        speed: 0.05,
        integer: false,
    };
    // One that can be left out.
    let maybe = |value: &Value| {
        PropertyValue::Text(match value {
            Value::Null => String::new(),
            value => value.to_string(),
        })
    };
    let on = |value: &Value, usual: bool| PropertyValue::Bool(value.as_bool().unwrap_or(usual));
    let names = |all: &Names| all.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    // An action or fact, and its own fields.
    let call = |label: &str, value: &Value, all: &Names, path: &str| {
        let name = call_name(value);
        let mut out = vec![field(label, choice(names(all).into_iter(), name), path)];
        let usual = all.iter().find(|(n, _)| n == name);
        let usual = usual.and_then(|(_, f)| f.as_object());
        for (key, usual) in usual.into_iter().flatten() {
            let value = call_fields(value).and_then(|f| f.get(key)).unwrap_or(usual);
            let value = match value {
                Value::Bool(b) => PropertyValue::Bool(*b),
                Value::Number(n) => PropertyValue::Number {
                    value: n.as_f64().unwrap_or(0.0),
                    speed: 0.05,
                    integer: false,
                },
                Value::String(text) => PropertyValue::Text(text.clone()),
                Value::Array(all) if !all.is_empty() && all.iter().all(Value::is_number) => {
                    PropertyValue::Numbers {
                        values: all.iter().filter_map(Value::as_f64).collect(),
                        speed: 0.05,
                        color: false,
                    }
                }
                other => PropertyValue::ReadOnly(other.to_string()),
            };
            out.push(field(&title(key), value, &format!("{path}.{key}")));
        }
        out
    };
    match item.kind.as_str() {
        "do" => out.extend(call("Action", get("action"), &actions, "action")),
        "wait" | "cooldown" | "time_limit" => {
            out.push(field("Seconds", number(get("seconds"), 0.0), "seconds"));
        }
        "repeat" => out.push(field("Times", maybe(get("times")), "times")),
        "parallel" => out.push(field("Needs", maybe(get("needs")), "needs")),
        "when" => {
            out.push(field("Keep checking", on(get("keep"), true), "keep"));
            out.push(field("Interrupts", on(get("interrupt"), true), "interrupt"));
        }
        "utility" => {
            let pick = get("pick")["kind"].as_str().unwrap_or("best");
            let kinds = ["best", "weighted"].map(str::to_owned).into_iter();
            out.push(field("Pick", choice(kinds, pick), "pick"));
            if pick == "weighted" {
                let among = PropertyValue::Number {
                    value: get("pick")["among"].as_f64().unwrap_or(1.0),
                    speed: 0.1,
                    integer: true,
                };
                out.push(field("Among the best", among, "pick.among"));
            }
            out.push(field("Sticks", number(get("sticks"), 0.1), "sticks"));
        }
        "choice" => {
            let how = get("combine").as_str().unwrap_or("product");
            let all = ["product", "average", "least"].map(str::to_owned);
            out.push(field("Combine", choice(all.into_iter(), how), "combine"));
            out.push(field("Weight", number(get("weight"), 1.0), "weight"));
        }
        _ => {}
    }
    let Ok(key) = facts_key(&item.kind) else {
        return out;
    };
    for (i, one) in get(key).as_array().into_iter().flatten().enumerate() {
        let at = |name: &str| format!("{key}.{i}.{name}");
        out.extend(call("Fact", &one["fact"], &facts, &at("fact")));
        if key == "if" {
            out.push(field("Above", maybe(&one["above"]), &at("above")));
            out.push(field("Below", maybe(&one["below"]), &at("below")));
            out.push(field("Not", on(&one["not"], false), &at("not")));
        } else {
            out.push(field("Bad at", number(&one["from"], 0.0), &at("from")));
            out.push(field("Good at", number(&one["to"], 1.0), &at("to")));
            let curve = &one["curve"];
            let kind = curve["kind"].as_str().unwrap_or("linear");
            let kinds = CURVES.map(str::to_owned).into_iter();
            out.push(field("Curve", choice(kinds, kind), &at("curve")));
            for name in ["exponent", "middle", "steepness", "at"] {
                if !curve[name].is_null() {
                    let path = at(&format!("curve.{name}"));
                    out.push(field(&title(name), number(&curve[name], 0.0), &path));
                }
            }
            out.push(field("Weight", number(&one["weight"], 1.0), &at("weight")));
        }
        let remove = json!({"node": item.id, "at": i});
        out.push(PanelItem::button("- Fact", act("tree.fact.remove", remove)));
    }
    let add = json!({ "node": item.id });
    out.push(PanelItem::button("+ Fact", act("tree.fact.add", add)));
    out
}
