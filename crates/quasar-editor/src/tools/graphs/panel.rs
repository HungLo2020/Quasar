//! The panel of a material graph.
use super::draft::{self, LINE, block_height};
use super::{GraphDoc, KIND, SETTINGS, STATE, SUFFIX, check, pair, selected};
use crate::plugin::{BlockPort, BlockWire, Blocks, PanelBlock, PanelItem};
use crate::view::Rgba;
use crate::{ActionRequest, Editor};
use quasar_shader_graph::{
    GraphReport, Input, Node, NodeKind, Setting, ShaderGraph, Usual, WhereLinked, Width,
};
use quasar_ui::property::PropertyValue;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What an input is called that has a number of its own.
pub const OWN_VALUE: &str = "a value";
const LOOK: [f32; 2] = [280.0, 190.0];
const MOST_PROBLEMS: usize = 4;

fn act(action: &str, args: Value) -> ActionRequest {
    ActionRequest::new(action, args)
}

/// The color of so many numbers. 0 is a picture, and `None` any.
fn color_of(width: Option<u8>) -> Rgba {
    match width {
        None => [170, 175, 185, 255],
        Some(0) => [225, 140, 80, 255],
        Some(1) => [130, 190, 235, 255],
        Some(2) => [125, 205, 120, 255],
        Some(3) => [230, 200, 90, 255],
        Some(_) => [220, 130, 200, 255],
    }
}

fn group_color(group: &str) -> Rgba {
    match group {
        "Numbers" => [58, 84, 118, 255],
        "Vectors" => [55, 98, 82, 255],
        "Patterns" => [104, 70, 116, 255],
        "Surface" => [122, 84, 48, 255],
        _ => [70, 76, 88, 255],
    }
}

/// `smooth_step` as "Smooth step".
fn title(name: &str) -> String {
    let text = name.replace('_', " ");
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters.clone()).collect()
}

/// A number with few digits.
fn short(v: f32) -> String {
    let v = (v * 1000.0).round() / 1000.0;
    v.to_string()
}

/// What an input is, as a few letters.
fn note(input: &Input) -> String {
    match input {
        Input::Number(v) => short(*v),
        Input::Numbers(all) => {
            let all: Vec<_> = all.iter().copied().map(short).collect();
            all.join(" ")
        }
        Input::Link(link) => match link.split_once('.') {
            Some(("in" | "material" | "parameters" | "inputs", name)) => name.to_owned(),
            Some((_, part)) if part.len() < 4 => format!(".{part}"),
            _ => String::new(),
        },
    }
}

struct Drawn<'a> {
    graph: &'a ShaderGraph,
    report: &'a GraphReport,
    on: &'a [String],
}

impl Drawn<'_> {
    fn is_wrong(&self, name: &str) -> bool {
        let mut all = self.report.problems.iter();
        all.any(|p| p.block.as_deref() == Some(name))
    }

    fn port(&self, name: &str, width: Option<u8>, input: Option<&Input>) -> BlockPort {
        BlockPort {
            name: name.to_owned(),
            label: name.replace('_', " "),
            note: input.map(note).unwrap_or_default(),
            color: color_of(width),
        }
    }

    fn node(
        &self,
        name: &str,
        node: &Node,
        at: [f32; 2],
        inner: Option<&ShaderGraph>,
    ) -> PanelBlock {
        let kind = NodeKind::of(&node.kind);
        let inputs: Vec<BlockPort> = match kind {
            Some(kind) => {
                let ports = kind.inputs.iter();
                ports
                    .map(|port| {
                        let usual = match port.usual {
                            Usual::Number(v) => Some(Input::Number(v)),
                            Usual::Link(link) => Some(link.into()),
                            Usual::Needed => None,
                        };
                        let width = match port.width {
                            Width::Is(n) => Some(n),
                            Width::Place => Some(3),
                            Width::Picture => Some(0),
                            Width::Any => None,
                        };
                        let input = node.inputs.get(port.name).or(usual.as_ref());
                        self.port(port.name, width, input)
                    })
                    .collect()
            }
            None => {
                let settings = inner.into_iter().flat_map(|g| &g.inputs);
                settings
                    .map(|(name, setting)| {
                        let (usual, width) = setting_input(setting);
                        let input = node.inputs.get(name).or(usual.as_ref());
                        self.port(name, Some(width), input)
                    })
                    .collect()
            }
        };
        let gives = self.report.gives.get(name).map_or(&[][..], |all| all);
        let has_parts = gives.iter().any(|(part, _)| !part.is_empty());
        // One that is wrong still has something to pull a wire from.
        let none = [(String::new(), 1)];
        let outputs = if gives.is_empty() { &none } else { gives };
        let outputs = outputs.iter();
        let outputs: Vec<BlockPort> = outputs
            .filter(|(part, _)| !(has_parts && part.is_empty()))
            .map(|(part, width)| self.port(part, Some(*width), None))
            .collect();
        let lines = inputs.len().max(outputs.len());
        let of = kind.map_or("", |k| k.group);
        let what = match kind {
            Some(kind) => title(kind.name),
            None => {
                let file = node.kind.rsplit('/').next().unwrap_or_default();
                title(file.trim_end_matches(SUFFIX))
            }
        };
        let plain = what.to_lowercase().replace(' ', "_") == name;
        PanelBlock {
            name: name.to_owned(),
            title: if plain {
                what
            } else {
                format!("{name}: {what}")
            },
            color: group_color(of),
            at,
            size: [draft::BLOCK, block_height(lines)],
            on: self.on.iter().any(|n| n == name),
            wrong: self.is_wrong(name),
            moves: true,
            inputs,
            outputs,
        }
    }

    fn end(&self, name: &str, at: [f32; 2]) -> PanelBlock {
        let (inputs, widths): (_, Vec<(String, Option<u8>)>) = match name {
            "outputs" => {
                let all = self.graph.outputs.keys();
                (
                    &self.graph.outputs,
                    all.map(|n| (n.clone(), None)).collect(),
                )
            }
            _ => {
                let (all, at) = match name {
                    "surface" => (&self.graph.surface, WhereLinked::Surface),
                    _ => (&self.graph.shape, WhereLinked::Shape),
                };
                let ports = at.ports().map(|p| (p.name.to_owned(), Some(p.width)));
                (all, ports.collect())
            }
        };
        let ports = widths.iter();
        let ports = ports.map(|(port, width)| self.port(port, *width, inputs.get(port)));
        PanelBlock {
            name: name.to_owned(),
            title: title(name),
            color: [120, 58, 66, 255],
            at,
            size: [draft::BLOCK, block_height(widths.len())],
            on: self.on.iter().any(|n| n == name),
            wrong: self.is_wrong(name),
            moves: false,
            inputs: ports.collect(),
            outputs: Vec::new(),
        }
    }
}

/// What a setting is to begin with, and how many numbers it has: a picture 0.
pub fn setting_input(setting: &Setting) -> (Option<Input>, u8) {
    match setting {
        Setting::Number(v) => (Some(Input::Number(*v)), 1),
        Setting::Numbers(all) => (Some(Input::Numbers(all.clone())), all.len() as u8),
        Setting::Picture(_) => (None, 0),
    }
}

/// The graphs that are nodes in this one, those that can be read.
fn inner(editor: &Editor, graph: &ShaderGraph) -> BTreeMap<String, ShaderGraph> {
    let paths = graph.nodes.values().filter_map(Node::graph);
    let read = |path: &str| ShaderGraph::parse(&super::read(editor, path).ok()?).ok();
    paths
        .filter_map(|path| Some((path.to_owned(), read(path)?)))
        .collect()
}

fn blocks(editor: &Editor, drawn: &Drawn<'_>, inner: &BTreeMap<String, ShaderGraph>) -> Blocks {
    let graph = drawn.graph;
    let places = draft::places(graph);
    let nodes = graph.nodes.iter();
    let mut blocks: Vec<PanelBlock> = nodes
        .map(|(name, node)| drawn.node(name, node, places[name], inner.get(&node.kind)))
        .collect();
    let mut at = draft::end_places(&places);
    let is_node = !graph.outputs.is_empty() && graph.surface.is_empty();
    let ends = [
        ("surface", !is_node),
        ("shape", !graph.shape.is_empty()),
        ("outputs", !graph.outputs.is_empty()),
    ];
    for (name, _) in ends.iter().filter(|(_, shown)| *shown) {
        let block = drawn.end(name, at);
        at[1] += block.size[1] + LINE;
        blocks.push(block);
    }
    let wires = graph.all_inputs().filter_map(|(block, input, value)| {
        let Input::Link(link) = value else {
            return None;
        };
        let (from, part) = link.split_once('.').unwrap_or((link, ""));
        let from = blocks.iter().find(|b| b.name == from && b.moves)?;
        let part = part.split('.').next().unwrap_or_default();
        // `noise.x` comes from the only output there is.
        let known = from.outputs.iter().find(|p| p.name == part);
        let port = known.or(from.outputs.first())?;
        Some(BlockWire {
            from: (from.name.clone(), port.name.clone()),
            to: (block.to_owned(), input.to_owned()),
        })
    });
    let wires = wires.collect();
    let state = editor.tool_settings(STATE);
    // Another graph is shown from its start.
    let own = state["path"].as_str() == editor.active_as::<GraphDoc>().map(|(path, _)| path);
    Blocks {
        wires,
        blocks,
        view: pair(&state["at"]).filter(|_| own).map(|at| {
            let zoom = state["zoom"].as_f64().unwrap_or(1.0);
            (at, zoom as f32)
        }),
        select: act("graph.select", json!({})),
        shift: act("graph.move", json!({})),
        link: act("graph.link", json!({})),
        unlink: act("graph.set", json!({"value": null})),
        add: act("graph.add", json!({"kind": "multiply"})),
        look: act("graph.view", json!({})),
        remove: act("graph.remove", json!({})),
        duplicate: act("graph.duplicate", json!({})),
    }
}

pub fn build(editor: &Editor) -> Vec<PanelItem> {
    let Some((path, doc)) = editor.active_as::<GraphDoc>() else {
        let new = json!({"path": format!("shaders/new{SUFFIX}"), "like": "plain", "node": null});
        return vec![
            PanelItem::heading("Material graphs"),
            PanelItem::text("Double-click a .shader.json in Assets to edit it here,"),
            PanelItem::text("or make one:"),
            PanelItem::ask("New material graph…", act("graph.new", new)),
        ];
    };
    let graph = &doc.graph;
    let report = check(editor, graph);
    let on = selected(editor, graph);
    let drawn = Drawn {
        graph,
        report: &report,
        on: &on,
    };
    let inner = inner(editor, graph);
    let dirty = if editor.documents().is_dirty(path) {
        " *"
    } else {
        ""
    };
    let to = path.trim_end_matches(SUFFIX);
    let file = to.rsplit('/').next().unwrap_or(to);
    let bar = PanelItem::Row(vec![
        PanelItem::heading(format!("{file}{dirty}")),
        PanelItem::button("Save", act("doc.save", json!({ "path": path }))),
        PanelItem::ask("Add block…", act("graph.add", json!({"kind": "multiply"}))),
        PanelItem::button("Duplicate", act("graph.duplicate", json!({}))),
        PanelItem::button("Remove", act("graph.remove", json!({}))),
        PanelItem::button("Show all", act("graph.view", json!({"all": true}))),
        PanelItem::button("Tidy up", act("graph.tidy", json!({}))),
        PanelItem::ask(
            "Write WGSL…",
            act(
                "graph.wgsl",
                json!({"to": format!("{to}{}", super::shaders::SUFFIX)}),
            ),
        ),
    ]);
    let show = editor.tool_settings(STATE)["show"].as_bool() == Some(true);
    let one = match &on[..] {
        [one] => Some(one.as_str()),
        _ => None,
    };
    let mut beside = vec![look(editor, graph, &report, one.filter(|_| show))];
    if one.is_some_and(|one| graph.nodes.contains_key(one)) {
        let label = if show {
            "Showing this block"
        } else {
            "Show this block"
        };
        beside.push(PanelItem::Button {
            label: label.to_owned(),
            request: act("graph.view", json!({ "show": !show })),
            on: show,
        });
    }
    let mut problems = report
        .problems
        .iter()
        .map(|p| PanelItem::text(p.to_string()));
    beside.extend(problems.by_ref().take(MOST_PROBLEMS));
    let more = problems.count();
    if more > 0 {
        beside.push(PanelItem::text(format!("and {more} more")));
    }
    beside.extend(match one {
        Some(block) => fields(&drawn, block, &inner),
        None => settings(graph),
    });
    vec![
        bar,
        PanelItem::Blocks {
            blocks: Box::new(blocks(editor, &drawn, &inner)),
            beside,
        },
    ]
}

/// A ball with the graph, or with what a block gives.
fn look(
    editor: &Editor,
    graph: &ShaderGraph,
    report: &GraphReport,
    block: Option<&str>,
) -> PanelItem {
    let given = |block: &str| {
        let (part, width) = report.gives.get(block)?.first()?;
        let link = match part.is_empty() {
            true => block.to_owned(),
            false => format!("{block}.{part}"),
        };
        Some(graph.showing(&link, usize::from(*width)))
    };
    // A node for other graphs shows the first thing it gives.
    let first = || {
        let mut outputs = graph.outputs.values();
        let block = outputs.next().and_then(Input::block);
        block.filter(|_| graph.surface.is_empty()).and_then(given)
    };
    let shown = block.and_then(given).or_else(first);
    let shown = shown.as_ref().unwrap_or(graph);
    let shader = shown.compile(&mut |path| super::read(editor, path));
    PanelItem::Look {
        // With a mistake in it, the ball stays as it was.
        text: shader.as_ref().map_or(String::new(), |_| shown.text()),
        suffix: SUFFIX,
        moves: shader.is_ok_and(|s| s.wgsl.contains("in.time")),
        size: LOOK,
    }
}

fn number(value: f32) -> PropertyValue {
    PropertyValue::Number {
        value: value.to_string().parse().unwrap_or(0.0),
        speed: 0.01,
        integer: false,
    }
}

fn numbers(all: &[f32], color: bool) -> PropertyValue {
    PropertyValue::Numbers {
        values: (all.iter())
            .map(|v| v.to_string().parse().unwrap_or(0.0))
            .collect(),
        speed: 0.01,
        color,
    }
}

/// The settings, while no block is chosen.
fn settings(graph: &ShaderGraph) -> Vec<PanelItem> {
    let mut out = Vec::new();
    let is_node = !graph.outputs.is_empty();
    for (of, heading, all) in [
        ("parameters", "Parameters", &graph.parameters),
        ("inputs", "Inputs as a block", &graph.inputs),
    ] {
        if of == "inputs" && !is_node {
            continue;
        }
        out.push(PanelItem::heading(heading));
        for (name, setting) in all {
            let value = match setting {
                Setting::Number(v) => number(*v),
                Setting::Numbers(all) => numbers(all, name.contains("color")),
                Setting::Picture(_) => PropertyValue::ReadOnly("picture".to_owned()),
            };
            let set = act("graph.setting", json!({"of": of, "name": name}));
            out.push(PanelItem::field(name, value, set.clone(), "value"));
        }
        let new = json!({"of": of, "name": "", "kind": SETTINGS[0]});
        let first = all.keys().next().cloned().unwrap_or_default();
        let mut row = vec![PanelItem::ask("Add…", act("graph.setting", new))];
        if !all.is_empty() {
            let node = format!("{of}.{first}");
            let rename = json!({"node": node, "to": first});
            row.push(PanelItem::ask("Rename…", act("graph.rename", rename)));
            let gone = json!({"of": of, "name": first});
            row.push(PanelItem::ask("Remove…", act("graph.setting", gone)));
        }
        out.push(PanelItem::Row(row));
    }
    out.push(PanelItem::heading("Vertices"));
    if graph.shape.is_empty() {
        let shape = json!({"node": "shape", "input": "position", "value": "in.own_position"});
        out.push(PanelItem::button("Move vertices", act("graph.set", shape)));
    } else {
        let set = act("graph.reach", json!({}));
        out.push(PanelItem::field(
            "Moves at most",
            number(graph.reach),
            set,
            "value",
        ));
    }
    out.push(PanelItem::heading("As a block in other graphs"));
    let output = json!({"node": "outputs", "input": "value", "value": "in.uv"});
    out.push(PanelItem::ask("Add an output…", act("graph.set", output)));
    out
}

/// What can be linked to an input of `block`, and how many numbers it has.
fn sources(drawn: &Drawn<'_>, block: &str) -> Vec<(String, u8)> {
    let graph = drawn.graph;
    let mut out = Vec::new();
    let settings = [("parameters", &graph.parameters), ("inputs", &graph.inputs)];
    for (of, all) in settings {
        let one = |(name, setting)| (format!("{of}.{name}"), setting_input(setting).1);
        out.extend(all.iter().map(one));
    }
    let stages: &[WhereLinked] = match block {
        "surface" => &[WhereLinked::Surface],
        "shape" => &[WhereLinked::Shape],
        _ => &[WhereLinked::Surface, WhereLinked::Shape],
    };
    for source in stages.iter().flat_map(|s| s.given()) {
        let one = (format!("in.{}", source.name), source.width);
        if !out.contains(&one) {
            out.push(one);
        }
    }
    if block != "shape" {
        let all = WhereLinked::Surface.ports().filter(|p| p.name != "keep");
        out.extend(all.map(|p| (format!("material.{}", p.name), p.width)));
    }
    for (name, gives) in &drawn.report.gives {
        if name == block || super::goes_into(graph, block, name, 0) {
            continue;
        }
        for (part, width) in gives {
            let name = match part.is_empty() {
                true => name.clone(),
                false => format!("{name}.{part}"),
            };
            out.push((name, *width));
        }
    }
    out
}

/// Those of `sources` that fit an input: pictures for one that takes a
/// picture, and each number by itself where one is needed.
fn fitting(sources: &[(String, u8)], width: Option<u8>, picture: bool) -> Vec<String> {
    let mut out = Vec::new();
    for (name, has) in sources {
        match (*has, width) {
            (0, _) if !picture => {}
            (1.., _) if picture => {}
            (2.., Some(1)) => {
                let parts = "xyzw".chars().take(usize::from(*has));
                out.extend(parts.map(|part| format!("{name}.{part}")));
            }
            _ => out.push(name.clone()),
        }
    }
    out
}

/// What the block can be changed by.
fn fields(drawn: &Drawn<'_>, block: &str, inner: &BTreeMap<String, ShaderGraph>) -> Vec<PanelItem> {
    let graph = drawn.graph;
    let node = graph.nodes.get(block);
    let kind = node.and_then(|n| NodeKind::of(&n.kind));
    let mut out = Vec::new();
    let heading = kind.map_or_else(|| node.map_or(block, |n| &n.kind), |k| k.name);
    out.push(PanelItem::heading(match kind {
        Some(_) => title(heading),
        None if node.is_none() => title(heading),
        None => heading.to_owned(),
    }));
    if let Some(kind) = kind {
        out.push(PanelItem::text(kind.about));
    } else if let Some(node) = node {
        let open = act("doc.open", json!({"path": node.kind, "kind": KIND}));
        out.push(PanelItem::button("Open this graph", open));
    }
    if node.is_some() {
        let rename = act("graph.rename", json!({ "node": block }));
        let name = PropertyValue::Text(block.to_owned());
        out.push(PanelItem::field("Name", name, rename, "to"));
    }
    let own = match block {
        "surface" => &graph.surface,
        "shape" => &graph.shape,
        "outputs" => &graph.outputs,
        _ => match node {
            Some(node) => &node.inputs,
            None => return out,
        },
    };
    // Each input, with what it usually is.
    let mut inputs: Vec<(String, Option<Input>, bool)> = Vec::new();
    match (block, kind) {
        ("surface" | "shape", _) => {
            let at = match block {
                "surface" => WhereLinked::Surface,
                _ => WhereLinked::Shape,
            };
            let color = |name: &str| matches!(name, "color" | "glow");
            inputs.extend(at.ports().map(|p| (p.name.to_owned(), None, color(p.name))));
        }
        ("outputs", _) => inputs.extend(own.keys().map(|n| (n.clone(), None, false))),
        (_, Some(kind)) => inputs.extend(kind.inputs.iter().map(|port| {
            let usual = match port.usual {
                Usual::Number(v) => Some(Input::Number(v)),
                Usual::Link(link) => Some(link.into()),
                Usual::Needed => None,
            };
            (port.name.to_owned(), usual, port.name == "color")
        })),
        (_, None) => {
            let settings = node.and_then(|n| inner.get(&n.kind));
            let settings = settings.into_iter().flat_map(|g| &g.inputs);
            inputs.extend(settings.map(|(name, setting)| {
                let color = name.contains("color");
                (name.clone(), setting_input(setting).0, color)
            }));
        }
    }
    let sources = sources(drawn, block);
    for (name, usual, color) in inputs {
        let set = act("graph.set", json!({"node": block, "input": name}));
        let now = own.get(&name).or(usual.as_ref());
        let width = draft::width_of(graph, block, &name);
        let port = kind.and_then(|k| k.input(&name));
        let picture = port.is_some_and(|p| p.width == Width::Picture);
        let mut options = Vec::new();
        if now.is_none() {
            options.push(String::new());
        }
        if !picture {
            options.push(OWN_VALUE.to_owned());
        }
        let mut now_is = 0;
        options.extend(fitting(&sources, width, picture));
        if let Some(Input::Link(link)) = now {
            now_is = options.iter().position(|o| o == link).unwrap_or_else(|| {
                options.push(link.clone());
                options.len() - 1
            });
        }
        let choice = PropertyValue::Choice {
            options,
            selected: now_is,
        };
        out.push(PanelItem::field(title(&name), choice, set.clone(), "value"));
        let wide = width.unwrap_or(1);
        let value = match now {
            Some(Input::Number(v)) if wide > 1 => numbers(&vec![*v; usize::from(wide)], color),
            Some(Input::Number(v)) => number(*v),
            Some(Input::Numbers(all)) => numbers(all, color),
            _ => continue,
        };
        out.push(PanelItem::field("", value, set, "value"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_fits_is_offered() {
        let all = [("a", 1), ("b", 2), ("c", 4), ("p", 0)];
        let all = all.map(|(name, width)| (name.to_owned(), width));
        assert_eq!(fitting(&all, Some(2), false), ["a", "b", "c"]);
        let one = fitting(&all, Some(1), false);
        assert_eq!(one, ["a", "b.x", "b.y", "c.x", "c.y", "c.z", "c.w"]);
        assert_eq!(fitting(&all, None, true), ["p"]);
    }
}
