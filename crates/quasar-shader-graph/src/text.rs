//! The text of a graph's file.
use crate::{Input, Node, Setting, ShaderGraph};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// 0.1, and not 0.10000000149011612.
fn number(v: f32) -> String {
    v.to_string()
}

fn numbers(all: &[f32]) -> String {
    let all: Vec<_> = all.iter().copied().map(number).collect();
    format!("[{}]", all.join(", "))
}

fn name(text: &str) -> Value {
    json!(text)
}

fn input(input: &Input) -> String {
    match input {
        Input::Number(v) => number(*v),
        Input::Numbers(all) => numbers(all),
        Input::Link(link) => name(link).to_string(),
    }
}

fn setting(setting: &Setting) -> String {
    match setting {
        Setting::Number(v) => number(*v),
        Setting::Numbers(all) => numbers(all),
        Setting::Picture(_) => name("picture").to_string(),
    }
}

fn node(node: &Node) -> String {
    let mut out = format!("{{\"kind\": {}", name(&node.kind));
    if !node.inputs.is_empty() {
        let all = node.inputs.iter();
        let all: Vec<_> = all
            .map(|(key, value)| format!("{}: {}", name(key), input(value)))
            .collect();
        out += &format!(", \"inputs\": {{{}}}", all.join(", "));
    }
    if let Some(at) = node.at {
        out += &format!(", \"at\": {}", numbers(&at));
    }
    out + "}"
}

fn block<T>(of: &str, all: &BTreeMap<String, T>, text: impl Fn(&T) -> String) -> Option<String> {
    let lines = all.iter();
    let lines: Vec<_> = lines
        .map(|(key, value)| format!("    {}: {}", name(key), text(value)))
        .collect();
    (!lines.is_empty()).then(|| format!("  \"{of}\": {{\n{}\n  }}", lines.join(",\n")))
}

pub fn write(graph: &ShaderGraph) -> String {
    let reach = (graph.reach != 0.0).then(|| format!("  \"reach\": {}", number(graph.reach)));
    let blocks = [
        block("parameters", &graph.parameters, setting),
        block("inputs", &graph.inputs, setting),
        block("nodes", &graph.nodes, node),
        block("surface", &graph.surface, input),
        block("shape", &graph.shape, input),
        reach,
        block("outputs", &graph.outputs, input),
    ];
    let blocks: Vec<_> = blocks.into_iter().flatten().collect();
    match blocks.is_empty() {
        true => "{}\n".to_owned(),
        false => format!("{{\n{}\n}}\n", blocks.join(",\n")),
    }
}
