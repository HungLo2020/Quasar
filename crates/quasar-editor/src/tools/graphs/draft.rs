//! A material graph as it is changed: its nodes, what is linked, and where
//! they are shown.
use quasar_shader_graph::{Input, Node, NodeKind, Setting, ShaderGraph, Usual, WhereLinked, Width};
use std::collections::BTreeMap;

/// The blocks that aren't nodes: what comes out of the graph.
pub const ENDS: [&str; 3] = ["surface", "shape", "outputs"];
/// How wide a block is, how far the columns are apart, and how high a line in
/// one is.
pub const BLOCK: f32 = 150.0;
const COLUMN: f32 = 190.0;
pub const LINE: f32 = 17.0;
/// How high the name of a block is.
pub const TITLE: f32 = 21.0;
const GAP: f32 = 14.0;

pub fn block_height(lines: usize) -> f32 {
    TITLE + LINE * lines.max(1) as f32 + 6.0
}

/// How many lines the block of a node has.
fn lines(node: &Node) -> usize {
    match NodeKind::of(&node.kind) {
        Some(kind) => kind.inputs.len().max(kind.parts.len()),
        None => node.inputs.len().max(2),
    }
}

/// Where each node is shown. Those that don't say are put in columns, each to
/// the left of what it goes into.
pub fn places(graph: &ShaderGraph) -> BTreeMap<String, [f32; 2]> {
    let mut columns: BTreeMap<&str, usize> = BTreeMap::new();
    // One round for each step of the longest way; those in a circle stop then.
    for _ in 0..graph.nodes.len() {
        let mut changed = false;
        for (block, _, input) in graph.all_inputs() {
            let Some((from, _)) = input.block().and_then(|b| graph.nodes.get_key_value(b)) else {
                continue;
            };
            let column = match ENDS.contains(&block) {
                true => 0,
                false => columns.get(block).copied().unwrap_or(0) + 1,
            };
            let own = columns.entry(from).or_insert(0);
            if *own < column {
                *own = column;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let last = columns.values().max().copied().unwrap_or(0);
    let mut bottoms = vec![0.0f32; last + 1];
    let all = graph.nodes.iter();
    all.map(|(name, node)| {
        let column = columns.get(name.as_str()).copied().unwrap_or(0);
        let y = bottoms[column];
        bottoms[column] += block_height(lines(node)) + GAP;
        let at = [(last - column) as f32 * COLUMN, y];
        (name.clone(), node.at.unwrap_or(at))
    })
    .collect()
}

/// Where the ends are shown: right of everything.
pub fn end_places(places: &BTreeMap<String, [f32; 2]>) -> [f32; 2] {
    let all = || places.values();
    let right = all().map(|at| at[0]).fold(f32::NEG_INFINITY, f32::max);
    let top = all().map(|at| at[1]).fold(f32::INFINITY, f32::min);
    match right.is_finite() {
        true => [right + COLUMN, top],
        false => [0.0, 0.0],
    }
}

/// Writes down where each node is shown, so that a change moves nothing else.
pub fn settle(graph: &mut ShaderGraph) {
    for (name, at) in places(graph) {
        if let Some(node) = graph.nodes.get_mut(&name) {
            node.at = Some(at.map(|v| v.round()));
        }
    }
}

/// Puts all nodes into columns.
pub fn tidy(graph: &mut ShaderGraph) {
    graph.nodes.values_mut().for_each(|n| n.at = None);
    settle(graph);
}

/// A name like `name` that no node has.
pub fn free_name(graph: &ShaderGraph, name: &str) -> String {
    let fine = |c: char| c.is_ascii_alphanumeric();
    let words = name.split(|c| !fine(c)).filter(|w| !w.is_empty());
    let base = words.collect::<Vec<_>>().join("_").to_lowercase();
    let base = match base.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "" => "node",
        base => base.trim_end_matches('_'),
    };
    let taken = |name: &str| {
        let others = ["in", "material", "parameters", "inputs"];
        graph.nodes.contains_key(name) || ENDS.contains(&name) || others.contains(&name)
    };
    let more = (2..).map(|n| format!("{base}{n}"));
    let all = std::iter::once(base.to_owned()).chain(more);
    all.into_iter().find(|n| !taken(n)).unwrap_or_default()
}

/// The inputs of a block, to change them.
pub fn inputs_of<'g>(
    graph: &'g mut ShaderGraph,
    block: &str,
) -> Result<&'g mut BTreeMap<String, Input>, String> {
    Ok(match block {
        "surface" => &mut graph.surface,
        "shape" => &mut graph.shape,
        "outputs" => &mut graph.outputs,
        node => {
            let node = graph.nodes.get_mut(node);
            &mut node.ok_or_else(|| format!("no node '{block}'"))?.inputs
        }
    })
}

/// How many numbers an input takes. `None` for any, and for one that isn't
/// known.
pub fn width_of(graph: &ShaderGraph, block: &str, input: &str) -> Option<u8> {
    let at = match block {
        "surface" => WhereLinked::Surface,
        "shape" => WhereLinked::Shape,
        _ => {
            let kind = NodeKind::of(&graph.nodes.get(block)?.kind)?;
            return match kind.input(input)?.width {
                Width::Is(n) => Some(n),
                _ => None,
            };
        }
    };
    at.ports().find(|p| p.name == input).map(|p| p.width)
}

/// What an input is when it isn't linked: what it usually is, as a number.
pub fn usual_number(graph: &ShaderGraph, block: &str, input: &str) -> Input {
    let port = graph.nodes.get(block).and_then(|n| NodeKind::of(&n.kind));
    let port = port.and_then(|kind| kind.input(input));
    let number = match port.map(|p| p.usual) {
        Some(Usual::Number(v)) => v,
        _ => 0.0,
    };
    match port.map(|p| p.width) {
        Some(Width::Is(n @ 2..)) => Input::Numbers(vec![number; usize::from(n)]),
        _ => match width_of(graph, block, input) {
            Some(n @ 2..) => Input::Numbers(vec![number; usize::from(n)]),
            _ => Input::Number(number),
        },
    }
}

/// Renames a node or, as `parameters.speed`, a setting, with all links to it.
pub fn rename(graph: &mut ShaderGraph, from: &str, to: &str) -> Result<(), String> {
    fn moved<T>(all: &mut BTreeMap<String, T>, from: &str, to: &str) -> Result<(), String> {
        if all.contains_key(to) {
            return Err(format!("there is a '{to}' already"));
        }
        let one = all.remove(from).ok_or_else(|| format!("no '{from}'"))?;
        all.insert(to.to_owned(), one);
        Ok(())
    }
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if to.is_empty() || !to.chars().all(fine) || to.contains("__") {
        return Err("a name has letters, digits and single _".into());
    }
    let (old, new) = match from.split_once('.') {
        None => {
            if free_name(graph, to) != to && !graph.nodes.contains_key(to) {
                return Err(format!("'{to}' is something else"));
            }
            moved(&mut graph.nodes, from, to)?;
            (from.to_owned(), to.to_owned())
        }
        Some((of, name)) => {
            let all = match of {
                "parameters" => &mut graph.parameters,
                "inputs" => &mut graph.inputs,
                _ => return Err(format!("no '{from}'")),
            };
            moved(all, name, to)?;
            (from.to_owned(), format!("{of}.{to}"))
        }
    };
    for input in graph.all_inputs_mut() {
        if let Input::Link(link) = input
            && let Some(rest) = link.strip_prefix(&old)
            && (rest.is_empty() || rest.starts_with('.'))
        {
            *link = format!("{new}{rest}");
        }
    }
    Ok(())
}

/// Takes what is linked to `of`, a node or `parameters.speed`, back to what it
/// usually is.
pub fn unlink(graph: &mut ShaderGraph, of: &str) {
    let is = |input: &Input| {
        let Input::Link(link) = input else {
            return false;
        };
        let rest = link.strip_prefix(of);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    let ends = [&mut graph.surface, &mut graph.shape, &mut graph.outputs];
    let nodes = graph.nodes.values_mut().map(|n| &mut n.inputs);
    nodes.chain(ends).for_each(|all| all.retain(|_, i| !is(i)));
}

/// The names of `chosen` that are nodes once more, linked to each other as they
/// are.
pub fn duplicate(graph: &mut ShaderGraph, chosen: &[String]) -> Vec<String> {
    settle(graph);
    let mut names = BTreeMap::new();
    for name in chosen {
        let Some(node) = graph.nodes.get(name).cloned() else {
            continue;
        };
        let new = free_name(graph, name);
        let at = node.at.unwrap_or_default();
        let at = Some([at[0] + 30.0, at[1] + 30.0]);
        graph.nodes.insert(new.clone(), Node { at, ..node });
        names.insert(name.clone(), new);
    }
    for new in names.values() {
        let node = graph.nodes.get_mut(new);
        for input in node.into_iter().flat_map(|n| n.inputs.values_mut()) {
            if let Input::Link(link) = input {
                let (block, rest) = link.split_at(link.find('.').unwrap_or(link.len()));
                if let Some(own) = names.get(block) {
                    *link = format!("{own}{rest}");
                }
            }
        }
    }
    names.into_values().collect()
}

/// What a setting is that is made of `numbers`.
pub fn setting(numbers: Vec<f32>) -> Setting {
    match numbers[..] {
        [one] => Setting::Number(one),
        _ => Setting::Numbers(numbers),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> ShaderGraph {
        ShaderGraph::parse(
            r#"{
            "parameters": {"speed": 1},
            "nodes": {
                "a": {"kind": "multiply", "inputs": {"a": "in.time", "b": "parameters.speed"}},
                "ab": {"kind": "noise", "inputs": {"scale": "a"}},
                "c": {"kind": "add", "inputs": {"a": "ab", "b": "a.x"}}
            },
            "surface": {"metal": "c", "roughness": "a"}
        }"#,
        )
        .unwrap()
    }

    #[test]
    fn nodes_stand_left_of_what_they_go_into() {
        let mut graph = graph();
        let at = places(&graph);
        assert!(at["a"][0] < at["ab"][0] && at["ab"][0] < at["c"][0]);
        assert!(end_places(&at)[0] > at["c"][0]);
        graph.nodes.get_mut("c").unwrap().at = Some([7.0, 8.0]);
        settle(&mut graph);
        assert_eq!(graph.nodes["c"].at, Some([7.0, 8.0]));
        assert!(graph.nodes.values().all(|n| n.at.is_some()));
        // Also in one that is only a node for others.
        let outputs = std::mem::take(&mut graph.surface);
        graph.outputs = outputs;
        graph.nodes.values_mut().for_each(|n| n.at = None);
        let at = places(&graph);
        assert!(at["a"][0] < at["ab"][0] && at["ab"][0] < at["c"][0]);
        // In a circle they get some place too.
        let link = |graph: &mut ShaderGraph, node: &str, to: &str| {
            let inputs = inputs_of(graph, node).unwrap();
            inputs.insert("scale".into(), to.into());
        };
        link(&mut graph, "ab", "c");
        tidy(&mut graph);
        assert!(graph.nodes.values().all(|n| n.at.is_some()));
    }

    #[test]
    fn links_follow_a_new_name() {
        let mut graph = graph();
        rename(&mut graph, "a", "slow").unwrap();
        assert_eq!(graph.nodes["c"].inputs["b"], "slow.x".into());
        assert_eq!(graph.nodes["c"].inputs["a"], "ab".into());
        assert_eq!(graph.surface["roughness"], "slow".into());
        rename(&mut graph, "parameters.speed", "pace").unwrap();
        assert_eq!(graph.nodes["slow"].inputs["b"], "parameters.pace".into());
        assert!(rename(&mut graph, "slow", "c").is_err());
        assert!(rename(&mut graph, "slow", "in").is_err());
        assert!(rename(&mut graph, "slow", "so slow").is_err());
        unlink(&mut graph, "slow");
        assert_eq!(graph.nodes["c"].inputs.len(), 1);
        assert_eq!(graph.surface.len(), 1);
    }

    #[test]
    fn copies_are_linked_to_each_other() {
        let mut graph = graph();
        let new = duplicate(&mut graph, &["ab".into(), "c".into()]);
        assert_eq!(new, ["ab2", "c2"]);
        assert_eq!(graph.nodes["c2"].inputs["a"], "ab2".into());
        assert_eq!(graph.nodes["c2"].inputs["b"], "a.x".into());
        assert_eq!(free_name(&graph, "ab2"), "ab3");
        assert_eq!(
            free_name(&graph, "shaders/Rust spots"),
            "shaders_rust_spots"
        );
        assert_eq!(free_name(&graph, "surface"), "surface2");
    }
}
