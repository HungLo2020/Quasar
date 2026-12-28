//! Making behaviour trees, by action and by hand, and seeing what they do.
use quasar_components::{AssetRoot, BehaviourTree, ComponentsPlugin, Transform};
use quasar_ecs::prelude::*;
use quasar_editor::plugin::{PanelItem, PanelTreeRow, RowTone};
use quasar_editor::tools::GameApp;
use quasar_editor::tools::trees::{TreeDoc, TreesPlugin};
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_runtime::App;
use quasar_scene::{Node, Scene};
use quasar_systems::behaviour_trees::{
    Act, BehaviourTreeAppExt, BehaviourTreePlugin, BehaviourTrees, Fact, Outcome,
};
use quasar_ui::{ButtonState, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const DOG: &str = r#"{"kind": "selector", "of": [
  {"kind": "when", "if": [{"fact": {"Near": {"what": "cat"}}, "below": 5}],
   "then": {"kind": "do", "action": {"Run": {"speed": 4}}}},
  {"kind": "do", "action": "Sleep"}
]}"#;

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Run {
    speed: f32,
    to: [f32; 2],
}

#[derive(Default, Serialize, Deserialize)]
struct Sleep;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Near {
    what: String,
}

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, BehaviourTreePlugin))
        .add_action::<Run, _, _>(|run: In<Act<Run>>| match run.speed > 0.0 {
            true => Outcome::Running,
            false => Outcome::Failed,
        })
        .add_action::<Sleep, _, _>(|_: In<Act<Sleep>>| Outcome::Running)
        .add_fact::<Near, _, _>(|near: In<Fact<Near>>| f32::from(near.what == "cat"));
    app
}

fn editor(root: &Path) -> Editor {
    std::fs::write(root.join("dog.tree.json"), DOG).unwrap();
    let mut schema = DataSchema::default();
    for (name, value) in [
        ("Transform", json!(Transform::default())),
        ("BehaviourTree", json!(BehaviourTree::default())),
    ] {
        schema.components.insert(name.into(), value);
    }
    let mut scene = Scene::new("farm");
    for (id, file) in [("dog", "dog.tree.json"), ("cat", "")] {
        let node = json!({"id": id, "components": {"BehaviourTree": {"file": file}}});
        scene
            .nodes
            .push(serde_json::from_value::<Node>(node).unwrap());
    }
    let mut editor = Editor::new(scene, Arc::new(schema), root).unwrap();
    editor.set_extension(GameApp(Arc::new(game)));
    editor.add_plugin(TreesPlugin).unwrap();
    editor
}

#[track_caller]
fn act(e: &mut Editor, name: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(name, args.clone()))
        .unwrap_or_else(|err| panic!("{name} {args}: {err}"))
}

fn refused(e: &mut Editor, name: &str, args: Value) -> String {
    e.perform(ActionRequest::new(name, args)).unwrap_err()
}

/// The labels of all nodes, each with a space for every level.
fn nodes(e: &mut Editor) -> Vec<String> {
    let about = act(e, "tree.describe", json!({}));
    assert_eq!(about["problem"], Value::Null);
    let nodes = about["nodes"].as_array().unwrap().iter();
    let line = |n: &Value| {
        let depth = n["depth"].as_u64().unwrap() as usize;
        " ".repeat(depth) + n["label"].as_str().unwrap()
    };
    nodes.map(line).collect()
}

fn rows(e: &Editor) -> Vec<PanelTreeRow> {
    fn find(items: Vec<PanelItem>) -> Option<Vec<PanelTreeRow>> {
        items.into_iter().find_map(|item| match item {
            PanelItem::Tree(tree) => Some(tree.rows),
            PanelItem::Grid { items, .. } | PanelItem::Column(items) => find(items),
            _ => None,
        })
    }
    let panel = e.plugins().panel("Behaviour").unwrap();
    find((panel.build)(e)).unwrap()
}

#[test]
fn a_tree_is_made_by_action_and_runs_in_a_game() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(
        &mut e,
        "tree.new",
        json!({"path": "trees/cat", "node": "cat"}),
    );
    assert_eq!(
        e.scene().get("cat:BehaviourTree.file"),
        Some(&json!("trees/cat.tree.json"))
    );
    act(&mut e, "doc.open", json!({"path": "trees/cat.tree.json"}));
    act(&mut e, "tree.add", json!({"kind": "do", "action": "Run"}));
    act(
        &mut e,
        "tree.set",
        json!({"field": "action.speed", "value": 3}),
    );
    act(&mut e, "tree.wrap", json!({"kind": "when"}));
    act(
        &mut e,
        "tree.set",
        json!({"field": "if.0.fact.what", "value": "dog"}),
    );
    act(
        &mut e,
        "tree.set",
        json!({"field": "if.0.below", "value": 0.5}),
    );
    act(&mut e, "tree.add", json!({"node": 0, "kind": "utility"}));
    act(&mut e, "tree.add", json!({"kind": "do", "action": "Sleep"}));
    act(&mut e, "tree.fact.add", json!({"node": 4}));
    act(
        &mut e,
        "tree.set",
        json!({"node": 4, "field": "score.0.curve", "value": "logistic"}),
    );
    assert_eq!(
        nodes(&mut e),
        [
            "selector",
            " when Near (what dog) < 0.5",
            "  Run (speed 3, to [0, 0])",
            " utility",
            "  choice by Near",
            "   Sleep",
        ]
    );
    act(&mut e, "undo", json!({}));
    act(&mut e, "undo", json!({}));
    assert_eq!(nodes(&mut e)[4], "  choice");
    act(&mut e, "tree.unwrap", json!({"node": 3}));
    assert_eq!(nodes(&mut e)[3], " Sleep");
    act(&mut e, "doc.save", json!({}));

    let mut app = game();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.world_mut()
        .spawn(BehaviourTree::new("trees/cat.tree.json"));
    app.run_ticks(2);
    let mut all = (app.world_mut()).query::<&quasar_systems::behaviour_trees::BehaviourTreeState>();
    let state = all.single(app.world()).unwrap();
    assert_eq!(state.running().collect::<Vec<_>>(), ["Run"]);
    let trees = app.world().resource::<BehaviourTrees>();
    assert_eq!(trees.problems().next(), None);
}

#[test]
fn mistakes_are_refused_and_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(&mut e, "doc.open", json!({"path": "dog.tree.json"}));
    let before = nodes(&mut e);
    for (action, args, why) in [
        ("tree.select", json!({"node": 9}), "there is no node 9"),
        ("tree.add", json!({"kind": "dance"}), "dance"),
        (
            "tree.add",
            json!({"kind": "do", "action": "Fly"}),
            "no action 'Fly'",
        ),
        ("tree.move", json!({"node": 1, "into": 2}), ""),
        (
            "tree.set",
            json!({"node": 1, "field": "if.0.below", "value": "far"}),
            "not a number",
        ),
        (
            "tree.set",
            json!({"node": 2, "field": "action.speed", "value": "fast"}),
            "Run",
        ),
        ("tree.fact.add", json!({"node": 0}), "has no facts"),
        ("tree.fact.remove", json!({"node": 1, "at": 3}), "no fact 3"),
        (
            "tree.new",
            json!({"path": "dog.tree.json"}),
            "there already",
        ),
    ] {
        let said = refused(&mut e, action, args.clone());
        assert!(said.contains(why), "{action} {args}: {said}");
    }
    assert_eq!(nodes(&mut e), before);
}

/// The panel, with a mouse.
struct Hand {
    bench: Workbench,
    editor: Editor,
}

impl Hand {
    fn frame(&mut self, at: Option<Vec2>, down: bool, pressed: bool, released: bool) {
        let input = UiInput {
            pointer: at,
            ..UiInput::default()
        };
        let state = ButtonState {
            down,
            pressed,
            released,
        };
        let input = input.with_button(PointerButton::Primary, state);
        let screen = Rect::new(0.0, 0.0, 1600.0, 1300.0);
        let measure = &MonospaceMeasure;
        let out = (self.bench).update(&mut self.editor, &input, screen, 1.0, measure, 0.05);
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    /// `part` is 0 at the top of the row and 1 at its bottom.
    fn row(&self, row: usize, part: f32) -> Vec2 {
        let all = self.bench.part("branches").expect("the tree is shown");
        let height = all.height / rows(&self.editor).len() as f32;
        Vec2::new(all.x + 60.0, all.y + height * (row as f32 + part))
    }

    fn drag(&mut self, from: Vec2, to: Vec2) {
        self.frame(Some(from), false, false, false);
        self.frame(Some(from), true, true, false);
        for part in [0.3, 0.7, 1.0] {
            let at = |a: f32, b: f32| a + (b - a) * part;
            let at = Vec2::new(at(from.x, to.x), at(from.y, to.y));
            self.frame(Some(at), true, false, false);
        }
        self.frame(Some(to), false, false, true);
        self.frame(Some(to), false, false, false);
    }
}

#[test]
fn nodes_are_selected_and_dragged_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = editor(dir.path());
    act(&mut editor, "select", json!({"ids": ["dog"]}));
    let mut hand = Hand {
        bench: Workbench::default(),
        editor,
    };
    hand.frame(None, false, false, false);
    // The inspector opens the tree in the panel.
    let edit = hand.bench.part("button:Edit tree").unwrap();
    let edit = Vec2::new(edit.x + 5.0, edit.y + 5.0);
    hand.drag(edit, edit);
    for _ in 0..12 {
        hand.frame(None, false, false, false);
    }
    let at = hand.row(2, 0.5);
    hand.drag(at, at);
    assert_eq!(hand.editor.state().tools["tree"]["node"], 2);
    // `Sleep` goes before `Run` in the `when`, which has room for one: refused by
    // the panel. Before the `when` it can go.
    let sleep = hand.row(3, 0.5);
    let into = hand.row(1, 0.5);
    hand.drag(sleep, into);
    assert_eq!(nodes(&mut hand.editor)[3], " Sleep");
    let above = hand.row(1, 0.05);
    hand.drag(sleep, above);
    assert_eq!(nodes(&mut hand.editor)[1], " Sleep");
    assert!(rows(&hand.editor)[1].on);
    let doc = hand.editor.documents().get_as::<TreeDoc>("dog.tree.json");
    assert_eq!(doc.unwrap().tree["of"][0]["action"], "Sleep");
    act(&mut hand.editor, "undo", json!({}));
    assert_eq!(nodes(&mut hand.editor)[3], " Sleep");
    assert!(rows(&hand.editor).iter().all(|r| r.tone == RowTone::Usual));
}
