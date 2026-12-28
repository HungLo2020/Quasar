//! Material graphs (`.shader.json`, feature `gui`): shaders for materials put
//! together from blocks. A material uses one like a `.wgsl`.
//!
//! Actions are for the open graph unless `path` is given. A link is a name such
//! as `noise`, `cells.distance`, `in.uv`, `material.color`, `parameters.speed`
//! or `noise.x`. `surface`, `shape` and `outputs` are the blocks that things
//! come out of. Undoable:
//!
//! - `graph.add {kind?, graph?, name?, from?}` adds a node: one of the kinds, or
//!   another graph that has outputs. `from` is linked to its first input
//! - `graph.set {node, input, value}`: a number, a list of them, a link, or null
//!   for what it usually is
//! - `graph.link {from, node, input}` is the same for a link, of which it takes
//!   as many numbers as fit
//! - `graph.rename {node, to}`, also for `parameters.speed`
//! - `graph.remove {nodes?}`, `graph.duplicate {nodes?}`, `graph.move {nodes?,
//!   by}`, `graph.tidy`
//! - `graph.setting {of?, name, value?, kind?}`: a parameter of the shader, or
//!   an input of a graph that is a node in others; null removes it
//! - `graph.reach {value}`
//!
//! Not undoable: `graph.new {path, like?, node?}`, `graph.select {nodes?, add?}`,
//! `graph.view {at?, zoom?, all?, place?, show?}`, `graph.describe`, and `graph.wgsl
//! {to?}`, which gives the shader or writes it into a file.
use super::shaders;
use super::{doc_path, schema};
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel};
use crate::{ActionInfo, Editor};
use quasar_shader_graph::{GraphReport, Input, KINDS, Node, NodeKind, Setting, ShaderGraph, Usual};
use serde_json::{Value, json};
use std::any::Any;

mod draft;
mod panel;

pub use quasar_shader_graph::SUFFIX;

pub const KIND: &str = "graph";
/// The panel's title.
pub const PANEL: &str = "Graph";
/// The state key of what is selected and shown.
const STATE: &str = "graph";

/// Graphs to start from: a name and the file.
pub const EXAMPLES: &[(&str, &str)] = &[
    ("plain", include_str!("graphs/plain.shader.json")),
    ("lava", include_str!("graphs/lava.shader.json")),
    ("rust", include_str!("graphs/rust.shader.json")),
    ("flag", include_str!("graphs/flag.shader.json")),
    ("node", include_str!("graphs/node.shader.json")),
];

/// What a new parameter can be.
const SETTINGS: &[&str] = &[
    "number", "color", "vector2", "vector3", "vector4", "picture",
];

/// An open graph.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphDoc {
    pub graph: ShaderGraph,
}

impl Document for GraphDoc {
    /// `{"graph": <the whole file>}`.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let graph = op.get("graph").ok_or("a graph op has 'graph'")?;
        let graph: ShaderGraph =
            serde_json::from_value(graph.clone()).map_err(|e| e.to_string())?;
        if graph == self.graph {
            return Ok(Value::Null);
        }
        let old = std::mem::replace(&mut self.graph, graph);
        Ok(json!({ "graph": old }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.graph.text().into_bytes())
    }

    fn summary(&self) -> Value {
        json!({ "graph": shown(&self.graph) })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn doc_for<'a>(editor: &'a Editor, args: &Value) -> Result<&'a GraphDoc, String> {
    let hint = "open a material graph first (doc.open a .shader.json)";
    super::doc_for(editor, args, hint)
}

/// A graph as it is in its file, where 0.1 is 0.1.
fn shown(graph: &ShaderGraph) -> Value {
    serde_json::from_str(&graph.text()).unwrap_or_default()
}

/// What is wrong with a graph, and what its nodes give.
fn check(editor: &Editor, graph: &ShaderGraph) -> GraphReport {
    let mut report = graph.check(&mut |path| read(editor, path));
    if !report.problems.is_empty() || !graph.outputs.is_empty() && graph.surface.is_empty() {
        return report;
    }
    // What only the shader's own check finds, such as a division by 0.
    if let Ok(shader) = graph.compile(&mut |path| read(editor, path))
        && let Err(e) = quasar_render_3d::MaterialShader::new(&shader.wgsl)
    {
        let block = e.line.and_then(|line| shader.block_of(line));
        report.problems.push(quasar_shader_graph::GraphProblem {
            block: block.map(str::to_owned),
            input: None,
            message: e.message,
        });
    }
    report
}

fn read(editor: &Editor, path: &str) -> Result<String, String> {
    let text = editor.assets().read_text(path);
    text.map_err(|e| e.message().to_owned())
}

/// The selected nodes that there still are.
fn selected(editor: &Editor, graph: &ShaderGraph) -> Vec<String> {
    let all = editor.tool_settings(STATE)["nodes"].as_array();
    let all = all.into_iter().flatten().filter_map(Value::as_str);
    let is = |name: &&str| graph.nodes.contains_key(*name) || draft::ENDS.contains(name);
    all.filter(is).map(str::to_owned).collect()
}

fn select(editor: &mut Editor, nodes: &[String]) -> Result<Value, String> {
    editor.set_tool_settings(STATE, json!({ "nodes": nodes }))
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args[key].as_str().filter(|t| !t.is_empty())
}

fn needed<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    text(args, key).ok_or_else(|| format!("'{key}' is required"))
}

/// Two numbers.
fn pair(value: &Value) -> Option<[f32; 2]> {
    let [x, y] = value.as_array()?.as_slice() else {
        return None;
    };
    Some([x.as_f64()? as f32, y.as_f64()? as f32])
}

/// The nodes that an action is about: those named, or the selected ones.
fn chosen(editor: &Editor, graph: &ShaderGraph, args: &Value) -> Result<Vec<String>, String> {
    let nodes = match args["nodes"].as_array() {
        Some(all) => {
            let all = all.iter().filter_map(Value::as_str);
            all.map(str::to_owned).collect()
        }
        None => selected(editor, graph),
    };
    if let Some(none) = nodes.iter().find(|n| !graph.nodes.contains_key(*n)) {
        return Err(match draft::ENDS.contains(&none.as_str()) {
            true => format!("the block '{none}' stays"),
            false => format!("no node '{none}'"),
        });
    }
    match nodes.is_empty() {
        true => Err("select a block first".into()),
        false => Ok(nodes),
    }
}

/// Changes the graph as one step to undo.
fn edit<T>(
    editor: &mut Editor,
    args: &Value,
    change: impl FnOnce(&Editor, &mut ShaderGraph) -> Result<T, String>,
) -> Result<T, String> {
    let mut graph = doc_for(editor, args)?.graph.clone();
    let done = change(editor, &mut graph)?;
    editor.edit_document(doc_path(args), &json!({ "graph": graph }))?;
    Ok(done)
}

fn new_graph(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    shaders::new_file(editor, args, EXAMPLES, SUFFIX)
}

fn add_node(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let place = pair(&editor.tool_settings(STATE)["place"]);
    let name = edit(editor, args, |editor, graph| {
        let mut node = match text(args, "graph") {
            Some(path) => Node::new(crate::docs::clean_path(path)?),
            None => Node::new(needed(args, "kind")?),
        };
        let first = match (node.graph(), NodeKind::of(&node.kind)) {
            (Some(path), _) => {
                let inner = ShaderGraph::parse(&read(editor, path)?)?;
                if inner.outputs.is_empty() {
                    return Err(format!("{path} has no outputs, so it can't be a node"));
                }
                inner.inputs.keys().next().cloned()
            }
            (None, Some(kind)) => kind.inputs.first().map(|p| p.name.to_owned()),
            (None, None) => {
                let kinds: Vec<_> = KINDS.iter().map(|k| k.name).collect();
                let kinds = kinds.join(", ");
                return Err(format!("no kind '{}': there are {kinds}", node.kind));
            }
        };
        draft::settle(graph);
        let file = node.kind.rsplit('/').next().unwrap_or_default();
        let base = text(args, "name").unwrap_or(file.trim_end_matches(SUFFIX));
        let name = draft::free_name(graph, base);
        // Beside the last one, or where a double-click was.
        let beside = selected(editor, graph).last().and_then(|n| {
            let at = graph.nodes.get(n)?.at?;
            Some([at[0] + 30.0, at[1] + 90.0])
        });
        let at = pair(&args["at"]).or(place).or(beside).unwrap_or_default();
        // Not on top of another one.
        let mut at = at.map(f32::round);
        while graph.nodes.values().any(|n| n.at == Some(at)) {
            at = [at[0] + 20.0, at[1] + 20.0];
        }
        node.at = Some(at);
        graph.nodes.insert(name.clone(), node);
        if let (Some(from), Some(input)) = (text(args, "from"), first) {
            link(editor, graph, from, &name, &input)?;
        }
        Ok(name)
    })?;
    select(editor, std::slice::from_ref(&name))?;
    editor.set_tool_settings(STATE, json!({ "place": null }))?;
    Ok(json!({ "node": name }))
}

/// How many numbers `from` gives, if that is known.
fn gives(editor: &Editor, graph: &ShaderGraph, from: &str) -> Option<u8> {
    let named = |all: &[quasar_shader_graph::Source], name: &str| {
        all.iter().find(|s| s.name == name).map(|s| s.width)
    };
    let setting = |setting: &Setting| match setting {
        Setting::Picture(_) => None,
        numbers => Some(panel::setting_input(numbers).1),
    };
    let (block, part) = from.split_once('.').unwrap_or((from, ""));
    use quasar_shader_graph::WhereLinked::{Shape, Surface};
    match block {
        "in" => named(Surface.given(), part).or_else(|| named(Shape.given(), part)),
        "material" => Surface.ports().find(|p| p.name == part).map(|p| p.width),
        "parameters" => setting(graph.parameters.get(part)?),
        "inputs" => setting(graph.inputs.get(part)?),
        node => {
            let report = check(editor, graph);
            let all = report.gives.get(node)?;
            all.iter().find(|(name, _)| name == part).map(|(_, w)| *w)
        }
    }
}

/// Links `from` to an input. It takes a part if there are more numbers than
/// fit.
fn link(
    editor: &Editor,
    graph: &mut ShaderGraph,
    from: &str,
    node: &str,
    input: &str,
) -> Result<(), String> {
    let mut from = from.to_owned();
    if let (Some(has), Some(needs)) = (
        gives(editor, graph, &from),
        draft::width_of(graph, node, input),
    ) && has > needs
    {
        from = format!("{from}.{}", &"xyz"[..usize::from(needs)]);
    }
    set(graph, node, input, Some(Input::Link(from)))
}

/// Whether what `node` gives goes into `from` in some way.
fn goes_into(graph: &ShaderGraph, node: &str, from: &str, depth: usize) -> bool {
    if from == node {
        return true;
    }
    let inputs = graph.nodes.get(from).map(|n| n.inputs.values());
    let mut blocks = inputs.into_iter().flatten().filter_map(Input::block);
    depth < graph.nodes.len() && blocks.any(|b| goes_into(graph, node, b, depth + 1))
}

fn set(
    graph: &mut ShaderGraph,
    node: &str,
    input: &str,
    value: Option<Input>,
) -> Result<(), String> {
    if let Some(from) = value.as_ref().and_then(Input::block)
        && goes_into(graph, node, from, 0)
    {
        return Err(format!(
            "{from} is made of {node}: it would go around in a circle"
        ));
    }
    let inputs = draft::inputs_of(graph, node)?;
    match value {
        Some(value) => inputs.insert(input.to_owned(), value),
        None => inputs.remove(input),
    };
    Ok(())
}

/// The value of an argument: `"0.5"` is a number too, as people type it.
fn input_of(value: &Value) -> Result<Option<Input>, String> {
    let value = match value.as_str().map(str::trim) {
        Some("") => return Ok(None),
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(number @ (Value::Number(_) | Value::Array(_))) => number,
            _ => json!(text),
        },
        None => value.clone(),
    };
    if value.is_null() {
        return Ok(None);
    }
    let read = serde_json::from_value(value).map(Some);
    read.map_err(|_| "a value is a number, a list of numbers or the name of what to link".into())
}

fn set_input(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let (node, input) = (needed(args, "node")?, needed(args, "input")?);
    let value = &args["value"];
    edit(editor, args, |editor, graph| {
        if value.as_str() == Some(panel::OWN_VALUE) {
            let number = draft::usual_number(graph, node, input);
            return set(graph, node, input, Some(number));
        }
        match input_of(value)? {
            Some(Input::Link(from)) => link(editor, graph, &from, node, input),
            value => set(graph, node, input, value),
        }
    })?;
    Ok(Value::Null)
}

fn setting(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let name = needed(args, "name")?;
    let of = text(args, "of").unwrap_or("parameters");
    let setting = match (&args["value"], text(args, "kind")) {
        (Value::Null, None) => None,
        (Value::Null, Some(kind)) => Some(match kind {
            "number" => Setting::Number(1.0),
            "color" | "vector3" => Setting::Numbers(vec![1.0; 3]),
            "vector2" => Setting::Numbers(vec![1.0; 2]),
            "vector4" => Setting::Numbers(vec![1.0; 4]),
            "picture" => Setting::PICTURE,
            _ => {
                return Err(format!(
                    "no kind '{kind}': there are {}",
                    SETTINGS.join(", ")
                ));
            }
        }),
        (value, _) => Some(match input_of(value)? {
            Some(Input::Number(v)) => draft::setting(vec![v]),
            Some(Input::Numbers(all)) if (1..=4).contains(&all.len()) => draft::setting(all),
            Some(Input::Link(text)) if text == "picture" => Setting::PICTURE,
            _ => return Err("a setting is a number, 2 to 4 numbers, or \"picture\"".into()),
        }),
    };
    edit(editor, args, |_, graph| {
        if let Some(setting) = setting {
            let all = match of {
                "parameters" => &mut graph.parameters,
                "inputs" => &mut graph.inputs,
                _ => return Err("'of' is parameters or inputs".into()),
            };
            all.insert(name.to_owned(), setting);
            return Ok(());
        }
        let all = match of {
            "inputs" => &mut graph.inputs,
            _ => &mut graph.parameters,
        };
        if all.remove(name).is_none() {
            return Err(format!("no '{name}' in {of}"));
        }
        draft::unlink(graph, &format!("{of}.{name}"));
        Ok(())
    })?;
    Ok(Value::Null)
}

fn remove(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let nodes = edit(editor, args, |editor, graph| {
        let nodes = chosen(editor, graph, args)?;
        draft::settle(graph);
        for node in &nodes {
            graph.nodes.remove(node);
            draft::unlink(graph, node);
        }
        Ok(nodes)
    })?;
    select(editor, &[])?;
    Ok(json!({ "removed": nodes }))
}

fn select_nodes(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let graph = &doc_for(editor, args)?.graph;
    let named = args["nodes"].as_array().into_iter().flatten();
    let named: Vec<String> = (named.filter_map(Value::as_str))
        .map(str::to_owned)
        .collect();
    let is = |n: &String| graph.nodes.contains_key(n) || draft::ENDS.contains(&n.as_str());
    if let Some(none) = named.iter().find(|n| !is(n)) {
        return Err(format!("no node '{none}'"));
    }
    let mut nodes = match args["add"].as_bool() {
        Some(true) => selected(editor, graph),
        _ => Vec::new(),
    };
    for name in named {
        // Another click takes it out again.
        match nodes.iter().position(|n| *n == name) {
            Some(at) => drop(nodes.remove(at)),
            None => nodes.push(name),
        }
    }
    select(editor, &nodes)
}

fn view(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = doc_path(args).or(editor.active_as::<GraphDoc>().map(|(path, _)| path));
    let mut new = json!({ "path": path });
    if args["all"].as_bool() == Some(true) {
        new = json!({"at": null, "zoom": null});
    }
    for key in ["at", "place"] {
        if !args[key].is_null() {
            let at = pair(&args[key]).ok_or_else(|| format!("'{key}' is two numbers"))?;
            new[key] = json!(at);
        }
    }
    if let Some(zoom) = args["zoom"].as_f64() {
        new["zoom"] = json!(zoom.clamp(0.4, 2.0));
    }
    if let Some(show) = args["show"].as_bool() {
        new["show"] = json!(show);
    }
    editor.set_tool_settings(STATE, new)
}

fn describe(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let graph = &doc_for(editor, args)?.graph;
    let report = check(editor, graph);
    let gives = report.gives.iter().map(|(name, all)| {
        let all = all.iter().map(|(part, width)| {
            let part = if part.is_empty() { "value" } else { part };
            (part.to_owned(), json!(width))
        });
        (name.clone(), all.collect::<Value>())
    });
    let kinds = KINDS.iter().map(|kind| {
        let inputs = kind.inputs.iter().map(|port| {
            let usual = match port.usual {
                Usual::Number(v) => super::fields::tidy(&json!(v)),
                Usual::Link(link) => json!(link),
                Usual::Needed => Value::Null,
            };
            (port.name.to_owned(), usual)
        });
        let about = json!({"about": kind.about, "inputs": inputs.collect::<Value>()});
        (kind.name.to_owned(), about)
    });
    Ok(json!({
        "graph": shown(graph),
        "problems": report.problems.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "numbers": gives.collect::<Value>(),
        "kinds": kinds.collect::<Value>(),
    }))
}

fn wgsl(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let graph = doc_for(editor, args)?.graph.clone();
    let shader = graph.compile(&mut |path| read(editor, path));
    let shader = shader.map_err(|all| {
        let all: Vec<_> = all.iter().map(ToString::to_string).collect();
        all.join("; ")
    })?;
    let Some(to) = text(args, "to") else {
        return Ok(json!({ "wgsl": shader.wgsl }));
    };
    let mut to = crate::docs::clean_path(to)?;
    if !to.ends_with(shaders::SUFFIX) {
        to += shaders::SUFFIX;
    }
    let file = editor.assets_root().join(&to);
    if file.exists() {
        return Err(format!("{to} is there already"));
    }
    crate::docs::save(&file, shader.wgsl.as_bytes())?;
    Ok(json!({ "path": to }))
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct GraphsPlugin;

type Run = fn(&mut Editor, &Value) -> Result<Value, String>;

impl EditorPlugin for GraphsPlugin {
    fn name(&self) -> &str {
        "graphs"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let load = |_: &std::path::Path, bytes: &[u8]| {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            let graph = ShaderGraph::parse(text)?;
            Ok(Box::new(GraphDoc { graph }) as Box<dyn Document>)
        };
        let kind = DocumentKind::new(KIND, SUFFIX, load);
        editor.register_document(kind.with_panel(PANEL).live())?;
        let args = |own: Value, required: &[&str]| {
            schema(json!({"path": {"type": "string"}}), own, required)
        };
        let string = || json!({"type": "string"});
        let nodes = || json!({"type": "array", "items": string(), "description": "the selected ones if it is left out"});
        let place =
            || json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
        let examples: Vec<_> = EXAMPLES.iter().map(|(name, _)| *name).collect();
        let kinds: Vec<_> = KINDS.iter().map(|k| k.name).collect();
        let actions: [(&str, &str, Value, Run); 14] = [
            (
                "graph.new",
                "Writes a new material graph (.shader.json): a shader made of blocks. With `node`, the material of that node uses it.",
                args(
                    json!({"like": {"type": "string", "enum": examples, "title": "Start from", "description": "an example to start with; `node` is a block for other graphs"}, "node": string()}),
                    &["path"],
                ),
                new_graph,
            ),
            (
                "graph.add",
                "Adds a block to a material graph; undoable. `graph.describe` says what each kind does.",
                args(
                    json!({
                        "kind": {"type": "string", "enum": kinds},
                        "graph": {"type": "string", "description": "instead of a kind: another graph that has outputs"},
                        "name": string(),
                        "from": {"type": "string", "description": "what to link to its first input"},
                        "at": place(),
                    }),
                    &[],
                ),
                add_node,
            ),
            (
                "graph.set",
                "Sets an input of a block (or of surface, shape, outputs) of a material graph: a number, a list of numbers, a link such as `noise`, `in.uv`, `parameters.speed` or `noise.x`, or null for what it usually is. Undoable.",
                args(
                    json!({"node": string(), "input": string(), "value": {}}),
                    &["node", "input"],
                ),
                set_input,
            ),
            (
                "graph.link",
                "Links one block of a material graph to an input of another. Takes as many numbers of it as fit; undoable.",
                args(
                    json!({"from": string(), "node": string(), "input": string()}),
                    &["from", "node", "input"],
                ),
                |editor, args| {
                    let (node, input) = (needed(args, "node")?, needed(args, "input")?);
                    let from = needed(args, "from")?;
                    edit(editor, args, |editor, graph| {
                        // From another input: it lets go there.
                        if let Some((node, input)) =
                            text(args, "off").and_then(|o| o.split_once('.'))
                        {
                            set(graph, node, input, None)?;
                        }
                        link(editor, graph, from, node, input)
                    })?;
                    Ok(Value::Null)
                },
            ),
            (
                "graph.rename",
                "Renames a block of a material graph, or a setting such as `parameters.speed`, with everything linked to it; undoable.",
                args(json!({"node": string(), "to": string()}), &["node", "to"]),
                |editor, args| {
                    let (node, to) = (needed(args, "node")?, needed(args, "to")?);
                    if node == to {
                        return Ok(Value::Null);
                    }
                    edit(editor, args, |_, graph| draft::rename(graph, node, to))?;
                    if !node.contains('.') {
                        select(editor, &[to.to_owned()])?;
                    }
                    Ok(Value::Null)
                },
            ),
            (
                "graph.remove",
                "Removes blocks of a material graph; undoable.",
                args(json!({"nodes": nodes()}), &[]),
                remove,
            ),
            (
                "graph.duplicate",
                "Copies blocks of a material graph; undoable.",
                args(json!({"nodes": nodes()}), &[]),
                |editor, args| {
                    let new = edit(editor, args, |editor, graph| {
                        let nodes = chosen(editor, graph, args)?;
                        Ok(draft::duplicate(graph, &nodes))
                    })?;
                    select(editor, &new)?;
                    Ok(json!({ "nodes": new }))
                },
            ),
            (
                "graph.move",
                "Moves blocks of a material graph by so much in its panel; undoable.",
                args(json!({"nodes": nodes(), "by": place()}), &["by"]),
                |editor, args| {
                    let by = pair(&args["by"]).ok_or("'by' is two numbers")?;
                    edit(editor, args, |editor, graph| {
                        let nodes = chosen(editor, graph, args)?;
                        draft::settle(graph);
                        for node in nodes {
                            let at = graph.nodes.get_mut(&node).and_then(|n| n.at.as_mut());
                            at.into_iter().for_each(|at| {
                                *at = [(at[0] + by[0]).round(), (at[1] + by[1]).round()];
                            });
                        }
                        Ok(())
                    })?;
                    Ok(Value::Null)
                },
            ),
            (
                "graph.tidy",
                "Puts the blocks of a material graph into columns; undoable.",
                args(json!({}), &[]),
                |editor, args| {
                    edit(editor, args, |_, graph| {
                        draft::tidy(graph);
                        Ok(())
                    })?;
                    Ok(Value::Null)
                },
            ),
            (
                "graph.setting",
                "Adds or changes a parameter of a material graph (or, with `of` inputs, what it is given as a block in others): a number, 2 to 4 numbers or \"picture\". Without `value` it is a new one of a `kind`, and without both it is removed. Undoable.",
                args(
                    json!({
                        "name": string(),
                        "kind": {"type": "string", "enum": SETTINGS},
                        "of": {"type": "string", "enum": ["parameters", "inputs"]},
                        "value": {},
                    }),
                    &["name"],
                ),
                setting,
            ),
            (
                "graph.reach",
                "How far a material graph moves a vertex at most, in units of the mesh; undoable.",
                args(
                    json!({"value": {"type": "number", "minimum": 0}}),
                    &["value"],
                ),
                |editor, args| {
                    let reach = args["value"].as_f64().ok_or("'value' is a number")?;
                    edit(editor, args, |_, graph| {
                        graph.reach = reach.max(0.0) as f32;
                        Ok(())
                    })?;
                    Ok(Value::Null)
                },
            ),
            (
                "graph.select",
                "Selects blocks of a material graph; with `add`, besides those that are.",
                args(json!({"nodes": nodes(), "add": {"type": "boolean"}}), &[]),
                select_nodes,
            ),
            (
                "graph.describe",
                "A material graph with its mistakes, how many numbers each block gives, and every kind of block with its inputs.",
                args(json!({}), &[]),
                describe,
            ),
            (
                "graph.wgsl",
                "The WGSL that a material graph becomes; with `to`, written into a new .wgsl to go on by hand.",
                args(json!({"to": string()}), &[]),
                wgsl,
            ),
        ];
        for (name, about, mut schema, run) in actions {
            if name == "graph.link" {
                schema["properties"]["off"] = json!({"type": "string", "description": "`node.input` that it was linked to and lets go of"});
            }
            let info = ActionInfo::new(name, about, schema, false);
            let info = match matches!(name, "graph.move" | "graph.set" | "graph.setting") {
                true => info.with_trial(),
                false => info,
            };
            editor.register_action(info, run)?;
        }
        editor.register_action(
            ActionInfo::new(
                "graph.view",
                "What the panel of a material graph shows: the place in its upper left corner, the zoom, where the next block goes, and whether the ball shows the selected block. With `all`, all blocks.",
                args(
                    json!({"at": place(), "place": place(), "zoom": {"type": "number"}, "show": {"type": "boolean"}, "all": {"type": "boolean"}}),
                    &[],
                ),
                false,
            ),
            view,
        )?;
        editor.add_panel(Panel::new(PANEL, panel::build));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_are_fine_and_written_as_an_editor_writes_them() {
        let none = &mut |path: &str| Err(format!("no {path}"));
        for (name, text) in EXAMPLES {
            let graph = ShaderGraph::parse(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(graph.check(none).problems, [], "{name}");
            assert_eq!(graph.text(), *text, "{name}");
            if graph.outputs.is_empty() {
                let wgsl = graph.compile(none).unwrap().wgsl;
                let shader = quasar_render_3d::MaterialShader::new(&wgsl);
                shader.unwrap_or_else(|e| panic!("{name}: {e}"));
            }
        }
    }

    #[test]
    fn values_are_read_as_people_type_them() {
        assert_eq!(input_of(&json!("0.5")), Ok(Some(0.5.into())));
        assert_eq!(input_of(&json!("[1, 2]")), Ok(Some([1.0, 2.0].into())));
        assert_eq!(input_of(&json!(" in.uv ")), Ok(Some("in.uv".into())));
        assert_eq!(input_of(&json!("")), Ok(None));
        assert!(input_of(&json!(true)).is_err());
    }
}
