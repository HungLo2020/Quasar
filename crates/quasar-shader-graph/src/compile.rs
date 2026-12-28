//! Checks a graph and turns it into WGSL.
use crate::kinds::{KEEP, SHAPE, SHAPE_IN, SURFACE, SURFACE_IN};
use crate::{Input, Node, NodeKind, ReadGraph, Setting, ShaderGraph, Source, Usual, Width};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::rc::Rc;

/// What each node gives: its parts and how many numbers each has.
type Gives = BTreeMap<String, Vec<(String, u8)>>;

/// A mistake in a [`ShaderGraph`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphProblem {
    /// The node, or `surface`, `shape`, `outputs`, `parameters` or `inputs`.
    pub block: Option<String>,
    pub input: Option<String>,
    pub message: String,
}

impl std::fmt::Display for GraphProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(block) = &self.block {
            f.write_str(block)?;
            if let Some(input) = &self.input {
                write!(f, ".{input}")?;
            }
            f.write_str(": ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for GraphProblem {}

/// What a [`ShaderGraph`] was compiled to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphShader {
    /// The shader, as people write it by hand.
    pub wgsl: String,
    /// The line where the code of a block begins, from 1.
    lines: Vec<(u32, String)>,
}

impl GraphShader {
    /// The node, or `surface` or `shape`, that a line of the
    /// [`wgsl`](Self::wgsl) is made of.
    pub fn block_of(&self, line: u32) -> Option<&str> {
        let after = self.lines.partition_point(|(first, _)| *first <= line);
        let (_, block) = self.lines[..after].last()?;
        (!block.is_empty()).then_some(block)
    }
}

/// What there is to know about a [`ShaderGraph`] while it is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphReport {
    pub problems: Vec<GraphProblem>,
    /// What each node without a mistake gives: how many numbers, by the names
    /// of its parts. What needs no name has an empty one.
    pub gives: BTreeMap<String, Vec<(String, u8)>>,
}

/// What nodes are worked out for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhereLinked {
    /// Each pixel of the surface.
    Surface,
    /// Each vertex.
    Shape,
}

impl WhereLinked {
    /// What there is to link to as `in.`.
    pub fn given(self) -> &'static [Source] {
        match self {
            Self::Surface => SURFACE_IN,
            Self::Shape => SHAPE_IN,
        }
    }

    /// What a graph can change. A surface has these as `material.` too, but
    /// for `keep`.
    pub fn ports(self) -> impl Iterator<Item = &'static Source> {
        let (all, more) = match self {
            Self::Surface => (SURFACE, Some(&KEEP)),
            Self::Shape => (SHAPE, None),
        };
        all.iter().chain(more)
    }
}

/// Some numbers in WGSL.
#[derive(Clone, Debug)]
struct Value {
    code: String,
    width: u8,
}

/// What a node gives.
#[derive(Clone, Debug, Default)]
struct Given {
    whole: Option<Value>,
    parts: Vec<(String, Value)>,
}

/// A graph while it is compiled, or one that is a node in it.
struct Scope {
    graph: Rc<ShaderGraph>,
    /// In front of the names of its nodes.
    prefix: String,
    /// Which node of the first graph this is in.
    node: Option<String>,
    /// What is linked to the graph's inputs. A picture has the width 0.
    inputs: BTreeMap<String, Option<Value>>,
    /// None for those with mistakes.
    done: HashMap<String, Option<Rc<Given>>>,
    /// The nodes that are being worked out, each for the one before it.
    open: Vec<String>,
}

struct Compiler<'a, 'b> {
    read: &'a mut ReadGraph<'b>,
    graphs: HashMap<String, Result<Rc<ShaderGraph>, String>>,
    /// The paths of the graphs that this is inside of.
    inside: Vec<String>,
    at: WhereLinked,
    problems: Vec<GraphProblem>,
    needs: BTreeSet<&'static str>,
    body: Vec<(String, String)>,
    gives: Gives,
}

/// Whether WGSL takes it as part of a name.
fn is_name(name: &str) -> bool {
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '_';
    !name.is_empty() && name.chars().all(fine) && !name.contains("__")
}

fn kind_of(width: u8) -> String {
    match width {
        1 => "f32".to_owned(),
        n => format!("vec{n}<f32>"),
    }
}

fn numbers(all: &[f32]) -> Value {
    // With the f, functions take them also when all their numbers are such.
    let list: Vec<_> = all.iter().map(|v| format!("{v:?}f")).collect();
    let width = all.len() as u8;
    let code = match all {
        [_] => list.concat(),
        _ => format!("{}({})", kind_of(width), list.join(", ")),
    };
    Value { code, width }
}

fn count(width: u8) -> String {
    match width {
        1 => "a number".to_owned(),
        n => format!("{n} numbers"),
    }
}

/// `x`, `rg`: which of the numbers.
fn part_of(value: &Value, part: &str) -> Option<Value> {
    let known = &"xyzw"[..usize::from(value.width)];
    let colors = &"rgba"[..usize::from(value.width)];
    let all_in = |known: &str| part.chars().all(|c| known.contains(c));
    if part.is_empty() || part.len() > 4 || !(all_in(known) || all_in(colors)) {
        return None;
    }
    let width = part.len() as u8;
    let code = match value.width {
        1 => value.code.clone(),
        _ => format!("{}.{part}", value.code),
    };
    Some(Value { code, width })
}

fn names<'n>(all: impl Iterator<Item = &'n str>) -> String {
    let all: Vec<_> = all.collect();
    match all.is_empty() {
        true => "there are none".to_owned(),
        false => format!("there is {}", all.join(", ")),
    }
}

impl Compiler<'_, '_> {
    fn problem(&mut self, scope: &Scope, block: &str, input: Option<&str>, message: String) {
        let problem = match &scope.node {
            None => GraphProblem {
                block: Some(block.to_owned()),
                input: input.map(str::to_owned),
                message,
            },
            Some(node) => GraphProblem {
                block: Some(node.clone()),
                input: None,
                message: format!(
                    "in its {block}{}{}: {message}",
                    if input.is_some() { "." } else { "" },
                    input.unwrap_or_default()
                ),
            },
        };
        if !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }

    fn graph(&mut self, path: &str) -> Result<Rc<ShaderGraph>, String> {
        if let Some(known) = self.graphs.get(path) {
            return known.clone();
        }
        let read = (self.read)(path).and_then(|text| ShaderGraph::parse(&text));
        let read = read.map(Rc::new).map_err(|e| format!("{path}: {e}"));
        self.graphs.insert(path.to_owned(), read.clone());
        read
    }

    /// What `link` gives. The outer option is None after a mistake that was
    /// noted before.
    fn follow(&mut self, scope: &mut Scope, link: &str) -> Result<Option<Value>, String> {
        let mut names_of = link.split('.');
        let block = names_of.next().unwrap_or_default();
        let rest: Vec<&str> = names_of.collect();
        let of = |all: &[Source], at: &str| {
            let Some(name) = rest.first() else {
                return Err(format!(
                    "say which one of `{block}`: {}",
                    names(all.iter().map(|s| s.name))
                ));
            };
            let found = all.iter().find(|s| s.name == *name).ok_or_else(|| {
                let known = names(all.iter().map(|s| s.name));
                format!("there is no `{block}.{name}` {at}: {known}")
            })?;
            Ok(Value {
                code: found.code.to_owned(),
                width: found.width,
            })
        };
        let on = match self.at {
            WhereLinked::Surface => "on a surface",
            WhereLinked::Shape => "for vertices",
        };
        let (value, parts) = match block {
            "in" => (of(self.at.given(), on)?, &rest[1..]),
            "material" => match self.at {
                WhereLinked::Surface => (of(SURFACE, on)?, &rest[1..]),
                WhereLinked::Shape => {
                    return Err("vertices don't have the material's values".into());
                }
            },
            "parameters" => {
                let settings = &scope.graph.parameters;
                let name = rest.first().copied().unwrap_or_default();
                if scope.node.is_some() {
                    return Err("a graph that is a node has `inputs`, not parameters".into());
                }
                let setting = settings.get(name).ok_or_else(|| {
                    let known = names(settings.keys().map(String::as_str));
                    format!("there is no parameter `{name}`: {known}")
                })?;
                let (code, width) = match setting {
                    Setting::Number(_) => (format!("parameters.{name}"), 1),
                    Setting::Numbers(all) => (format!("parameters.{name}"), all.len() as u8),
                    Setting::Picture(_) => (name.to_owned(), 0),
                };
                (Value { code, width }, &rest[1..])
            }
            "inputs" => {
                let name = rest.first().copied().unwrap_or_default();
                let known = &scope.graph.inputs;
                if !known.contains_key(name) {
                    let known = names(known.keys().map(String::as_str));
                    return Err(format!("the graph has no input `{name}`: {known}"));
                }
                match scope.inputs.get(name).cloned().flatten() {
                    Some(value) => (value, &rest[1..]),
                    // A picture that nobody gave: that is said where it is
                    // missing.
                    None => return Ok(None),
                }
            }
            node => {
                if !scope.graph.nodes.contains_key(node) {
                    return Err(format!("there is no node `{node}`"));
                }
                let Some(given) = self.node(scope, node) else {
                    return Ok(None);
                };
                let part = rest.first().and_then(|name| {
                    let part = given.parts.iter().find(|(part, _)| part == name)?;
                    Some(part.1.clone())
                });
                let known = || names(given.parts.iter().map(|(name, _)| name.as_str()));
                match (part, &given.whole) {
                    (Some(part), _) => (part, &rest[1..]),
                    (None, Some(whole)) => (whole.clone(), &rest[..]),
                    (None, None) => {
                        let message = match rest.first() {
                            None => format!("say what of `{node}`: {}", known()),
                            Some(name) => format!("`{node}` gives no `{name}`: {}", known()),
                        };
                        return Err(message);
                    }
                }
            }
        };
        match parts {
            [] => Ok(Some(value)),
            [part] if value.width > 0 => part_of(&value, part).map(Some).ok_or_else(|| {
                let has = &"xyzw"[..usize::from(value.width)];
                let has: Vec<_> = has.chars().map(String::from).collect();
                format!(
                    "there is no `{part}` in {}: it has {}",
                    count(value.width),
                    has.join(", ")
                )
            }),
            _ => Err(format!("`{link}` has a part too many")),
        }
    }

    /// The value of an input before it is made to fit.
    fn value(
        &mut self,
        scope: &mut Scope,
        block: &str,
        name: &str,
        input: &Input,
    ) -> Option<Value> {
        let read = match input {
            Input::Number(v) => Ok(Some(numbers(&[*v]))),
            Input::Numbers(all) if (1..=4).contains(&all.len()) => Ok(Some(numbers(all))),
            Input::Numbers(all) => Err(format!("{} numbers: it can have 1 to 4", all.len())),
            Input::Link(link) => self.follow(scope, link),
        };
        read.unwrap_or_else(|message| {
            self.problem(scope, block, Some(name), message);
            None
        })
    }

    /// `value` with as many numbers as are needed.
    fn fit(
        &mut self,
        scope: &Scope,
        (block, name): (&str, &str),
        input: Option<&Input>,
        value: Value,
        width: Width,
    ) -> Option<Value> {
        let (needed, value) = match (width, value) {
            (Width::Picture, v) if v.width == 0 => return Some(v),
            (Width::Picture, _) => {
                let message = "needs a parameter that is a picture".to_owned();
                self.problem(scope, block, Some(name), message);
                return None;
            }
            (_, v) if v.width == 0 => {
                let message =
                    "that is a picture: put a node of the kind `picture` between".to_owned();
                self.problem(scope, block, Some(name), message);
                return None;
            }
            (Width::Place, v) => {
                let code = match v.width {
                    1 => format!("vec3<f32>({}, 0.0, 0.0)", v.code),
                    2 => format!("vec3<f32>({}, 0.0)", v.code),
                    _ => v.code,
                };
                let width = v.width.max(3);
                (3, Value { code, width })
            }
            (Width::Is(n), v) => (n, v),
            (Width::Any, v) => return Some(v),
        };
        if value.width == needed {
            return Some(value);
        }
        if value.width == 1 {
            return Some(Value {
                code: format!("{}({})", kind_of(needed), value.code),
                width: needed,
            });
        }
        let mut message = format!("needs {}, not {}", count(needed), value.width);
        if let (Some(Input::Link(link)), true) = (input, value.width > needed) {
            let part = &"xyz"[..usize::from(needed)];
            let _ = write!(message, ". Take a part: `{link}.{part}`");
        }
        self.problem(scope, block, Some(name), message);
        None
    }

    /// Works out what a node gives, once.
    fn node(&mut self, scope: &mut Scope, name: &str) -> Option<Rc<Given>> {
        if let Some(done) = scope.done.get(name) {
            return done.clone();
        }
        if let Some(first) = scope.open.iter().position(|open| open == name) {
            let mut way = scope.open[first..].to_vec();
            way.push(name.to_owned());
            let message = format!("it goes around in a circle: {}", way.join(" ← "));
            self.problem(scope, name, None, message);
            return None;
        }
        let graph = scope.graph.clone();
        let node = &graph.nodes[name];
        scope.open.push(name.to_owned());
        let given = if !is_name(name) {
            let message = "a name has letters, digits and single _".to_owned();
            self.problem(scope, name, None, message);
            None
        } else if ["in", "material", "parameters", "inputs"].contains(&name) {
            let message = format!("`{name}` is something else: give the node another name");
            self.problem(scope, name, None, message);
            None
        } else if let Some(path) = node.graph() {
            self.call(scope, name, node, path)
        } else if let Some(kind) = NodeKind::of(&node.kind) {
            self.built_in(scope, name, node, kind)
        } else {
            let message = format!("there is no kind `{}`", node.kind);
            self.problem(scope, name, None, message);
            None
        };
        scope.open.pop();
        if let (Some(given), None) = (&given, &scope.node) {
            let whole = given.whole.iter().map(|v| (String::new(), v.width));
            let parts = given.parts.iter().map(|(part, v)| (part.clone(), v.width));
            let all = whole.chain(parts).collect();
            self.gives.insert(name.to_owned(), all);
        }
        let given = given.map(Rc::new);
        scope.done.insert(name.to_owned(), given.clone());
        given
    }

    fn unknown_inputs<'n>(
        &mut self,
        scope: &Scope,
        name: &str,
        node: &Node,
        known: impl Iterator<Item = &'n str> + Clone,
    ) {
        for input in node.inputs.keys() {
            if !known.clone().any(|k| k == input) {
                let message = format!("no such input: {}", names(known.clone()));
                self.problem(scope, name, Some(input), message);
            }
        }
    }

    /// A graph as a node.
    fn call(&mut self, scope: &mut Scope, name: &str, node: &Node, path: &str) -> Option<Given> {
        if self.inside.iter().any(|open| open == path) {
            let message = format!("{path} would be inside of itself");
            self.problem(scope, name, None, message);
            return None;
        }
        let graph = match self.graph(path) {
            Ok(graph) => graph,
            Err(message) => {
                self.problem(scope, name, None, message);
                return None;
            }
        };
        if graph.outputs.is_empty() {
            let message = format!("{path} has no outputs, so it can't be a node");
            self.problem(scope, name, None, message);
            return None;
        }
        self.unknown_inputs(scope, name, node, graph.inputs.keys().map(String::as_str));
        let mut inputs = BTreeMap::new();
        for (input, usual) in &graph.inputs {
            let width = match usual {
                Setting::Number(_) => Width::Is(1),
                Setting::Numbers(all) => Width::Is(all.len() as u8),
                Setting::Picture(_) => Width::Picture,
            };
            let given = node.inputs.get(input);
            let value = match (given, usual) {
                (Some(given), _) => self.value(scope, name, input, given),
                (None, Setting::Number(v)) => Some(numbers(&[*v])),
                (None, Setting::Numbers(all)) => Some(numbers(all)),
                (None, Setting::Picture(_)) => {
                    let message = "needs a parameter that is a picture".to_owned();
                    self.problem(scope, name, Some(input), message);
                    None
                }
            };
            let value = value.and_then(|v| self.fit(scope, (name, input), given, v, width))?;
            inputs.insert(input.clone(), Some(value));
        }
        let mut own = Scope {
            graph: graph.clone(),
            prefix: format!("{}{name}__", scope.prefix),
            node: Some(scope.node.clone().unwrap_or_else(|| name.to_owned())),
            inputs,
            done: HashMap::new(),
            open: Vec::new(),
        };
        self.inside.push(path.to_owned());
        let mut parts = Vec::new();
        for (output, input) in &graph.outputs {
            if let Some(value) = self.value(&mut own, "outputs", output, input) {
                parts.push((output.clone(), value));
            }
        }
        self.inside.pop();
        // The only one needs no name.
        let whole = match &parts[..] {
            [(_, only)] if graph.outputs.len() == 1 => Some(only.clone()),
            _ => None,
        };
        (parts.len() == graph.outputs.len()).then_some(Given { whole, parts })
    }

    fn built_in(
        &mut self,
        scope: &mut Scope,
        name: &str,
        node: &Node,
        kind: &'static NodeKind,
    ) -> Option<Given> {
        self.unknown_inputs(scope, name, node, kind.inputs.iter().map(|p| p.name));
        if kind.only_surface && self.at == WhereLinked::Shape {
            let message = format!("`{}` works on a surface, not for vertices", kind.name);
            self.problem(scope, name, None, message);
            return None;
        }
        let mut values = Vec::new();
        for port in kind.inputs {
            let usual;
            let input = match (node.inputs.get(port.name), port.usual) {
                (Some(input), _) => input,
                (None, Usual::Number(v)) => {
                    usual = Input::Number(v);
                    &usual
                }
                (None, Usual::Link(link)) => {
                    usual = Input::Link(link.to_owned());
                    &usual
                }
                (None, Usual::Needed) => {
                    let message = match port.width {
                        Width::Picture => "needs a parameter that is a picture",
                        _ => "needs something linked to it",
                    };
                    self.problem(scope, name, Some(port.name), message.to_owned());
                    values.push(None);
                    continue;
                }
            };
            let value = self.value(scope, name, port.name, input);
            let value =
                value.and_then(|v| self.fit(scope, (name, port.name), Some(input), v, port.width));
            values.push(value);
        }
        // As wide as the widest, but one number goes for all.
        let any = kind.inputs.iter().zip(&values);
        let any = any
            .filter(|(port, _)| port.width == Width::Any)
            .filter_map(|(_, value)| Some(value.as_ref()?.width))
            .max()
            .unwrap_or(1);
        let mut code = kind.code.to_owned();
        if kind.name == "picture" && self.at == WhereLinked::Shape {
            // Vertices have no neighbors to choose a size by.
            code = "textureSampleLevel($picture, repeating, $at, 0.0)".to_owned();
        }
        let mut fine = true;
        for (port, value) in kind.inputs.iter().zip(values) {
            let value = value.and_then(|value| match port.width {
                Width::Any => {
                    let input = node.inputs.get(port.name);
                    self.fit(scope, (name, port.name), input, value, Width::Is(any))
                }
                _ => Some(value),
            });
            match value {
                Some(value) => code = put(&code, port.name, &value.code),
                None => fine = false,
            }
        }
        if !fine {
            return None;
        }
        let code = put(&code, "T", &kind_of(any));
        let width = match kind.width {
            Width::Is(n) => n,
            _ => any,
        };
        self.needs.extend(kind.needs);
        let variable = format!("n_{}{name}", scope.prefix);
        let block = scope.node.clone().unwrap_or_else(|| name.to_owned());
        self.body.push((block, format!("let {variable} = {code};")));
        let whole = Value {
            code: variable,
            width,
        };
        let parts = kind.parts.iter();
        let parts = parts
            .filter_map(|(part, which)| Some(((*part).to_owned(), part_of(&whole, which)?)))
            .collect();
        Some(Given {
            whole: Some(whole),
            parts,
        })
    }

    /// The code for what is linked to the surface or the shape.
    fn end(&mut self, scope: &mut Scope, at: WhereLinked) -> Vec<(String, String)> {
        self.at = at;
        scope.done.clear();
        let graph = scope.graph.clone();
        let (block, inputs) = match at {
            WhereLinked::Surface => ("surface", &graph.surface),
            WhereLinked::Shape => ("shape", &graph.shape),
        };
        let known = || at.ports().map(|p| p.name);
        for name in inputs.keys().filter(|n| !known().any(|k| k == *n)) {
            let message = format!("no such input: {}", names(known()));
            self.problem(scope, block, Some(name), message);
        }
        let mut ends = Vec::new();
        for port in at.ports() {
            let Some(input) = inputs.get(port.name) else {
                continue;
            };
            let place = (block, port.name);
            let value = self.value(scope, block, port.name, input);
            let width = Width::Is(port.width);
            let Some(value) = value.and_then(|v| self.fit(scope, place, Some(input), v, width))
            else {
                continue;
            };
            let mut value = value;
            if value.code.starts_with("out.") {
                // Another end may change it first.
                let name = format!("end_{}", port.name);
                let code = format!("let {name} = {};", value.code);
                self.body.push((block.to_owned(), code));
                value.code = name;
            }
            let code = match (at, port.name) {
                (_, "keep") => format!("if {} <= 0.0 {{ discard; }}", value.code),
                (WhereLinked::Surface, "normal") => {
                    format!("{} = normalize({});", port.code, value.code)
                }
                _ => format!("{} = {};", port.code, value.code),
            };
            ends.push((block.to_owned(), code));
        }
        let mut body = std::mem::take(&mut self.body);
        body.extend(ends);
        body
    }

    /// Looks at the nodes that nothing is linked to as well.
    fn rest(&mut self, scope: &mut Scope, seen: &BTreeSet<String>) {
        let graph = scope.graph.clone();
        let needs = self.needs.clone();
        for name in graph.nodes.keys().filter(|n| !seen.contains(*n)) {
            let before = self.problems.len();
            for at in [WhereLinked::Surface, WhereLinked::Shape] {
                // It may be meant for vertices.
                let mut found = self.problems.split_off(before);
                self.at = at;
                scope.done.clear();
                let fine = self.node(scope, name).is_some();
                if fine && self.problems.len() == before {
                    break;
                }
                if at == WhereLinked::Shape {
                    self.problems.truncate(before);
                    for problem in found.drain(..) {
                        if !self.problems.contains(&problem) {
                            self.problems.push(problem);
                        }
                    }
                }
            }
        }
        self.body.clear();
        self.needs = needs;
    }
}

/// `code` with `value` where it says `$name`.
fn put(code: &str, name: &str, value: &str) -> String {
    let mark = format!("${name}");
    let mut out = String::new();
    let mut rest = code;
    while let Some(at) = rest.find(&mark) {
        let after = &rest[at + mark.len()..];
        out += &rest[..at];
        // `$a` isn't the start of `$at`.
        let longer = after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        out += if longer { &mark } else { value };
        rest = after;
    }
    out + rest
}

/// The parts of `patterns.wgsl` called `needs`.
fn patterns(needs: &BTreeSet<&str>) -> impl Iterator<Item = &'static str> {
    let all = include_str!("patterns.wgsl").split("//! ").skip(1);
    let all = all.filter_map(|part| part.split_once('\n'));
    let wanted: Vec<_> = all
        .filter(|(name, _)| needs.contains(name.trim()))
        .collect();
    wanted.into_iter().map(|(_, code)| code)
}

impl ShaderGraph {
    /// Checks the graph and turns it into the WGSL of a material's shader. The
    /// same graph gives the same text. `read` gives the text of the graphs that
    /// are nodes in it.
    pub fn compile(&self, read: &mut ReadGraph<'_>) -> Result<GraphShader, Vec<GraphProblem>> {
        self.run(read).0
    }

    /// Checks all of it, also nodes that nothing uses. One that is made to be a
    /// node in others needs no surface.
    pub fn check(&self, read: &mut ReadGraph<'_>) -> GraphReport {
        let (shader, gives) = self.run(read);
        let mut problems = shader.err().unwrap_or_default();
        if !self.outputs.is_empty() {
            problems.retain(|p| p.block.is_some());
        }
        GraphReport { problems, gives }
    }

    fn run(&self, read: &mut ReadGraph<'_>) -> (Result<GraphShader, Vec<GraphProblem>>, Gives) {
        let mut compiler = Compiler {
            read,
            graphs: HashMap::new(),
            inside: Vec::new(),
            at: WhereLinked::Surface,
            problems: Vec::new(),
            needs: BTreeSet::new(),
            body: Vec::new(),
            gives: BTreeMap::new(),
        };
        let usual = |setting: &Setting| match setting {
            Setting::Number(v) => Some(numbers(&[*v])),
            Setting::Numbers(all) => Some(numbers(all)),
            Setting::Picture(_) => None,
        };
        let inputs = self.inputs.iter();
        let mut scope = Scope {
            graph: Rc::new(self.clone()),
            prefix: String::new(),
            node: None,
            inputs: inputs.map(|(n, s)| (n.clone(), usual(s))).collect(),
            done: HashMap::new(),
            open: Vec::new(),
        };
        for (of, all) in [("parameters", &self.parameters), ("inputs", &self.inputs)] {
            for (name, setting) in all {
                let message = match setting {
                    _ if !is_name(name) || name.starts_with(|c: char| c.is_ascii_digit()) => {
                        "a name has letters, digits and single _, and begins with a letter"
                    }
                    Setting::Numbers(all) if !(2..=4).contains(&all.len()) => {
                        "it can have 2 to 4 numbers"
                    }
                    _ => continue,
                };
                compiler.problem(&scope, of, Some(name), message.to_owned());
            }
        }
        if !(self.reach.is_finite() && self.reach >= 0.0) {
            compiler.problem(&scope, "shape", Some("reach"), "has to be 0 or more".into());
        }
        let mut seen = BTreeSet::new();
        let mut functions = Vec::new();
        for (at, inputs) in [
            (WhereLinked::Surface, &self.surface),
            (WhereLinked::Shape, &self.shape),
        ] {
            let body = compiler.end(&mut scope, at);
            seen.extend(scope.done.keys().cloned());
            if !inputs.is_empty() {
                functions.push((at, body));
            }
        }
        // As a node in others.
        compiler.at = WhereLinked::Surface;
        scope.done.clear();
        for (name, input) in &self.outputs {
            compiler.value(&mut scope, "outputs", name, input);
        }
        compiler.body.clear();
        compiler.rest(&mut scope, &seen);
        if functions.is_empty() && compiler.problems.is_empty() {
            let message = match self.outputs.is_empty() {
                true => "nothing is linked to the surface or the shape yet",
                false => {
                    "it is made to be a node in other graphs: nothing is linked to its surface"
                }
            };
            compiler.problems.push(GraphProblem {
                message: message.to_owned(),
                ..GraphProblem::default()
            });
        }
        let shader = match compiler.problems.is_empty() {
            true => Ok(self.write(functions, &compiler.needs)),
            false => Err(compiler.problems),
        };
        (shader, compiler.gives)
    }

    fn write(
        &self,
        functions: Vec<(WhereLinked, Vec<(String, String)>)>,
        needs: &BTreeSet<&str>,
    ) -> GraphShader {
        let mut wgsl = String::new();
        let mut lines = Vec::new();
        let mut line = |wgsl: &mut String, block: &str, code: &str| {
            let at = 1 + wgsl.matches('\n').count() as u32;
            if lines.last().is_none_or(|(_, last)| last != block) {
                lines.push((at, block.to_owned()));
            }
            wgsl.push_str(code);
            wgsl.push('\n');
        };
        let own = |setting: &Setting| match setting {
            Setting::Number(v) => Some(numbers(&[*v])),
            Setting::Numbers(all) => Some(numbers(all)),
            Setting::Picture(_) => None,
        };
        let numbers: Vec<_> = (self.parameters.iter())
            .filter_map(|(name, setting)| Some((name, own(setting)?)))
            .collect();
        if !numbers.is_empty() {
            line(&mut wgsl, "parameters", "struct Parameters {");
            for (name, value) in &numbers {
                let field = format!("    {name}: {},", kind_of(value.width));
                line(&mut wgsl, "parameters", &field);
            }
            line(&mut wgsl, "parameters", "}");
            let defaults: Vec<_> = numbers.iter().map(|(_, v)| v.code.as_str()).collect();
            let defaults = format!("const defaults = Parameters({});", defaults.join(", "));
            line(&mut wgsl, "parameters", &defaults);
            line(
                &mut wgsl,
                "parameters",
                "var<uniform> parameters: Parameters;",
            );
        }
        for (name, setting) in &self.parameters {
            if matches!(setting, Setting::Picture(_)) {
                line(
                    &mut wgsl,
                    "parameters",
                    &format!("var {name}: texture_2d<f32>;"),
                );
            }
        }
        if self.surface.contains_key("opacity") {
            line(&mut wgsl, "surface", "const see_through = true;");
        }
        if !self.shape.is_empty() {
            line(
                &mut wgsl,
                "shape",
                &format!("const reach = {:?};", self.reach),
            );
        }
        for code in patterns(needs) {
            line(&mut wgsl, "", &format!("\n{}", code.trim_end()));
        }
        for (at, body) in functions {
            let (block, head) = match at {
                WhereLinked::Surface => (
                    "surface",
                    "\nfn surface(in: SurfaceInput, out: ptr<function, Surface>) {",
                ),
                WhereLinked::Shape => (
                    "shape",
                    "\nfn shape(in: ShapeInput, out: ptr<function, Shape>) {",
                ),
            };
            line(&mut wgsl, block, head);
            for (block, code) in &body {
                line(&mut wgsl, block, &format!("    {code}"));
            }
            line(&mut wgsl, block, "}");
        }
        GraphShader { wgsl, lines }
    }
}
