//! Making material graphs, by action and by hand.
use quasar_editor::plugin::{Blocks, PanelItem};
use quasar_editor::tools::graphs::{GraphDoc, GraphsPlugin};
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_scene::{Node, Scene};
use quasar_shader_graph::{Input, ShaderGraph};
use quasar_ui::{ButtonState, Modifiers, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const PATH: &str = "shaders/moss.shader.json";

fn editor(root: &Path) -> Editor {
    let mut schema = DataSchema::default();
    let material = json!({"file": "", "shader": ""});
    schema.components.insert("Material".into(), material);
    let ball = json!({"id": "ball", "components": {"Material": {"shader": ""}}});
    let mut scene = Scene::new("yard");
    scene.nodes = vec![serde_json::from_value::<Node>(ball).unwrap()];
    let mut editor = Editor::new(scene, Arc::new(schema), root).unwrap();
    editor.add_plugin(GraphsPlugin).unwrap();
    editor
}

/// With a new graph open.
fn started(root: &Path) -> Editor {
    let mut e = editor(root);
    act(&mut e, "graph.new", json!({"path": PATH, "node": "ball"}));
    act(&mut e, "doc.open", json!({ "path": PATH }));
    e
}

#[track_caller]
fn act(e: &mut Editor, name: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(name, args.clone()))
        .unwrap_or_else(|err| panic!("{name} {args}: {err}"))
}

fn refused(e: &mut Editor, name: &str, args: Value) -> String {
    e.perform(ActionRequest::new(name, args)).unwrap_err()
}

fn graph(e: &Editor) -> &ShaderGraph {
    &e.active_as::<GraphDoc>().expect("open").1.graph
}

fn input(e: &Editor, node: &str, input: &str) -> Option<Input> {
    let graph = graph(e);
    let all = match node {
        "surface" => &graph.surface,
        node => &graph.nodes[node].inputs,
    };
    all.get(input).cloned()
}

fn panel(e: &Editor) -> (Blocks, Vec<PanelItem>) {
    let panel = e.plugins().panel("Graph").unwrap();
    let mut items = (panel.build)(e).into_iter();
    let found = items.find_map(|item| match item {
        PanelItem::Blocks { blocks, beside } => Some((*blocks, beside)),
        _ => None,
    });
    found.expect("the panel has blocks")
}

#[test]
fn a_graph_is_made_by_action() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = started(dir.path());
    let shader = e.scene().get("ball:Material.shader").cloned();
    assert_eq!(shader, Some(json!(PATH)), "the ball uses it");

    let new = act(&mut e, "graph.add", json!({"kind": "noise"}));
    assert_eq!(new["node"], "noise");
    let args = json!({"kind": "multiply", "from": "noise", "name": "strong"});
    act(&mut e, "graph.add", args);
    assert_eq!(input(&e, "strong", "a"), Some("noise".into()));
    let args = json!({"node": "strong", "input": "b", "value": "0.5"});
    act(&mut e, "graph.set", args);
    assert_eq!(input(&e, "strong", "b"), Some(0.5.into()));
    let args = json!({"from": "strong", "node": "surface", "input": "roughness"});
    act(&mut e, "graph.link", args);

    // Three numbers into one: it takes the first.
    let args = json!({"from": "in.position", "node": "surface", "input": "metal"});
    act(&mut e, "graph.link", args);
    assert_eq!(input(&e, "surface", "metal"), Some("in.position.x".into()));

    act(
        &mut e,
        "graph.setting",
        json!({"name": "size", "kind": "number"}),
    );
    act(&mut e, "graph.setting", json!({"name": "size", "value": 3}));
    let args = json!({"node": "noise", "input": "scale", "value": "parameters.size"});
    act(&mut e, "graph.set", args);
    let about = act(&mut e, "graph.describe", json!({}));
    assert_eq!(about["problems"], json!([]));
    assert_eq!(about["numbers"]["strong"]["value"], 1);
    assert_eq!(about["graph"]["nodes"]["strong"]["inputs"]["b"], 0.5);
    let wgsl = act(&mut e, "graph.wgsl", json!({}));
    assert!(wgsl["wgsl"].as_str().unwrap().contains("size"));

    let args = json!({"node": "parameters.size", "to": "grain"});
    act(&mut e, "graph.rename", args);
    assert_eq!(input(&e, "noise", "scale"), Some("parameters.grain".into()));
    act(&mut e, "undo", json!({}));
    assert_eq!(input(&e, "noise", "scale"), Some("parameters.size".into()));
    act(&mut e, "graph.setting", json!({"name": "size"}));
    assert_eq!(input(&e, "noise", "scale"), None, "gone with it");

    act(&mut e, "graph.duplicate", json!({"nodes": ["strong"]}));
    assert_eq!(input(&e, "strong2", "a"), Some("noise".into()));
    act(&mut e, "graph.remove", json!({"nodes": ["noise"]}));
    assert_eq!(input(&e, "strong2", "a"), None);

    act(&mut e, "doc.save", json!({ "path": PATH }));
    let file = std::fs::read_to_string(dir.path().join(PATH)).unwrap();
    assert_eq!(ShaderGraph::parse(&file).as_ref(), Ok(graph(&e)));
}

#[test]
fn what_cannot_be_is_refused_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = started(dir.path());
    act(&mut e, "graph.add", json!({"kind": "noise", "name": "a"}));
    act(
        &mut e,
        "graph.add",
        json!({"kind": "add", "name": "b", "from": "a"}),
    );
    let circle = json!({"from": "b", "node": "a", "input": "scale"});
    assert!(refused(&mut e, "graph.link", circle).contains("circle"));
    let none = refused(&mut e, "graph.add", json!({"kind": "nois"}));
    assert!(none.contains("noise"), "{none}");
    let end = refused(&mut e, "graph.remove", json!({"nodes": ["surface"]}));
    assert!(end.contains("stays"), "{end}");
    assert!(refused(&mut e, "graph.add", json!({ "graph": PATH })).contains("outputs"));
    // A mistake is shown on its block, and the ball stays as it was.
    let args = json!({"node": "surface", "input": "color", "value": "nothing"});
    act(&mut e, "graph.set", args);
    let (blocks, beside) = panel(&e);
    let wrong = blocks.blocks.iter().filter(|b| b.wrong);
    assert_eq!(wrong.map(|b| &b.name).collect::<Vec<_>>(), ["surface"]);
    let empty = |i: &PanelItem| matches!(i, PanelItem::Look { text, .. } if text.is_empty());
    assert!(beside.iter().any(empty));
    // One that only the graphics side knows.
    let args = json!({"node": "surface", "input": "color", "value": 0.5});
    act(&mut e, "graph.set", args);
    let args = json!({"kind": "divide", "name": "halved"});
    act(&mut e, "graph.add", args);
    let args = json!({"node": "halved", "input": "b", "value": 0});
    act(&mut e, "graph.set", args);
    let args = json!({"from": "halved", "node": "surface", "input": "metal"});
    act(&mut e, "graph.link", args);
    let about = act(&mut e, "graph.describe", json!({}));
    let problem = about["problems"][0].as_str().unwrap();
    assert!(problem.starts_with("halved: "), "{problem}");
    act(&mut e, "undo", json!({}));
    let args = json!({"node": "surface", "input": "color", "value": "nothing"});
    act(&mut e, "graph.set", args);
    // A block without a mistake can still be looked at.
    act(&mut e, "graph.select", json!({"nodes": ["a"]}));
    act(&mut e, "graph.view", json!({"show": true}));
    assert!(!panel(&e).1.iter().any(empty));
}

#[test]
fn a_graph_is_a_block_in_another() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = started(dir.path());
    let args = json!({"path": "shaders/spots", "like": "node"});
    act(&mut e, "graph.new", args);
    let args = json!({"graph": "shaders/spots.shader.json"});
    act(&mut e, "graph.add", args);
    let (blocks, _) = panel(&e);
    let spots = blocks.blocks.iter().find(|b| b.name == "spots").unwrap();
    let inputs: Vec<_> = spots.inputs.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(inputs, ["amount", "size"]);
    assert_eq!(spots.outputs[0].name, "spots");
    let args = json!({"from": "spots.spots", "node": "surface", "input": "metal"});
    act(&mut e, "graph.link", args);
    let about = act(&mut e, "graph.describe", json!({}));
    assert_eq!(about["problems"], json!([]));
}

/// A hand on the mouse.
struct Hand {
    editor: Editor,
    bench: Workbench,
}

impl Hand {
    fn new(mut editor: Editor) -> Self {
        let tabs = json!({"panels": ["Graph"], "active": 0});
        let layout = json!({"root": {"tabs": tabs}});
        act(&mut editor, "layout.set", json!({ "layout": layout }));
        let bench = Workbench::new(quasar_ui::Theme::modern());
        let mut hand = Self { editor, bench };
        hand.frame(None, ButtonState::default());
        hand
    }

    fn input(&mut self, input: &UiInput) {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let measure = &MonospaceMeasure;
        let out = (self.bench).update(&mut self.editor, input, screen, 1.0, measure, 0.05);
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    fn frame(&mut self, at: Option<Vec2>, state: ButtonState) {
        let input = UiInput {
            pointer: at,
            ..UiInput::default()
        };
        self.input(&input.with_button(PointerButton::Primary, state));
    }

    /// The middle of a part.
    #[track_caller]
    fn at(&self, name: &str) -> Vec2 {
        let part = self.bench.part(name);
        let r = part.unwrap_or_else(|| panic!("no part '{name}'"));
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    fn drag(&mut self, from: Vec2, to: Vec2) {
        let state = |down, pressed, released| ButtonState {
            down,
            pressed,
            released,
        };
        self.frame(Some(from), state(false, false, false));
        self.frame(Some(from), state(true, true, false));
        for part in [0.3, 0.7, 1.0] {
            let at = |a: f32, b: f32| a + (b - a) * part;
            let at = Vec2::new(at(from.x, to.x), at(from.y, to.y));
            self.frame(Some(at), state(true, false, false));
        }
        self.frame(Some(to), state(false, false, true));
        self.frame(Some(to), state(false, false, false));
    }
}

#[test]
fn blocks_and_wires_are_dragged() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = started(dir.path());
    let args = json!({"kind": "noise", "at": [0, 200]});
    act(&mut e, "graph.add", args);
    act(&mut e, "graph.select", json!({}));
    let mut hand = Hand::new(e);
    let is = |hand: &Hand, port: &str| input(&hand.editor, "surface", port);

    // From an output to an input.
    let (from, to) = (hand.at("output:noise"), hand.at("input:surface.metal"));
    hand.drag(from, to);
    assert_eq!(is(&hand, "metal"), Some("noise".into()));
    // The other way round.
    let (from, to) = (hand.at("input:surface.opacity"), hand.at("output:noise"));
    hand.drag(from, to);
    assert_eq!(is(&hand, "opacity"), Some("noise".into()));
    // The end of a wire to another input, in one step.
    let to = hand.at("input:surface.roughness");
    hand.drag(hand.at("input:surface.metal"), to);
    assert_eq!(is(&hand, "metal"), None);
    assert_eq!(is(&hand, "roughness"), Some("noise".into()));
    act(&mut hand.editor, "undo", json!({}));
    assert_eq!(is(&hand, "metal"), Some("noise".into()));
    hand.frame(None, ButtonState::default());
    // Off, onto nothing.
    let from = hand.at("input:surface.metal");
    hand.drag(from, Vec2::new(from.x - 60.0, 870.0));
    assert_eq!(is(&hand, "metal"), None);

    // A block, which is selected first.
    let at = hand.at("block:noise");
    let was = graph(&hand.editor).nodes["noise"].at.unwrap();
    hand.drag(at, Vec2::new(at.x + 40.0, at.y - 30.0));
    let is = graph(&hand.editor).nodes["noise"].at.unwrap();
    assert!(is[0] > was[0] && is[1] < was[1], "{was:?} to {is:?}");
    let now = hand.at("block:noise");
    assert!(
        (now.x - at.x - 40.0).abs() < 1.5,
        "it went along with the pointer"
    );
    act(&mut hand.editor, "undo", json!({}));
    assert_eq!(graph(&hand.editor).nodes["noise"].at, Some(was));
    hand.frame(None, ButtonState::default());

    // A box around all of them, and the Delete key, which keeps the ends.
    let area = hand.bench.part("blocks").unwrap();
    let corner = Vec2::new(area.x + 3.0, area.y + 3.0);
    let other = Vec2::new(area.x + area.width - 3.0, area.y + area.height - 3.0);
    hand.drag(corner, other);
    let on = |hand: &Hand| {
        let (blocks, _) = panel(&hand.editor);
        blocks.blocks.iter().filter(|b| b.on).count()
    };
    assert_eq!(on(&hand), 3);
    act(
        &mut hand.editor,
        "graph.select",
        json!({"nodes": ["noise"]}),
    );
    hand.bench.shortcut(&mut hand.editor, "delete");
    assert!(!graph(&hand.editor).nodes.contains_key("noise"));
    assert_eq!(hand.editor.scene().nodes.len(), 1, "no node of the scene");
}

#[test]
fn the_view_is_moved_and_zoomed() {
    let dir = tempfile::tempdir().unwrap();
    let mut hand = Hand::new(started(dir.path()));
    let at = hand.at("block:paint");
    let scroll = UiInput {
        pointer: Some(at),
        scroll: Vec2::new(0.0, 2.0),
        ..UiInput::default()
    };
    let size = hand.bench.part("block:paint").unwrap();
    hand.input(&scroll);
    hand.frame(Some(at), ButtonState::default());
    let larger = hand.bench.part("block:paint").unwrap();
    assert!(larger.width > size.width * 1.2);
    let now = hand.at("block:paint");
    assert!((now.x - at.x).abs() < 2.0, "it stays under the pointer");
    // With the middle button.
    let state = |down, pressed| ButtonState {
        down,
        pressed,
        released: false,
    };
    for (x, state) in [(0.0, state(true, true)), (50.0, state(true, false))] {
        let input = UiInput {
            pointer: Some(Vec2::new(at.x + x, at.y)),
            modifiers: Modifiers::default(),
            ..UiInput::default()
        };
        hand.input(&input.with_button(PointerButton::Middle, state));
    }
    hand.frame(None, ButtonState::default());
    let moved = hand.at("block:paint");
    assert!((moved.x - now.x - 50.0).abs() < 2.0);
    act(&mut hand.editor, "graph.view", json!({"all": true}));
    hand.frame(None, ButtonState::default());
    let again = hand.bench.part("block:paint").unwrap();
    assert!((again.x - size.x).abs() < 1.0 && (again.width - size.width).abs() < 1.0);
}
