#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod compile;
mod kinds;
mod text;

pub use compile::{GraphProblem, GraphReport, GraphShader, WhereLinked};
pub use kinds::{GROUPS, KINDS, NodeKind, Port, Source, Usual, Width};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What the files of graphs end with.
pub const SUFFIX: &str = ".shader.json";

/// A shader made of nodes that give each other numbers.
///
/// Its file is this as JSON; [`Self::text`] writes it the same way every time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShaderGraph {
    /// The settings that each material can have its own of, and what they are
    /// in one that doesn't say.
    pub parameters: BTreeMap<String, Setting>,
    /// What it is given as a node in another graph, and what that is if
    /// nothing is linked to it.
    pub inputs: BTreeMap<String, Setting>,
    pub nodes: BTreeMap<String, Node>,
    /// What changes on the surface, by the names in
    /// [`WhereLinked::Surface`]'s [`ports`](WhereLinked::ports).
    pub surface: BTreeMap<String, Input>,
    /// What changes of the vertices.
    pub shape: BTreeMap<String, Input>,
    /// How far `shape` moves a vertex at most, in units of the mesh.
    pub reach: f32,
    /// What it gives as a node in another graph.
    pub outputs: BTreeMap<String, Input>,
}

/// A step of a [`ShaderGraph`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// One of [`KINDS`], or the path of a graph with
    /// [`outputs`](ShaderGraph::outputs).
    pub kind: String,
    #[serde(default)]
    pub inputs: BTreeMap<String, Input>,
    /// Where an editor shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f32; 2]>,
}

/// What goes into a node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Input {
    Number(f32),
    Numbers(Vec<f32>),
    /// What gives it: a node (`noise`), a part of what a node gives
    /// (`picture.color`, `noise.x`), `parameters.speed`, `in.uv`,
    /// `material.color`, or `inputs.scale` in a graph that is a node itself.
    Link(String),
}

/// A parameter of a [`ShaderGraph`], or one of its inputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Setting {
    Number(f32),
    /// Two to four, such as a color.
    Numbers(Vec<f32>),
    /// `"picture"`.
    Picture(PictureSetting),
}

/// See [`Setting::Picture`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureSetting {
    Picture,
}

impl Setting {
    pub const PICTURE: Self = Self::Picture(PictureSetting::Picture);
}

impl Input {
    /// The name in front of the first point of a link.
    pub fn block(&self) -> Option<&str> {
        match self {
            Self::Link(link) => Some(link.split('.').next().unwrap_or(link)),
            _ => None,
        }
    }
}

impl From<f32> for Input {
    fn from(number: f32) -> Self {
        Self::Number(number)
    }
}

impl<const N: usize> From<[f32; N]> for Input {
    fn from(numbers: [f32; N]) -> Self {
        Self::Numbers(numbers.to_vec())
    }
}

impl From<&str> for Input {
    fn from(link: &str) -> Self {
        Self::Link(link.to_owned())
    }
}

impl Node {
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            ..Self::default()
        }
    }

    /// With something for the input `name`.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, input: impl Into<Input>) -> Self {
        self.inputs.insert(name.into(), input.into());
        self
    }

    /// The path of the graph that it is, if it is no built-in kind.
    pub fn graph(&self) -> Option<&str> {
        self.kind.ends_with(SUFFIX).then_some(&self.kind)
    }
}

/// What a graph may be made of besides itself: gives the text of the graph at
/// a path.
pub type ReadGraph<'a> = dyn FnMut(&str) -> Result<String, String> + 'a;

impl ShaderGraph {
    /// Reads the text of a file.
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    /// It as the text of a file: a node on each line, and the same text for
    /// the same graph.
    pub fn text(&self) -> String {
        text::write(self)
    }

    /// Everything that is linked or given anywhere, with the name of its
    /// node, or `surface`, `shape` or `outputs`.
    pub fn all_inputs(&self) -> impl Iterator<Item = (&str, &str, &Input)> {
        let ends = [
            ("surface", &self.surface),
            ("shape", &self.shape),
            ("outputs", &self.outputs),
        ];
        let nodes = self
            .nodes
            .iter()
            .map(|(name, n)| (name.as_str(), &n.inputs));
        nodes.chain(ends).flat_map(|(block, inputs)| {
            let inputs = inputs.iter();
            inputs.map(move |(name, input)| (block, name.as_str(), input))
        })
    }

    /// The same, to change them.
    pub fn all_inputs_mut(&mut self) -> impl Iterator<Item = &mut Input> {
        let ends = [&mut self.surface, &mut self.shape, &mut self.outputs];
        let nodes = self.nodes.values_mut().map(|n| &mut n.inputs);
        nodes.chain(ends).flat_map(BTreeMap::values_mut)
    }

    /// A graph that shows what `link` gives as light: black is 0, and red,
    /// green and blue are its first three numbers. `width` is how many it has.
    pub fn showing(&self, link: &str, width: usize) -> Self {
        let mut graph = self.clone();
        let part = |i: usize| match i < width.max(1) {
            true if width > 1 => Input::from(&*format!("{link}.{}", ["x", "y", "z"][i])),
            true => link.into(),
            false => 0.0.into(),
        };
        // Only what it is made of: a mistake elsewhere doesn't matter.
        let mut of = vec![link.split('.').next().unwrap_or_default().to_owned()];
        let mut nodes = BTreeMap::new();
        while let Some(name) = of.pop() {
            let Some(node) = graph.nodes.remove(&name) else {
                continue;
            };
            let from = node.inputs.values().filter_map(Input::block);
            of.extend(from.map(str::to_owned));
            nodes.insert(name, node);
        }
        graph.nodes = nodes;
        graph.shape.clear();
        graph.outputs.clear();
        // No name of a node in a file begins like this.
        let shown = "0shown";
        let node = Node::new("vector3")
            .with("x", part(0))
            .with("y", part(if width == 1 { 0 } else { 1 }))
            .with("z", part(if width == 1 { 0 } else { 2 }));
        graph.nodes.insert(shown.to_owned(), node);
        graph.surface = [
            ("color", Input::from(0.0)),
            ("glow", shown.into()),
            ("metal", 0.0.into()),
            ("reflectance", 0.0.into()),
        ]
        .map(|(name, input)| (name.to_owned(), input))
        .into();
        graph
    }
}

/// The WGSL of a material's shader at `path`: of a graph what it is compiled
/// to, and of any other file its text, as of a graph's file that holds WGSL
/// already. `read` gives the text of a file.
pub fn source_of(path: &str, read: &mut ReadGraph<'_>) -> Result<String, String> {
    let text = read(path)?;
    // A graph that was compiled before the game shipped keeps its name.
    if !path.ends_with(SUFFIX) || !text.trim_start().starts_with('{') {
        return Ok(text);
    }
    let shader = ShaderGraph::parse(&text)?.compile(read);
    shader.map(|shader| shader.wgsl).map_err(|problems| {
        let all: Vec<_> = problems.iter().map(ToString::to_string).collect();
        all.join("; ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(path: &str) -> Result<String, String> {
        Err(format!("no {path}"))
    }

    fn graph(json: &str) -> ShaderGraph {
        ShaderGraph::parse(json).unwrap()
    }

    fn problems(json: &str) -> Vec<String> {
        let all = graph(json).check(&mut none).problems;
        all.iter().map(ToString::to_string).collect()
    }

    const LAVA: &str = r#"{
  "parameters": {
    "cracks": "picture",
    "glow_color": [1, 0.3, 0.05],
    "speed": 0.1
  },
  "nodes": {
    "bright": {"kind": "smooth_step", "inputs": {"high": 0.7, "low": 0.4, "value": "spots"}, "at": [480, 0]},
    "drift": {"kind": "multiply", "inputs": {"a": "in.time", "b": "parameters.speed"}, "at": [0, 0]},
    "glow": {"kind": "multiply", "inputs": {"a": "hot", "b": "bright"}},
    "hot": {"kind": "color", "inputs": {"color": "parameters.glow_color"}},
    "photo": {"kind": "picture", "inputs": {"picture": "parameters.cracks"}},
    "place": {"kind": "add", "inputs": {"a": "in.own_position", "b": "drift"}},
    "spots": {"kind": "layered_noise", "inputs": {"at": "place", "scale": 3}}
  },
  "surface": {
    "color": "photo.color",
    "glow": "glow",
    "roughness": 0.9
  }
}
"#;

    #[test]
    fn the_text_of_a_file_stays_as_it_is() {
        assert_eq!(graph(LAVA).text(), LAVA);
        assert_eq!(ShaderGraph::default().text(), "{}\n");
        let mut all = graph(LAVA);
        all.inputs.insert("size".into(), Setting::Number(1.0));
        all.outputs.insert("it".into(), "spots".into());
        all.shape.insert("uv".into(), "in.uv".into());
        all.reach = 0.25;
        assert_eq!(graph(&all.text()), all);
        assert!(ShaderGraph::parse(r#"{"node": {}}"#).is_err());
        assert!(ShaderGraph::parse(r#"{"parameters": {"a": "image"}}"#).is_err());
    }

    #[test]
    fn nodes_become_lines_in_the_order_they_are_needed() {
        let shader = graph(LAVA).compile(&mut none).unwrap();
        let at = |text: &str| {
            let at = shader.wgsl.find(text);
            at.unwrap_or_else(|| panic!("no {text} in\n{}", shader.wgsl))
        };
        assert!(at("let n_drift = in.time * parameters.speed;") < at("let n_place"));
        assert!(at("let n_place = in.own_position + vec3<f32>(n_drift);") < at("let n_spots"));
        at("var cracks: texture_2d<f32>;");
        at("const defaults = Parameters(vec3<f32>(1.0f, 0.3f, 0.05f), 0.1f);");
        at("smoothstep(0.4f, 0.7f, n_spots)");
        at("out.color = n_photo.rgb;");
        assert_eq!(shader.wgsl.matches("fn graph_noise").count(), 1);
        assert!(!shader.wgsl.contains("fn graph_cells"));
        assert_eq!(graph(LAVA).compile(&mut none).unwrap(), shader);
        let line = shader.wgsl.lines().position(|l| l.contains("let n_glow"));
        assert_eq!(shader.block_of(line.unwrap() as u32 + 1), Some("glow"));
        assert_eq!(shader.block_of(1), Some("parameters"));
    }

    #[test]
    fn mistakes_name_their_node_and_input() {
        for (nodes, message) in [
            (
                r#""a": {"kind": "add", "inputs": {"a": "in.uv", "b": "in.position"}}"#,
                "a.a: needs 3 numbers, not 2",
            ),
            (
                r#""a": {"kind": "length", "inputs": {"value": "in.color"}}"#,
                "a.value: needs 3 numbers, not 4. Take a part: `in.color.xyz`",
            ),
            (r#""a": {"kind": "spin"}"#, "a: there is no kind `spin`"),
            (
                r#""a": {"kind": "add", "inputs": {"a": "c"}}"#,
                "a.a: there is no node `c`",
            ),
            (
                r#""a": {"kind": "dot", "inputs": {"c": 1}}"#,
                "a.c: no such input: there is a, b",
            ),
            (
                r#""a": {"kind": "picture"}"#,
                "a.picture: needs a parameter that is a picture",
            ),
            (
                r#""a": {"kind": "floor", "inputs": {"value": "in.uv.z"}}"#,
                "a.value: there is no `z` in 2 numbers: it has x, y",
            ),
            (
                r#""a": {"kind": "x.shader.json"}"#,
                "a: x.shader.json: no x.shader.json",
            ),
            (
                r#""in": {"kind": "add"}"#,
                "in: `in` is something else: give the node another name",
            ),
        ] {
            let json = format!(r#"{{"nodes": {{{nodes}}}, "surface": {{"metal": 1}}}}"#);
            assert_eq!(problems(&json), [message]);
        }
        assert_eq!(
            problems(r#"{"surface": {"color": [1, 2]}, "shape": {"uv": "material.color"}}"#),
            [
                "surface.color: needs 3 numbers, not 2",
                "shape.uv: vertices don't have the material's values"
            ]
        );
        assert_eq!(
            problems(
                r#"{"nodes": {
                    "a": {"kind": "add", "inputs": {"a": "b"}},
                    "b": {"kind": "floor", "inputs": {"value": "a"}}
                }, "surface": {"metal": "a"}}"#
            ),
            ["a: it goes around in a circle: a ← b ← a"]
        );
        assert_eq!(
            problems("{}"),
            ["nothing is linked to the surface or the shape yet"]
        );
    }

    #[test]
    fn a_node_that_nothing_uses_may_be_for_vertices() {
        let json = r#"{"nodes": {"a": {"kind": "length", "inputs": {"value": "in.own_normal"}}},
            "surface": {"metal": 1}}"#;
        assert_eq!(problems(json), [""; 0]);
    }

    #[test]
    fn graphs_are_nodes_in_others() {
        let mut read = |path: &str| match path {
            "rust.shader.json" => Ok(r#"{
                "inputs": {"size": 5, "tint": [0.4, 0.2, 0.1]},
                "nodes": {
                    "spots": {"kind": "noise", "inputs": {"scale": "inputs.size"}},
                    "color": {"kind": "multiply", "inputs": {"a": "inputs.tint", "b": "spots"}}
                },
                "outputs": {"amount": "spots", "color": "color"}
            }"#
            .to_owned()),
            "loop.shader.json" => Ok(r#"{
                "nodes": {"a": {"kind": "loop.shader.json"}}, "outputs": {"a": "a"}
            }"#
            .to_owned()),
            _ => Err("not there".to_owned()),
        };
        let json = r#"{
            "nodes": {
                "rust": {"kind": "rust.shader.json", "inputs": {"size": 9}},
                "more": {"kind": "rust.shader.json"}
            },
            "surface": {"color": "rust.color", "metal": "more.amount", "glow": "rust.color.r"}
        }"#;
        let shader = graph(json).compile(&mut read).unwrap();
        assert!(
            shader
                .wgsl
                .contains("let n_rust__spots = graph_noise(in.own_position * 9.0f);")
        );
        assert!(
            shader
                .wgsl
                .contains("let n_more__spots = graph_noise(in.own_position * 5.0f);")
        );
        assert!(
            shader
                .wgsl
                .contains("out.glow = vec3<f32>(n_rust__color.r);")
        );
        let say = |json: &str, read: &mut ReadGraph<'_>| {
            let all = graph(json).check(read).problems;
            all.first().map(ToString::to_string).unwrap_or_default()
        };
        let json = r#"{"nodes": {"a": {"kind": "loop.shader.json"}}, "surface": {"metal": "a"}}"#;
        let message = "a: in its a: loop.shader.json would be inside of itself";
        assert_eq!(say(json, &mut read), message);
        let json = r#"{"nodes": {"a": {"kind": "rust.shader.json"}}, "surface": {"metal": "a"}}"#;
        let message = "surface.metal: say what of `a`: there is amount, color";
        assert_eq!(say(json, &mut read), message);
        let json = r#"{"nodes": {"a": {"kind": "rust.shader.json", "inputs": {"tint": "in.uv"}}},
            "surface": {"metal": 1}}"#;
        assert_eq!(say(json, &mut read), "a.tint: needs 3 numbers, not 2");
        // A file that is a node has nothing to show, which is fine.
        let own = graph(&read("rust.shader.json").unwrap());
        assert_eq!(own.check(&mut read).problems, []);
        assert!(own.compile(&mut read).is_err());
        let gives = own.check(&mut read).gives;
        assert_eq!(gives["color"], [(String::new(), 3)]);
        assert!(own.showing("spots", 1).compile(&mut read).is_ok());
    }

    #[test]
    fn every_kind_is_written_out() {
        for kind in KINDS {
            let mut node = Node::new(kind.name);
            for port in kind.inputs {
                let input: Input = match port.width {
                    Width::Picture => "parameters.map".into(),
                    Width::Any => "in.uv".into(),
                    _ => continue,
                };
                node.inputs.insert(port.name.to_owned(), input);
            }
            if kind.name == "direction" {
                node = node.with("value", "in.normal");
            }
            let mut graph = ShaderGraph::default();
            graph.parameters.insert("map".into(), Setting::PICTURE);
            graph.nodes.insert("it".into(), node);
            graph.surface.insert("metal".into(), "it.x".into());
            let shader = graph.compile(&mut none);
            let shader = shader.unwrap_or_else(|e| panic!("{}: {e:?}", kind.name));
            assert!(!shader.wgsl.contains('$'), "{}", shader.wgsl);
            assert!(GROUPS.contains(&kind.group));
        }
    }
}
