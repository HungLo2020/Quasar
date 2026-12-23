//! Arranging a scene: adding ready-made things, the order of the tree,
//! names and copies, by action and by hand.
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, Editor, OpenSchema, kinds};
use quasar_scene::{Node, Scene};
use quasar_ui::{ButtonState, Modifiers, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::{Value, json};
use std::sync::Arc;

fn scene(nodes: &[(&str, Option<&str>)]) -> Scene {
    let mut scene = Scene::new("level");
    for (i, (id, parent)) in nodes.iter().enumerate() {
        let place = json!({"translation": [i, 0.0, 0.0]});
        scene.nodes.push(Node {
            id: (*id).into(),
            parent: parent.map(str::to_owned),
            components: [("Transform".to_owned(), place)].into(),
            ..Node::default()
        });
    }
    scene
}

const LEVEL: [(&str, Option<&str>); 6] = [
    ("room", None),
    ("table", Some("room")),
    ("cup", Some("table")),
    ("chair", Some("room")),
    ("yard", None),
    ("coin1", None),
];

fn level() -> Editor {
    Editor::new(scene(&LEVEL), Arc::new(OpenSchema), ".").unwrap()
}

fn act(editor: &mut Editor, action: &str, args: Value) -> Result<Value, String> {
    editor.perform(ActionRequest::new(action, args))
}

fn order(editor: &Editor) -> String {
    let nodes = editor.scene().nodes.iter();
    let nodes = nodes.map(|n| match &n.parent {
        Some(parent) => format!("{parent}/{}", n.id),
        None => n.id.clone(),
    });
    nodes.collect::<Vec<_>>().join(" ")
}

fn world(editor: &Editor, id: &str) -> [f32; 3] {
    let world = quasar_editor::xform::world_transforms(editor.scene());
    world[id].translation.map(|v| (v * 1000.0).round() / 1000.0)
}

#[test]
fn nodes_move_in_the_tree_and_stay_in_the_world() {
    let mut e = level();
    let start = order(&e);
    let cup = world(&e, "cup");
    // The table goes before the room, and the cup with it.
    let args = json!({"ids": ["table"], "parent": null, "before": "room"});
    act(&mut e, "node.reparent", args).unwrap();
    assert_eq!(
        order(&e),
        "table table/cup room room/chair yard coin1",
        "a node moves with what is in it"
    );
    assert_eq!(world(&e, "cup"), cup);
    // Last in the yard, which is turned and bigger.
    let args = json!({"op": "set_component", "id": "yard", "component": "Transform",
        "value": {"translation": [0.0, 1.0, 0.0], "rotation": [0.0, 0.6, 0.0, 0.8], "scale": [2.0, 2.0, 2.0]}});
    act(&mut e, "edit", args).unwrap();
    let args = json!({"ids": ["table", "room"], "parent": "yard"});
    act(&mut e, "node.reparent", args).unwrap();
    assert_eq!(
        order(&e),
        "yard yard/table table/cup yard/room room/chair coin1"
    );
    assert_eq!(world(&e, "cup"), cup);
    // As it is, on request.
    let own = e.scene().get("table:Transform").cloned();
    let args = json!({"ids": ["table"], "parent": null, "keep_local": true});
    act(&mut e, "node.reparent", args).unwrap();
    assert_eq!(e.scene().get("table:Transform").cloned(), own);
    assert!(order(&e).ends_with("coin1 table table/cup"));
    // Not into itself.
    let args = json!({"ids": ["table"], "parent": "cup"});
    let refused = act(&mut e, "node.reparent", args).unwrap_err();
    assert!(refused.contains("into itself"), "{refused}");
    for _ in 0..4 {
        act(&mut e, "undo", json!({})).unwrap();
    }
    assert_eq!(order(&e), start);
}

#[test]
fn copies_are_named_and_placed_like_the_originals() {
    let mut e = level();
    let args = json!({"ids": ["table", "coin1"]});
    let r = act(&mut e, "node.duplicate", args.clone()).unwrap();
    assert_eq!(r["ids"], json!(["table2", "coin"]));
    act(&mut e, "undo", json!({})).unwrap();
    // A copy goes to another scene, at the same place in the world.
    let copied = act(&mut e, "node.copy", args).unwrap();
    assert_eq!(copied["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(copied["nodes"][0]["parent"], Value::Null);
    let mut other = Editor::new(scene(&[("cup", None)]), Arc::new(OpenSchema), ".").unwrap();
    let r = act(&mut other, "node.paste", copied).unwrap();
    assert_eq!(r["ids"], json!(["table", "coin1"]));
    assert_eq!(order(&other), "cup table table/cup2 coin1");
    assert_eq!(world(&other, "cup2"), world(&e, "cup"));
    // Beside what is selected, which is in the room.
    act(&mut e, "select", json!({"ids": ["chair"]})).unwrap();
    act(&mut e, "node.paste", json!({})).unwrap();
    assert!(order(&e).ends_with("room/table2 table2/cup2 room/coin"));
    assert_eq!(world(&e, "cup2"), world(&e, "cup"));
    let nothing = act(&mut other, "node.paste", json!({})).unwrap_err();
    assert!(nothing.contains("copy a node first"), "{nothing}");
}

#[test]
fn a_new_name_reaches_everything_that_knows_the_node() {
    let mut e = level();
    act(
        &mut e,
        "node.hide",
        json!({"ids": ["table"], "hidden": true}),
    )
    .unwrap();
    let args = json!({"op": "set_component", "id": "yard", "component": "Opens", "value": {"with": ["table"]}});
    act(&mut e, "edit", args).unwrap();
    act(&mut e, "select", json!({"ids": ["yard", "table"]})).unwrap();
    let r = act(&mut e, "node.rename", json!({"id": "table", "to": "desk"})).unwrap();
    assert_eq!(r["mentions"], json!(["yard:Opens.with.0"]));
    assert_eq!(order(&e), "room room/desk desk/cup room/chair yard coin1");
    assert_eq!(e.state().selection, ["yard", "desk"]);
    assert_eq!(e.state().hidden, ["desk"]);
    let taken = act(&mut e, "node.rename", json!({"id": "desk", "to": "cup"}));
    assert!(taken.unwrap_err().contains("cup"));
    act(&mut e, "undo", json!({})).unwrap();
    assert!(order(&e).contains("table/cup"));
}

#[test]
fn ready_made_things_stand_where_they_are_put() {
    let mut e = level();
    let r = act(&mut e, "node.kinds", json!({})).unwrap();
    assert_eq!(r["kinds"].as_array().unwrap().len(), kinds::KINDS.len());
    for kind in kinds::KINDS {
        let args = json!({"kind": kind.id, "at": [5.0, 2.0, 0.0]});
        let r = act(&mut e, "node.add", args).unwrap();
        assert_eq!(e.state().selection, [r["id"].as_str().unwrap()]);
    }
    assert_eq!(world(&e, "crate"), [5.0, 2.5, 0.0]);
    assert_eq!(world(&e, "wall"), [5.0, 3.25, 0.0]);
    let args = json!({"kind": "crate", "parent": "cup", "at": [5.0, 2.0, 0.0]});
    act(&mut e, "node.add", args).unwrap();
    assert_eq!(world(&e, "crate2"), [5.0, 2.5, 0.0]);
    // A character stands on its feet, and its body is a node in it.
    let add = json!({"kind": "character", "id": "hero", "at": [1, 0, 1]});
    act(&mut e, "node.add", add).unwrap();
    assert_eq!(world(&e, "hero"), [1.0, 0.0, 1.0]);
    assert_eq!(world(&e, "body2"), [1.0, 0.9, 1.0]);
    // There is realistic light by now, where 1 is a candle.
    act(&mut e, "node.add", json!({"kind": "lamp", "id": "bright"})).unwrap();
    let bright = |id: &str| {
        let light = e.scene().node(id).unwrap().components["Light"].clone();
        light["intensity"].as_f64()
    };
    assert_eq!(bright("bright"), Some(10.0));
    assert_ne!(bright("lamp"), Some(10.0));
    let unknown = act(&mut e, "node.add", json!({"kind": "dragon"})).unwrap_err();
    assert!(unknown.contains("cube, ball"), "{unknown}");
}

/// Somebody at the window.
struct Hand {
    bench: Workbench,
    editor: Editor,
    modifiers: Modifiers,
}

impl Hand {
    fn new() -> Self {
        let mut hand = Self {
            bench: Workbench::default(),
            editor: level(),
            modifiers: Modifiers::default(),
        };
        hand.frame(UiInput::default());
        hand
    }

    fn frame(&mut self, input: UiInput) {
        let screen = Rect::new(0.0, 0.0, 1600.0, 960.0);
        let input = input.with_modifiers(self.modifiers);
        let (editor, measure) = (&mut self.editor, &MonospaceMeasure);
        let out = self.bench.update(editor, &input, screen, 1.0, measure, 1.0);
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    fn pointer(&mut self, at: Vec2, button: PointerButton, down: bool, now: bool) {
        let state = ButtonState {
            down,
            pressed: down && now,
            released: !down && now,
        };
        let input = UiInput {
            pointer: Some(at),
            ..UiInput::default()
        };
        self.frame(input.with_button(button, state));
    }

    fn drag(&mut self, from: Vec2, to: Vec2) {
        self.pointer(from, PointerButton::Primary, false, false);
        self.pointer(from, PointerButton::Primary, true, true);
        self.pointer(to, PointerButton::Primary, true, false);
        self.pointer(to, PointerButton::Primary, false, true);
    }

    fn click(&mut self, at: Vec2) {
        self.drag(at, at);
    }

    fn row(&self, id: &str) -> Vec2 {
        self.bench.tree_row_point(id).unwrap()
    }

    fn type_text(&mut self, text: &str) {
        self.frame(UiInput {
            text: text.into(),
            ..UiInput::default()
        });
    }

    fn enter(&mut self) {
        self.frame(UiInput {
            activate: true,
            ..UiInput::default()
        });
    }

    fn chord(&mut self, chord: &str) {
        let out = self.bench.shortcut(&mut self.editor, chord);
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
        self.frame(UiInput::default());
    }

    fn selection(&self) -> Vec<&str> {
        let ids = self.editor.state().selection.iter();
        ids.map(String::as_str).collect()
    }
}

#[test]
fn rows_are_dragged_to_another_place() {
    let mut hand = Hand::new();
    let height = hand.row("table").y - hand.row("room").y;
    // Onto a row: into it.
    hand.drag(hand.row("coin1"), hand.row("yard"));
    assert!(order(&hand.editor).ends_with("yard yard/coin1"));
    // Between two rows: before the lower one.
    let edge = hand.row("chair") - Vec2::new(0.0, height * 0.45);
    hand.drag(hand.row("coin1"), edge);
    assert!(order(&hand.editor).contains("room/coin1 room/chair"));
    // Below them all: the end of the top level.
    let below = hand.row("yard") + Vec2::new(0.0, height * 5.0);
    hand.drag(hand.row("coin1"), below);
    assert!(order(&hand.editor).ends_with("yard coin1"));
    // Into itself is no place, and what is outside the tree neither.
    let before = order(&hand.editor);
    hand.drag(hand.row("room"), hand.row("cup"));
    hand.drag(hand.row("room"), Vec2::new(800.0, 400.0));
    assert_eq!(order(&hand.editor), before);
}

#[test]
fn rows_are_folded_and_selected() {
    let mut hand = Hand::new();
    hand.click(hand.row("table"));
    hand.modifiers.shift = true;
    hand.click(hand.row("yard"));
    assert_eq!(hand.selection(), ["yard", "chair", "cup", "table"]);
    hand.modifiers = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    hand.click(hand.row("cup"));
    assert_eq!(hand.selection(), ["yard", "chair", "table"]);
    // Several are dragged by one of them, and a click selects that one.
    hand.modifiers = Modifiers::default();
    hand.click(hand.row("chair"));
    assert_eq!(hand.selection(), ["chair"]);
    // The arrow folds without selecting.
    let tree = hand.bench.part("tree").unwrap();
    let arrow = Vec2::new(tree.x + 12.0, hand.row("room").y);
    hand.click(arrow);
    assert!(hand.bench.tree_row_point("table").is_none());
    assert_eq!(hand.selection(), ["chair"]);
    // A right click selects what it is on and opens the menu there.
    let yard = hand.row("yard");
    hand.pointer(yard, PointerButton::Secondary, true, true);
    hand.pointer(yard, PointerButton::Secondary, false, true);
    assert_eq!(hand.selection(), ["yard"]);
    let hide = hand.bench.menu_item_point("Hide").unwrap();
    assert!(hand.bench.menu_item_point("Show").is_none());
    hand.click(hide);
    assert_eq!(hand.editor.state().hidden, ["yard"]);
}

#[test]
fn the_tree_scrolls_to_what_is_selected() {
    let mut hand = Hand::new();
    for i in 0..80 {
        let add = json!({"id": format!("post{i}")});
        act(&mut hand.editor, "node.create", add).unwrap();
    }
    for id in ["post70", "room", "post40"] {
        let select = json!({"ids": [id]});
        act(&mut hand.editor, "select", select).unwrap();
        hand.frame(UiInput::default());
        let row = hand.row(id);
        let tree = hand.bench.part("tree").unwrap();
        assert!(tree.contains(row), "{id} at {row:?} in {tree:?}");
    }
}

#[test]
fn keys_copy_rename_and_add() {
    let mut hand = Hand::new();
    hand.click(hand.row("table"));
    hand.chord("ctrl+c");
    hand.chord("ctrl+v");
    assert_eq!(hand.selection(), ["table2"]);
    // The name is typed over the old one.
    hand.chord("f2");
    hand.type_text("desk");
    hand.enter();
    assert_eq!(hand.selection(), ["desk"]);
    // The keyboard is the tree's again.
    let ui = hand.bench.ui();
    let mut entries = ui.layout_entries().iter();
    let focused = entries.find(|e| Some(e.id) == ui.focused()).map(|e| e.rect);
    assert_eq!(focused, hand.bench.part("tree"));
    hand.chord("ctrl+x");
    assert!(hand.editor.scene().node("desk").is_none());
    // Escape keeps the name.
    hand.click(hand.row("yard"));
    hand.chord("f2");
    hand.type_text("garden");
    hand.chord("escape");
    assert!(hand.editor.scene().node("yard").is_some());
    // A click elsewhere ends it as Enter does.
    hand.chord("f2");
    hand.type_text("garden");
    hand.click(hand.row("room"));
    assert!(hand.editor.scene().node("garden").is_some());
    assert!(hand.bench.part("input:node_id").is_none());
    assert_eq!(hand.selection(), ["room"]);
    hand.chord("ctrl+z");
    hand.chord("ctrl+z");
    // So does the row going away.
    hand.click(hand.row("cup"));
    hand.chord("f2");
    act(&mut hand.editor, "filter.set", json!({"text": "yard"})).unwrap();
    hand.frame(UiInput::default());
    act(&mut hand.editor, "filter.set", json!({"text": "room"})).unwrap();
    hand.frame(UiInput::default());
    assert!(hand.bench.part("input:node_id").is_none());
    act(&mut hand.editor, "filter.set", json!({"text": ""})).unwrap();
    hand.frame(UiInput::default());
    hand.chord("delete");
    assert!(hand.editor.scene().node("cup").is_none(), "keys work again");
    // The list of things: search, the arrow keys and Enter.
    hand.chord("shift+a");
    hand.type_text("light");
    hand.chord("down");
    hand.enter();
    assert_eq!(hand.selection(), ["spotlight"], "after the realistic light");
    assert!(!hand.bench.add_open());
    // Buttons go into the menu that is selected, and next to each other.
    for name in ["menu", "button", "button"] {
        hand.chord("shift+a");
        hand.type_text(name);
        hand.enter();
    }
    let parent = |id: &str| hand.editor.scene().node(id).unwrap().parent.clone();
    assert_eq!(parent("button").as_deref(), Some("menu"));
    assert_eq!(parent("button2").as_deref(), Some("menu"));
    assert_eq!(parent("menu"), None);
}
