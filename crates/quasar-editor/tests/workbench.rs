//! A person driving the workbench (pointer and keys only) and the
//! same requests replayed as an action script end with the same scene and
//! editor state.
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, DataSchema, Editor, SharedSchema, ViewMode};
use quasar_scene::Scene;
use quasar_ui::{ButtonState, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::json;
use std::sync::Arc;

fn schema() -> SharedSchema {
    let mut s = DataSchema::default();
    s.components.insert(
        "Transform".into(),
        json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
    );
    s.components.insert("Spin".into(), json!({"speed": 1.0}));
    Arc::new(s)
}

fn editor() -> Editor {
    Editor::new(Scene::new("level"), schema(), ".").unwrap()
}

struct Person {
    bench: Workbench,
    editor: Editor,
    screen: Rect,
    performed: Vec<ActionRequest>,
    /// Actions that a key may ask for in vain.
    refusable: &'static [&'static str],
}

impl Person {
    fn new() -> Self {
        Self::with(editor())
    }

    fn with(editor: Editor) -> Self {
        let mut p = Self {
            bench: Workbench::default(),
            editor,
            screen: Rect::new(0.0, 0.0, 1600.0, 960.0),
            performed: Vec::new(),
            refusable: &[],
        };
        p.frame(UiInput::default());
        p
    }

    fn frame(&mut self, input: UiInput) {
        let out = self.bench.update(
            &mut self.editor,
            &input,
            self.screen,
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
        );
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
            self.performed.push(request);
        }
    }

    /// Lets the double-click time pass.
    fn wait(&mut self) {
        for _ in 0..60 {
            self.frame(UiInput::default());
        }
    }

    fn at(&self, part: &str) -> Vec2 {
        let r = self
            .bench
            .part(part)
            .unwrap_or_else(|| panic!("{part} is not on screen"));
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    fn press(&mut self, at: Vec2, button: PointerButton) {
        let down = ButtonState {
            down: true,
            pressed: true,
            released: false,
        };
        self.frame(UiInput {
            pointer: Some(at),
            ..UiInput::default()
        });
        self.frame(
            UiInput {
                pointer: Some(at),
                ..UiInput::default()
            }
            .with_button(button, down),
        );
    }

    fn release(&mut self, at: Vec2, button: PointerButton) {
        let up = ButtonState {
            down: false,
            pressed: false,
            released: true,
        };
        self.frame(
            UiInput {
                pointer: Some(at),
                ..UiInput::default()
            }
            .with_button(button, up),
        );
        self.frame(UiInput {
            pointer: Some(at),
            ..UiInput::default()
        });
    }

    fn click_at(&mut self, at: Vec2) {
        self.press(at, PointerButton::Primary);
        self.release(at, PointerButton::Primary);
    }

    fn click(&mut self, part: &str) {
        let at = self.at(part);
        self.click_at(at);
    }

    fn drag(&mut self, from: Vec2, to: Vec2, button: PointerButton) {
        self.press(from, button);
        let held = ButtonState {
            down: true,
            pressed: false,
            released: false,
        };
        for k in 1..=4 {
            let t = k as f32 / 4.0;
            let p = Vec2::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
            self.frame(
                UiInput {
                    pointer: Some(p),
                    ..UiInput::default()
                }
                .with_button(button, held),
            );
        }
        self.release(to, button);
    }

    fn type_into(&mut self, part: &str, text: &str) {
        self.click(part);
        self.frame(UiInput {
            select_all: true,
            ..UiInput::default()
        });
        self.frame(UiInput {
            text: text.to_owned(),
            ..UiInput::default()
        });
        self.frame(UiInput {
            activate: true,
            ..UiInput::default()
        });
    }

    fn key(&mut self, chord: &str) {
        let out = self.bench.shortcut(&mut self.editor, chord);
        for (request, result) in out.performed {
            let refusable = self.refusable.contains(&request.action.as_str());
            assert!(
                result.is_ok() || refusable,
                "{request:?} refused: {result:?}"
            );
            self.performed.push(request);
        }
        self.frame(UiInput::default());
    }

    /// Adds an empty node from the list of things to add, and names it.
    fn add_node(&mut self, id: &str, inside: Option<&str>) {
        match inside {
            None => self.click("button:Add"),
            Some(parent) => {
                let row = self.bench.tree_row_point(parent).unwrap();
                self.press(row, PointerButton::Secondary);
                self.release(row, PointerButton::Secondary);
                let item = self.bench.menu_item_point("Add inside...").unwrap();
                self.click_at(item);
            }
        }
        assert!(self.bench.add_open());
        self.type_into("input:add", "empty");
        assert!(!self.bench.add_open());
        self.key("f2");
        self.type_into("input:node_id", id);
        assert_eq!(self.editor.state().primary(), Some(id));
    }

    fn select_row(&mut self, id: &str) {
        let at = self.bench.tree_row_point(id).unwrap();
        self.click_at(at);
        assert_eq!(self.editor.state().primary(), Some(id));
    }

    /// Where a node's marker is on screen.
    fn marker(&self, id: &str) -> Vec2 {
        let view = self.bench.view(&self.editor).unwrap();
        let world = self.bench.world(&self.editor);
        let p = view.project(world[id].translation).unwrap();
        Vec2::new(p[0], p[1])
    }
}

#[test]
fn clicks_and_scripts_agree() {
    let mut p = Person::new();
    // Two nodes, the second a child of the first.
    p.add_node("spinner", None);
    p.add_node("coin", Some("spinner"));
    assert_eq!(
        p.editor.scene().node("coin").unwrap().parent.as_deref(),
        Some("spinner")
    );
    // A component from the inspector, and a field typed into it.
    p.click("button:Add component");
    // The button opens a list of components to search; choose Spin.
    assert!(p.editor.scene().get("coin:Spin.speed").is_none());
    p.type_into("input:add", "spi");
    assert_eq!(p.editor.scene().get("coin:Spin.speed"), Some(&json!(1.0)));
    p.type_into("field:coin:Spin.speed", "2.5");
    assert_eq!(p.editor.scene().get("coin:Spin.speed"), Some(&json!(2.5)));
    // In 2D, drag the coin's gizmo along X by about two units.
    p.click("button:2D");
    assert_eq!(p.editor.state().camera.mode, ViewMode::TwoD);
    p.select_row("coin");
    let o = p.marker("coin");
    let view = p.bench.view(&p.editor).unwrap();
    let px = view.pixels_per_unit([0.0; 3]);
    let handle = Vec2::new(o.x + 60.0, o.y);
    p.drag(
        handle,
        Vec2::new(handle.x + 2.0 * px, handle.y + 5.0),
        PointerButton::Primary,
    );
    let x = p.editor.scene().get("coin:Transform.translation").unwrap()[0]
        .as_f64()
        .unwrap();
    assert!((x - 2.0).abs() < 0.05, "dragged to {x}");
    // One action for the whole drag.
    assert_eq!(
        p.performed
            .iter()
            .filter(|r| r.action == "transform.translate")
            .count(),
        1
    );
    // Clicking empty space clears the selection; clicking the marker
    // selects again.
    let empty = Vec2::new(o.x - 150.0, o.y + 150.0);
    p.click_at(empty);
    assert!(p.editor.state().selection.is_empty());
    let m = p.marker("coin");
    p.click_at(m);
    assert_eq!(p.editor.state().primary(), Some("coin"));
    // Pan the camera with the middle button: one camera action.
    let before = p.editor.state().camera;
    p.drag(
        empty,
        Vec2::new(empty.x + 40.0, empty.y),
        PointerButton::Middle,
    );
    assert_ne!(p.editor.state().camera.target, before.target);
    // Shortcuts: rotate mode, then undo the translate and redo it.
    p.key("e");
    p.key("ctrl+z");
    p.key("ctrl+shift+z");
    // The console runs typed actions.
    p.type_into("input:console", "camera.zoom factor=0.5");
    // A splitter drag sets the layout once.
    let s = p.at("splitter:0");
    p.drag(s, Vec2::new(s.x + 80.0, s.y), PointerButton::Primary);
    assert_eq!(
        p.performed
            .iter()
            .filter(|r| r.action == "layout.set")
            .count(),
        1
    );
    // A tab click activates the History panel.
    p.click("tab:History");
    assert!(p.bench.dock().content_of("History").is_some());

    // The same requests as a script on a fresh editor.
    let script: String = p
        .performed
        .iter()
        .map(|r| serde_json::to_string(r).unwrap() + "\n")
        .collect();
    let mut replay = editor();
    for r in ActionRequest::parse_lines(&script).unwrap() {
        replay.perform(r).unwrap();
    }
    assert_eq!(replay.scene().to_text(), p.editor.scene().to_text());
    assert_eq!(replay.state(), p.editor.state());
}

#[test]
fn the_window_and_the_command_line_write_the_same_level() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
    let assets = fixture.join("assets");
    let schema_file = fixture.join("schema.json");
    let schema = std::fs::read_to_string(&schema_file).unwrap();
    let schema = DataSchema::from_json(&schema).unwrap();
    let empty = Scene::new("fixture");
    let mut p = Person::with(Editor::new(empty.clone(), Arc::new(schema), &assets).unwrap());
    p.add_node("arena", None);
    p.add_node("lamp", Some("arena"));
    p.click("button:Add component");
    p.type_into("input:add", "light");
    p.type_into("field:lamp:Light.range", "14.5");
    p.click("asset:props");
    p.click("asset:props");
    let (from, to) = (p.at("asset:props/crate.scene.json"), p.at("viewport"));
    p.drag(from, to, PointerButton::Primary);
    let commands = p.editor.session().history();
    let made = p.editor.scene().clone();

    // Back to nothing step by step, and forth again.
    let mut before = made.clone();
    while p.editor.scene() != &empty {
        p.key("ctrl+z");
        assert_ne!(p.editor.scene(), &before);
        before = p.editor.scene().clone();
    }
    while p.editor.session().history().len() < commands.len() {
        p.key("ctrl+shift+z");
        assert_ne!(p.editor.scene(), &before);
        before = p.editor.scene().clone();
    }
    assert_eq!(p.editor.scene(), &made);

    let dir = tempfile::tempdir().unwrap();
    let (list, out) = (dir.path().join("list"), dir.path().join("out.scene.json"));
    let lines = commands.iter().map(|c| serde_json::to_string(c).unwrap());
    std::fs::write(&list, lines.collect::<Vec<_>>().join("\n")).unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_quasar-editor"))
        .args(["apply", "--new", "fixture", "--commands"])
        .arg(&list)
        .arg("--schema")
        .arg(&schema_file)
        .arg("--assets")
        .arg(&assets)
        .arg("--out")
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let written = std::fs::read_to_string(&out).unwrap();
    assert_eq!(written, made.to_text());
    // It is whole with the prefab in it.
    let flat = Scene::from_text(&written)
        .unwrap()
        .flatten(&quasar_scene::AssetFiles::folder(&assets))
        .unwrap();
    assert!(flat.iter().any(|n| n.path == "crate/body"));
}

#[test]
fn inspector_edits_are_field_actions() {
    let mut p = Person::new();
    p.add_node("lamp", None);
    p.type_into("field:lamp:Transform.translation", "4");
    assert_eq!(
        p.editor.scene().get("lamp:Transform.translation"),
        Some(&json!([4.0, 0.0, 0.0]))
    );
    p.type_into("field:lamp:Transform.rotation#euler", "90");
    let q = p
        .editor
        .scene()
        .get("lamp:Transform.rotation")
        .unwrap()
        .clone();
    assert!(
        (q[0].as_f64().unwrap() - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-4,
        "{q}"
    );
    let last = p.performed.last().unwrap();
    assert_eq!(last.action, "edit");
    assert_eq!(last.args["op"], "set_field");
}

/// The window hands Ctrl+Z to the widgets and to the workbench: only one of
/// them may act on it.
#[test]
fn undo_takes_back_typing_first_and_then_changes_to_the_scene() {
    let undo = |p: &mut Person| {
        p.frame(UiInput {
            undo: true,
            ..UiInput::default()
        });
        p.key("ctrl+z");
    };
    let mut p = Person::new();
    p.add_node("lamp", None);
    let field = "lamp:Transform.translation";
    let part = "field:lamp:Transform.translation";
    p.type_into(part, "4");
    p.type_into(part, "5");
    assert_eq!(p.editor.scene().get(field), Some(&json!([5.0, 0.0, 0.0])));

    p.click(part);
    let before = p.performed.len();
    p.frame(UiInput {
        text: "77".into(),
        ..UiInput::default()
    });
    undo(&mut p);
    assert!(p.performed[before..].iter().all(|r| r.action != "undo"));
    assert_eq!(p.editor.scene().get(field), Some(&json!([5.0, 0.0, 0.0])));

    // Submitted: the scene's turn, once for each press.
    p.frame(UiInput {
        activate: true,
        ..UiInput::default()
    });
    undo(&mut p);
    assert_eq!(p.editor.scene().get(field), Some(&json!([4.0, 0.0, 0.0])));
    assert_eq!(p.performed.last().unwrap().action, "undo");
}

#[test]
fn agents_set_the_layout_the_window_shows() {
    let mut p = Person::new();
    let layout = json!({"root": {"tabs": {"panels": ["Viewport", "Console"], "active": 1}}});
    p.editor
        .perform(ActionRequest::new(
            "layout.set",
            json!({ "layout": layout }),
        ))
        .unwrap();
    p.frame(UiInput::default());
    assert_eq!(p.bench.layout().panels(), vec!["Viewport", "Console"]);
    assert!(p.bench.dock().content_of("Console").is_some());
    assert!(p.bench.viewport_rect().is_none());
}

#[test]
fn screen_readers_see_and_use_the_workbench() {
    use quasar_ui::{AccessRequest, AccessRole};
    let mut p = Person::new();
    let tree = p.bench.ui().access_tree();
    let buttons: Vec<_> = tree
        .nodes
        .values()
        .filter(|n| n.role == AccessRole::Button && !n.offscreen)
        .collect();
    assert!(buttons.len() > 10, "{}", tree.outline());
    // Every button a person can see has a name to read out.
    assert!(
        buttons.iter().all(|b| !b.name.trim().is_empty()),
        "{}",
        tree.outline()
    );
    // A screen reader pressing "2D" does what a click does.
    let two_d = tree.find("2D").expect("a 2D button").id;
    p.frame(UiInput {
        access: vec![AccessRequest::Click(two_d)],
        ..UiInput::default()
    });
    assert_eq!(p.editor.state().camera.mode, ViewMode::TwoD);
}

/// Panels move, close and come back with the pointer alone, each change
/// one `layout.set` that replays.
#[test]
fn panels_move_close_and_reopen_by_pointer() {
    let mut p = Person::new();
    // Drag the Terminal tab to the right edge of the window.
    let from = p.at("tab:Terminal");
    let edge = Vec2::new(p.screen.width - 4.0, p.screen.height / 2.0);
    p.drag(from, edge, PointerButton::Primary);
    let layout = p.bench.layout().clone();
    let quasar_ui::dock::DockNode::Split { second, .. } = &layout.root else {
        panic!("a split at the root");
    };
    assert_eq!(**second, quasar_ui::dock::DockNode::tabs(&["Terminal"]));
    let sets = |p: &Person| {
        p.performed
            .iter()
            .filter(|r| r.action == "layout.set")
            .count()
    };
    assert_eq!(sets(&p), 2, "one for showing the tab, one for the drop");
    // Close History with its × (shown once its tab is the active one).
    p.click("tab:History");
    p.click("close:History");
    assert!(!p.bench.layout().contains("History"));
    // Ctrl+M maximizes the viewport's stack and restores it.
    let out = p.bench.shortcut(&mut p.editor, "ctrl+m");
    assert!(out.performed.is_empty(), "maximizing is a view detail");
    p.frame(UiInput::default());
    assert!(
        p.bench.dock().stacks.len() == 1,
        "the viewport fills the dock"
    );
    p.bench.shortcut(&mut p.editor, "ctrl+m");
    p.frame(UiInput::default());
    assert!(p.bench.dock().stacks.len() > 1);
    // An agent (or the Window menu) brings History back.
    p.editor
        .perform(ActionRequest::new(
            "panel.open",
            json!({"panel": "History"}),
        ))
        .unwrap();
    p.frame(UiInput::default());
    assert!(p.bench.layout().contains("History"));
    // Replaying the requests gives the same layout.
    let mut replay = editor();
    for r in &p.performed {
        replay.perform(r.clone()).unwrap();
    }
    assert!(replay.dock_layout().unwrap().contains("Terminal"));
}

#[test]
fn inspector_shows_fields_the_scene_file_leaves_out() {
    // Like a reflected schema with serde defaults: values may leave fields
    // out.
    struct Lenient(SharedSchema);
    impl quasar_editor::Schema for Lenient {
        fn known(&self, component: &str) -> bool {
            self.0.known(component)
        }
        fn check(&self, _: &str, _: &serde_json::Value) -> Result<(), String> {
            Ok(())
        }
        fn components(&self) -> Vec<String> {
            self.0.components()
        }
        fn default_value(&self, component: &str) -> Option<serde_json::Value> {
            self.0.default_value(component)
        }
    }
    let mut p = Person::new();
    p.editor = Editor::new(Scene::new("level"), Arc::new(Lenient(schema())), ".").unwrap();
    let request = ActionRequest::parse_command(
        r#"node.create id=lamp components={"Transform":{"translation":[1.0,2.0,3.0]}}"#,
    )
    .unwrap();
    p.editor.perform(request).unwrap();
    p.frame(UiInput::default());
    p.frame(UiInput::default());
    // Rotation and scale come from the component's defaults.
    assert!(p.bench.part("field:lamp:Transform.scale").is_some());
    assert!(
        p.bench
            .part("field:lamp:Transform.rotation#euler")
            .is_some()
    );
    p.type_into("field:lamp:Transform.scale", "2");
    assert_eq!(
        p.editor.scene().get("lamp:Transform.scale"),
        Some(&json!([2.0, 1.0, 1.0]))
    );
    assert_eq!(
        p.editor.scene().get("lamp:Transform.translation"),
        Some(&json!([1.0, 2.0, 3.0]))
    );
}

#[test]
fn palette_actions_with_arguments_open_a_form() {
    let mut p = Person::new();
    p.bench.open_form(&p.editor, "camera.zoom");
    p.frame(UiInput::default());
    let form = p.bench.form().expect("a form");
    assert_eq!(form.fields[0].key, "factor");
    // Missing required arguments keep the form open with the reason.
    p.click("button:form submit");
    p.frame(UiInput::default());
    assert!(
        p.bench
            .form()
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("required")
    );
    p.type_into("form:factor", "0.5");
    assert!(p.bench.form().is_none(), "Enter submits");
    assert_eq!(p.performed.last().unwrap().action, "camera.zoom");
    // Escape cancels.
    p.bench.open_form(&p.editor, "camera.zoom");
    p.bench.shortcut(&mut p.editor, "escape");
    assert!(p.bench.form().is_none());
}

#[test]
fn panels_tear_off_into_windows_and_drag_back() {
    let mut p = Person::new();
    // The main window sits at 100,50 on the screen.
    p.bench
        .set_screen_rect(Some(Rect::new(100.0, 50.0, 1600.0, 960.0)));
    // Drag the History tab out of the window and let go.
    let from = p.at("tab:History");
    let outside = Vec2::new(1700.0, 500.0);
    p.drag(from, outside, PointerButton::Primary);
    let windows = p.bench.float_windows();
    assert_eq!(windows.len(), 1, "History tore off");
    assert_eq!(windows[0].title, "History");
    let rect = windows[0].rect.expect("placed at the pointer");
    assert_eq!(
        (rect[0], rect[1]),
        (100.0 + 1700.0 - 40.0, 50.0 + 500.0 - 12.0)
    );
    assert!(!p.bench.layout().in_tree("History"));
    assert!(
        p.bench.part("tab:History").is_none(),
        "not in the main window"
    );
    let id = windows[0].id;
    // Its window runs the panel like the main window does.
    let window = Rect::new(0.0, 0.0, 480.0, 400.0);
    let origin = Some(Vec2::new(rect[0], rect[1]));
    let float = |p: &mut Person, input: UiInput| {
        p.bench.update_float(
            &mut p.editor,
            id,
            &input,
            window,
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
            origin,
        )
    };
    float(&mut p, UiInput::default());
    assert!(p.bench.float_ui(id).is_some());
    // Drag its tab back over the main window's Inspector: it docks there.
    let tab = Vec2::new(30.0, 12.0);
    let held = ButtonState {
        down: true,
        pressed: false,
        released: false,
    };
    float(
        &mut p,
        UiInput {
            pointer: Some(tab),
            ..UiInput::default()
        },
    );
    float(
        &mut p,
        UiInput {
            pointer: Some(tab),
            ..UiInput::default()
        }
        .with_button(
            PointerButton::Primary,
            ButtonState {
                down: true,
                pressed: true,
                released: false,
            },
        ),
    );
    // The Inspector's content, in this window's coordinates.
    let inspector = p.bench.dock().content_of("Inspector").unwrap();
    let target = Vec2::new(
        100.0 + inspector.x + inspector.width / 2.0 - rect[0],
        50.0 + inspector.y + inspector.height / 2.0 - rect[1],
    );
    for k in 1..=4 {
        let t = k as f32 / 4.0;
        let at = Vec2::new(
            tab.x + (target.x - tab.x) * t,
            tab.y + (target.y - tab.y) * t,
        );
        float(
            &mut p,
            UiInput {
                pointer: Some(at),
                ..UiInput::default()
            }
            .with_button(PointerButton::Primary, held),
        );
    }
    // Let go: the pointer has left this window by now.
    float(
        &mut p,
        UiInput::default().with_button(
            PointerButton::Primary,
            ButtonState {
                down: false,
                pressed: false,
                released: true,
            },
        ),
    );
    p.frame(UiInput::default());
    assert!(p.bench.float_windows().is_empty(), "the window goes");
    let layout = p.bench.layout();
    assert!(layout.in_tree("History"));
    assert_eq!(
        layout.placement("History"),
        Some(("Inspector".into(), quasar_ui::dock::DockSide::Center))
    );
    // Window > Float panel and closing a window work too.
    p.bench.float_panel(&mut p.editor, "Console", None);
    let id = p.bench.float_windows()[0].id;
    assert_eq!(p.bench.dock_float(&mut p.editor, id), ["Console"]);
    assert!(p.bench.layout().in_tree("Console"));
    assert!(
        !p.bench.float_panel(&mut p.editor, "Viewport", None),
        "the viewport stays"
    );
}

/// The panels are rebuilt all the time (every tick while playing, on every
/// action an agent performs): clicks, typing and drags must go on.
#[test]
fn a_rebuild_keeps_clicks_and_typing() {
    let mut p = Person::new();
    p.editor
        .perform(ActionRequest::new(
            "node.create",
            json!({"id": "lamp", "components": {"Spin": {"speed": 1.0}}}),
        ))
        .unwrap();
    p.editor
        .perform(ActionRequest::new("select", json!({"ids": ["lamp"]})))
        .unwrap();
    p.frame(UiInput::default());
    let field = "field:lamp:Spin.speed";
    let rebuild = |p: &mut Person| {
        p.bench.refresh_assets();
        p.editor
            .perform(ActionRequest::new("camera.zoom", json!({"factor": 1.0})))
            .unwrap();
    };

    // Rebuilt between press and release, and between keys.
    let at = p.at(field);
    p.press(at, PointerButton::Primary);
    rebuild(&mut p);
    p.release(at, PointerButton::Primary);
    let hold = |text: &str| UiInput {
        pointer: Some(at),
        text: text.into(),
        ..UiInput::default()
    };
    p.frame(UiInput {
        select_all: true,
        ..hold("")
    });
    for key in ["7", ".", "5"] {
        rebuild(&mut p);
        p.frame(hold(key));
    }
    rebuild(&mut p);
    p.frame(UiInput {
        activate: true,
        ..hold("")
    });
    assert_eq!(p.editor.scene().get("lamp:Spin.speed"), Some(&json!(7.5)));

    // Leaving the field applies it, Escape does not.
    p.frame(UiInput {
        select_all: true,
        ..hold("")
    });
    p.frame(hold("3"));
    p.click("tab:Assets");
    assert_eq!(p.editor.scene().get("lamp:Spin.speed"), Some(&json!(3.0)));
    let at = p.at(field);
    p.click_at(at);
    p.frame(hold("9"));
    p.frame(UiInput {
        cancel: true,
        ..hold("")
    });
    p.click("tab:Assets");
    assert_eq!(p.editor.scene().get("lamp:Spin.speed"), Some(&json!(3.0)));

    // A button rebuilt while held down still works.
    let at = p.at("button:2D");
    p.press(at, PointerButton::Primary);
    rebuild(&mut p);
    p.release(at, PointerButton::Primary);
    assert_eq!(p.editor.state().camera.mode, ViewMode::TwoD);
}

/// An editor of a game that has Quasar's own components, and an asset
/// folder with a model, a picture twice as wide as tall, and a text file.
fn art_editor(dir: &std::path::Path) -> Editor {
    use quasar_components::{ComponentsPlugin, Transform};
    let mut app = quasar_runtime::App::new();
    app.add_plugins(ComponentsPlugin);
    app.world_mut()
        .resource_mut::<quasar_reflect::TypeRegistry>()
        .with_default::<Transform>()
        .register_component::<quasar_components::physics::Body>()
        .register_component::<quasar_components::physics::Collider>();
    let registry = app
        .world()
        .resource::<quasar_reflect::TypeRegistry>()
        .clone();
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([0, 0, 0, 64, 0, 0, 0, 32]);
    std::fs::write(dir.join("ship.glb"), "model").unwrap();
    std::fs::write(dir.join("sign.png"), png).unwrap();
    std::fs::write(dir.join("notes.txt"), "text").unwrap();
    std::fs::write(dir.join("oak.material.json"), "{}").unwrap();
    Editor::new(Scene::new("level"), Arc::new(registry), dir).unwrap()
}

#[test]
fn a_material_dropped_on_something_is_what_it_is_made_of() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Person::with(art_editor(dir.path()));
    let line = r#"node.create id=box components={"Transform":{},"Mesh":{}}"#;
    let add = ActionRequest::parse_command(line).unwrap();
    p.editor.perform(add).unwrap();
    let (from, to) = (p.at("asset:oak.material.json"), p.at("viewport"));
    p.drag(from, to, PointerButton::Primary);
    assert_eq!(
        p.editor.scene().get("box:Material.file"),
        Some(&json!("oak.material.json"))
    );
    assert_eq!(p.editor.scene().nodes.len(), 1);
}

#[test]
fn models_and_pictures_are_placed_by_dragging() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Person::with(art_editor(dir.path()));
    let view = p.at("viewport");

    // Onto the viewport: a node there, whatever kind of art it is.
    let from = p.at("asset:ship.glb");
    p.drag(from, view, PointerButton::Primary);
    let get = |p: &Person, field: &str| p.editor.scene().get(field).cloned();
    assert_eq!(
        get(&p, "ship:Mesh.shape"),
        Some(json!({"model": "ship.glb"}))
    );
    assert_eq!(p.editor.state().selection, ["ship"]);
    assert_eq!(get(&p, "ship:Transform.translation.1"), Some(json!(0.0)));
    let from = p.at("asset:sign.png");
    p.drag(from, view, PointerButton::Primary);
    assert_eq!(get(&p, "sign:Sprite.image"), Some(json!("sign.png")));
    assert_eq!(get(&p, "sign:Sprite.size"), Some(json!([2.0, 1.0])));

    // Onto an inspector field of the selected sign and of a plain cube.
    let line = r#"node.create id=box components={"Transform":{},"Mesh":{}}"#;
    let add = ActionRequest::parse_command(line).unwrap();
    p.editor.perform(add).unwrap();
    p.wait(); // else the second drag of a tile is a double click
    let (from, to) = (p.at("asset:sign.png"), p.at("field:box:Mesh.texture"));
    p.drag(from, to, PointerButton::Primary);
    assert_eq!(get(&p, "box:Mesh.texture"), Some(json!("sign.png")));
    p.wait();
    let (from, to) = (p.at("asset:ship.glb"), p.at("field:box:Mesh.shape"));
    p.drag(from, to, PointerButton::Primary);
    assert_eq!(
        get(&p, "box:Mesh.shape"),
        Some(json!({"model": "ship.glb"}))
    );
    // The model's file now has a row of its own.
    assert!(p.bench.part("field:box:Mesh.shape.model").is_some());

    // A material onto something in the tree makes it of that; elsewhere it
    // is a ball to look at.
    p.wait();
    let (from, to) = (
        p.at("asset:oak.material.json"),
        p.bench.tree_row_point("box").unwrap(),
    );
    p.drag(from, to, PointerButton::Primary);
    let oak = Some(json!("oak.material.json"));
    assert_eq!(get(&p, "box:Material.file"), oak);
    p.wait();
    let from = p.at("asset:oak.material.json");
    let beside = Vec2::new(view.x + 200.0, view.y + 60.0);
    p.drag(from, beside, PointerButton::Primary);
    assert_eq!(get(&p, "oak:Material.file"), oak);
    assert_eq!(get(&p, "oak:Mesh.shape"), Some(json!("sphere")));
    assert_eq!(get(&p, "oak:Material.metal"), Some(json!(0.0)));

    // A file that is no art says so and changes nothing.
    let before = p.editor.scene().to_text();
    let from = p.at("asset:notes.txt");
    p.drag(from, view, PointerButton::Primary);
    assert_eq!(p.editor.scene().to_text(), before);
    assert!(p.bench.status().contains("can't be added"));

    // Picking: double-click, or select and press the button.
    p.wait();
    let at = p.at("asset:ship.glb");
    p.click_at(at);
    p.click_at(at);
    assert!(p.editor.scene().node("ship2").is_some());
    p.click("asset:sign.png");
    p.click("button:Instance");
    assert!(p.editor.scene().node("sign2").is_some());

    // Tile maps and effects become what shows them.
    for (file, node, field) in [
        ("cave.tmj", "cave", "TileMap.map"),
        ("fire.particles.json", "fire", "Particles.file"),
    ] {
        p.editor
            .perform(ActionRequest::new("asset.instance", json!({"path": file})))
            .unwrap();
        assert_eq!(get(&p, &format!("{node}:{field}")), Some(json!(file)));
    }

    // A sheet made of a picture is a sprite that plays.
    let sheet = p.editor.perform(ActionRequest::new(
        "asset.sheet",
        json!({"path": "sign.png", "width": 16, "height": 32}),
    ));
    assert_eq!(
        sheet.unwrap(),
        json!({"path": "sign.sprites.json", "frames": 4})
    );
    let again = json!({"path": "sign.png", "width": 16, "height": 32});
    assert!(
        p.editor
            .perform(ActionRequest::new("asset.sheet", again))
            .is_err()
    );
    let add = json!({"path": "sign.sprites.json", "id": "walker"});
    p.editor
        .perform(ActionRequest::new("asset.instance", add))
        .unwrap();
    assert_eq!(get(&p, "walker:Sprite.size"), Some(json!([0.5, 1.0])));
    let clip = {
        let value = p.editor.scene().get("walker:Animation").unwrap().clone();
        let mut rows = quasar_editor::workbench::property_rows(
            p.editor.schema(),
            "walker",
            "Animation",
            &value,
        );
        quasar_editor::workbench::clip_choices(&p.editor, "walker", &mut rows);
        rows.into_iter()
            .find(|r| r.path.ends_with("#name"))
            .unwrap()
    };
    assert!(format!("{:?}", clip.value).contains("\"all\""), "{clip:?}");

    // A project that says how big a pixel is gets its pictures that size.
    let project = "pixels_per_unit = 32\npixel_art = true";
    let project = quasar_editor::Project::from_toml(dir.path(), project).unwrap();
    let cameras = |n: &quasar_scene::Node| n.components.contains_key("Camera");
    assert!(!p.editor.scene().nodes.iter().any(cameras));
    p.editor.set_pictures(project.pictures);
    // It is a flat game, so its scenes start in the 2D view.
    assert_eq!(p.editor.state().camera.mode, ViewMode::TwoD);
    for (file, id) in [("sign.png", "small"), ("sign.sprites.json", "frame")] {
        let add = json!({"path": file, "id": id});
        p.editor
            .perform(ActionRequest::new("asset.instance", add))
            .unwrap();
        assert_eq!(get(&p, &format!("{id}:Sprite.smooth")), Some(json!(false)));
    }
    assert_eq!(get(&p, "small:Sprite.size"), Some(json!([2.0, 1.0])));
    assert_eq!(get(&p, "frame:Sprite.size"), Some(json!([0.5, 1.0])));

    // The same from code, and a rename follows plain paths too.
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args)).unwrap();
    act(
        "asset.instance",
        json!({"path": "ship.glb", "id": "coded", "at": [1.0, 2.0, 3.0]}),
    );
    act(
        "asset.rename",
        json!({"from": "ship.glb", "to": "boat.glb"}),
    );
    assert_eq!(get(&p, "coded:Mesh.shape.model"), Some(json!("boat.glb")));
    assert_eq!(
        get(&p, "coded:Transform.translation"),
        Some(json!([1.0, 2.0, 3.0]))
    );
}

#[test]
fn enum_fields_are_dropdowns() {
    use quasar_editor::workbench::{property_request, property_rows};
    use quasar_ui::property::PropertyValue;
    let dir = tempfile::tempdir().unwrap();
    let mut e = art_editor(dir.path());
    let act = |e: &mut Editor, line: &str| {
        let r = ActionRequest::parse_command(line).unwrap();
        e.perform(r).unwrap();
    };
    act(
        &mut e,
        r#"node.create id=n components={"Mesh":{},"Camera":{},"Light":{}}"#,
    );
    // Picks option `name` of a field, as the inspector's dropdown does.
    let pick = |e: &mut Editor, component: &str, field: &str, name: &str| {
        let value = e.scene().get(&format!("n:{component}")).unwrap().clone();
        let full = quasar_editor::choices::complete(e.schema(), component, &value);
        let path = format!("n:{component}.{field}");
        let row = property_rows(e.schema(), "n", component, &full)
            .into_iter()
            .find(|r| r.path == path)
            .unwrap();
        let PropertyValue::Choice { options, .. } = row.value else {
            panic!("{path} is {:?}", row.value)
        };
        let selected = options.iter().position(|o| o == name).unwrap();
        let change = PropertyValue::Choice { options, selected };
        let request = property_request(e, &path, &change).unwrap();
        e.perform(request).unwrap();
    };
    pick(&mut e, "Mesh", "shape", "sphere");
    assert_eq!(e.scene().get("n:Mesh.shape"), Some(&json!("sphere")));
    pick(&mut e, "Mesh", "shape", "model");
    assert_eq!(e.scene().get("n:Mesh.shape"), Some(&json!({"model": ""})));
    pick(&mut e, "Mesh", "shape", "cube");
    assert_eq!(e.scene().get("n:Mesh.shape"), Some(&json!("cube")));
    pick(&mut e, "Light", "kind", "spot");
    assert_eq!(e.scene().get("n:Light.kind"), Some(&json!("spot")));
    // Another projection brings its own fields and drops the old ones.
    pick(&mut e, "Camera", "projection.kind", "orthographic");
    let p = e.scene().get("n:Camera.projection").unwrap();
    assert_eq!(p["height"], json!(10.0));
    assert!(p.get("fov_y").is_none(), "{p}");
}

#[test]
fn names_and_switches_are_edited_in_place() {
    use quasar_editor::workbench::{property_request, property_rows};
    use quasar_ui::property::PropertyValue;
    let dir = tempfile::tempdir().unwrap();
    let mut e = art_editor(dir.path());
    let new = r#"node.create id=n components={"Body":{},"Collider":{}}"#;
    e.perform(ActionRequest::parse_command(new).unwrap())
        .unwrap();
    let rows = |e: &Editor, component: &str| {
        let value = e.scene().get(&format!("n:{component}")).unwrap();
        let full = quasar_editor::choices::complete(e.schema(), component, value);
        property_rows(e.schema(), "n", component, &full)
    };
    let set = |e: &mut Editor, component: &str, path: &str, value: PropertyValue| {
        assert!(rows(e, component).iter().any(|r| r.path == path), "{path}");
        let request = property_request(e, path, &value).unwrap();
        e.perform(request).unwrap();
    };
    // The scene leaves the switches out, so all three are written.
    set(
        &mut e,
        "Body",
        "n:Body.lock_turn.2",
        PropertyValue::Bool(true),
    );
    assert_eq!(
        e.scene().get("n:Body.lock_turn"),
        Some(&json!([false, false, true]))
    );
    let names = PropertyValue::Text("ghost,  pickup, ".into());
    set(&mut e, "Collider", "n:Collider.ignores#list", names);
    assert_eq!(
        e.scene().get("n:Collider.ignores"),
        Some(&json!(["ghost", "pickup"]))
    );
    let shown = rows(&e, "Collider")
        .into_iter()
        .find(|r| r.path.ends_with("#list"))
        .unwrap();
    assert_eq!(shown.value, PropertyValue::Text("ghost, pickup".into()));
    set(
        &mut e,
        "Collider",
        "n:Collider.ignores#list",
        PropertyValue::Text(String::new()),
    );
    assert_eq!(e.scene().get("n:Collider.ignores"), Some(&json!([])));
    // The shape is a dropdown whose fields follow.
    let row = rows(&e, "Collider")
        .into_iter()
        .find(|r| r.path == "n:Collider.shape.kind")
        .unwrap();
    let PropertyValue::Choice { options, .. } = row.value else {
        panic!("{:?}", row.value)
    };
    let selected = options.iter().position(|o| o == "capsule").unwrap();
    set(
        &mut e,
        "Collider",
        "n:Collider.shape.kind",
        PropertyValue::Choice { options, selected },
    );
    assert_eq!(
        e.scene().get("n:Collider.shape"),
        Some(&json!({"kind": "capsule", "radius": 0.5, "height": 2.0}))
    );
}

#[test]
fn what_is_in_a_list_has_its_own_fields() {
    use quasar_editor::choices;
    use quasar_editor::workbench::{property_request, property_rows};
    use quasar_ui::property::PropertyValue;
    let dir = tempfile::tempdir().unwrap();
    let mut e = art_editor(dir.path());
    let new = r#"node.create id=n components={"Ragdoll":{}}"#;
    e.perform(ActionRequest::parse_command(new).unwrap())
        .unwrap();
    let set = |e: &mut Editor, path: &str, value: PropertyValue| {
        let request = property_request(e, path, &value).expect(path);
        e.perform(request).unwrap();
    };
    let count = |n: f64| PropertyValue::Number {
        value: n,
        speed: 1.0,
        integer: true,
    };
    set(&mut e, "n:Ragdoll.parts#count", count(1.0));
    set(
        &mut e,
        "n:Ragdoll.parts.0.bone",
        PropertyValue::Text("hips".into()),
    );
    // One more is like the last.
    set(&mut e, "n:Ragdoll.parts#count", count(2.0));
    set(&mut e, "n:Ragdoll.parts.1.radius", count(2.0));
    let parts = e.scene().get("n:Ragdoll.parts").unwrap();
    assert_eq!(parts[1]["bone"], "hips");
    assert_ne!(parts[0]["radius"], 2);
    assert_eq!(parts[1]["radius"], 2);
    let value = &e.scene().node("n").unwrap().components["Ragdoll"];
    let value = choices::complete(e.schema(), "Ragdoll", value);
    let rows = property_rows(e.schema(), "n", "Ragdoll", &value);
    let has = |path: &str| rows.iter().any(|r| r.path == path);
    assert!(has("n:Ragdoll.parts#count") && has("n:Ragdoll.parts.1.bone"));
    set(&mut e, "n:Ragdoll.parts#count", count(0.0));
    assert_eq!(e.scene().get("n:Ragdoll.parts"), Some(&json!([])));
}

#[test]
fn opening_a_scene_never_silently_drops_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("scenes")).unwrap();
    std::fs::write(
        root.join("scenes/two.scene.json"),
        Scene::new("two").to_text(),
    )
    .unwrap();
    let mut e = editor();
    e.set_project_root(Some(root.to_path_buf()));
    let mut p = Person::with(e);
    let add = ActionRequest::parse_command("node.create id=precious components={}").unwrap();
    p.editor.perform(add).unwrap();
    p.bench.shortcut(&mut p.editor, "ctrl+o");
    // A list of the project's scenes.
    let form = p.bench.form().unwrap();
    assert_eq!(
        form.fields[0].kind,
        quasar_editor::form::FormKind::Choice(vec!["scenes/two.scene.json".into()])
    );
    // Choosing one asks about the changes first.
    p.bench.submit_form(&mut p.editor);
    p.frame(UiInput::default());
    assert!(p.bench.asks_to_save());
    assert!(p.editor.scene().node("precious").is_some());
    p.click("button:unsaved discard");
    assert_eq!(p.editor.scene().name, "two");
    // So does every other way to ask for a scene.
    let open = "scene.open path=scenes/two.scene.json";
    let bind = json!({"chord": "ctrl+shift+o", "action": open});
    p.editor
        .perform(ActionRequest::new("shortcut.set", bind))
        .unwrap();
    let ways: [&dyn Fn(&mut Person); 3] = [
        &|p| {
            p.bench.open_palette();
            p.frame(UiInput::default());
            p.type_into("input:palette", open);
        },
        &|p| {
            p.click("tab:Console");
            p.type_into("input:console", open);
        },
        &|p| p.key("ctrl+shift+o"),
    ];
    for (i, way) in ways.iter().enumerate() {
        let add = ActionRequest::parse_command("node.create id=precious components={}").unwrap();
        p.editor.perform(add).unwrap();
        way(&mut p);
        p.frame(UiInput::default());
        assert!(p.bench.asks_to_save(), "way {i}");
        assert!(p.editor.scene().node("precious").is_some(), "way {i}");
        p.click("button:unsaved discard");
        assert!(p.editor.scene().node("precious").is_none(), "way {i}");
    }
}

#[test]
fn typing_in_a_floating_window_runs_no_shortcuts() {
    let mut p = Person::new();
    p.add_node("lamp", None);
    p.bench.float_panel(&mut p.editor, "Inspector", None);
    let id = p.bench.float_windows()[0].id;
    let float = |p: &mut Person, input: UiInput| {
        let window = Rect::new(0.0, 0.0, 480.0, 600.0);
        let bench = &mut p.bench;
        let (editor, measure) = (&mut p.editor, &MonospaceMeasure);
        bench.update_float(editor, id, &input, window, 1.0, measure, 0.02, None);
    };
    float(&mut p, UiInput::default());
    // Into the field for the name.
    let ui = p.bench.float_ui(id).unwrap();
    let field = ui.layout_entries().iter().find(|e| {
        let node = ui.node(e.id);
        node.is_some_and(|n| matches!(n.widget, quasar_ui::Widget::TextInput { .. }))
    });
    let r = field.expect("the name").rect;
    let at = Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0);
    for (down, released) in [(true, false), (false, true)] {
        let button = ButtonState {
            down,
            pressed: down,
            released,
        };
        let input = UiInput {
            pointer: Some(at),
            ..UiInput::default()
        };
        float(&mut p, input.with_button(PointerButton::Primary, button));
    }
    let typed = UiInput {
        pointer: Some(at),
        text: "Hall".into(),
        ..UiInput::default()
    };
    float(&mut p, typed);
    p.bench.float_shortcut(&mut p.editor, id, "delete");
    p.bench.float_shortcut(&mut p.editor, id, "e");
    assert!(p.editor.scene().node("lamp").is_some(), "Delete types");
    assert_eq!(p.editor.state().gizmo.mode, quasar_editor::GizmoMode::Move);
    // Saving includes what is typed there.
    let dir = tempfile::tempdir().unwrap();
    p.editor.state_mut().scene_path = Some(dir.path().join("a.scene.json"));
    p.bench.float_shortcut(&mut p.editor, id, "ctrl+s");
    let saved = std::fs::read_to_string(dir.path().join("a.scene.json")).unwrap();
    assert!(saved.contains("Hall"), "{saved}");
    // A shortcut works there too.
    p.bench.float_shortcut(&mut p.editor, id, "ctrl+z");
    assert_eq!(p.editor.scene().node("lamp").unwrap().name, "");
}

/// The engine's words for colours and files mean nothing in a game's own
/// component.
#[test]
fn a_games_fields_are_not_taken_for_the_engines() {
    use quasar_editor::workbench::property_rows;
    use quasar_ui::property::PropertyValue;
    let value = json!({"top": [1.0, 2.0, 3.0], "tint": [1.0, 1.0, 1.0], "rules": "", "model": ""});
    let shows = |component: &str| {
        let rows = property_rows(&quasar_editor::OpenSchema, "n", component, &value);
        let special = rows.into_iter().filter(|r| {
            let color = matches!(r.value, PropertyValue::Numbers { color: true, .. });
            color || r.file
        });
        let mut names: Vec<_> = special.map(|r| r.label).collect();
        names.sort();
        names
    };
    assert_eq!(shows("Sky"), ["Model", "Rules", "Tint", "Top"]);
    assert_eq!(shows("Tower"), ["Model", "Tint"]);
}

/// Part of a picture has a width and a height; the size of a box is x, y and z.
#[test]
fn areas_say_what_their_numbers_are() {
    let value = json!({"area": [0.0, 0.0, 8.0, 8.0], "inside": {"area": [4.0, 3.0, 4.0]}});
    let rows =
        quasar_editor::workbench::property_rows(&quasar_editor::OpenSchema, "n", "C", &value);
    let letters: Vec<_> = (rows.into_iter())
        .filter(|r| r.label == "Area")
        .map(|r| r.letters)
        .collect();
    assert_eq!(letters, [Some("xywh".to_owned()), None]);
}

/// A form does what the menu does: the assets it moves show at once.
#[test]
fn an_asset_renamed_in_a_form_shows_at_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "").unwrap();
    let editor = Editor::new(Scene::new("level"), schema(), dir.path()).unwrap();
    let mut p = Person::with(editor);
    p.bench.open_form(&p.editor, "asset.rename");
    p.bench.form_set("from", "a.txt");
    p.bench.form_set("to", "b.txt");
    p.bench.submit_form(&mut p.editor);
    p.frame(UiInput::default());
    assert!(p.bench.part("asset:b.txt").is_some());
    assert!(p.bench.part("asset:a.txt").is_none());
}

/// A project folder with a scene and a material.
#[cfg(feature = "tools")]
fn two_files() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let scene = Scene::new("level").to_text();
    std::fs::write(dir.path().join("level.scene.json"), scene).unwrap();
    std::fs::write(dir.path().join("wall.material.json"), "{}").unwrap();
    dir
}

/// A window with both files open and an unsaved change in each.
#[cfg(feature = "tools")]
fn unsaved_files(dir: &std::path::Path) -> Person {
    let mut p = open_files(dir);
    for (action, args) in [
        ("node.create", json!({"id": "work"})),
        ("material.set", json!({"roughness": 0.25})),
    ] {
        p.editor.perform(ActionRequest::new(action, args)).unwrap();
    }
    p
}

#[cfg(feature = "tools")]
fn open_files(dir: &std::path::Path) -> Person {
    let mut editor = art_editor(dir);
    let materials = quasar_editor::tools::materials::MaterialsPlugin;
    editor.add_plugin(materials).unwrap();
    let mut p = Person::with(editor);
    for (action, args) in [
        ("scene.open", json!({"path": dir.join("level.scene.json")})),
        ("doc.open", json!({"path": "wall.material.json"})),
    ] {
        p.editor.perform(ActionRequest::new(action, args)).unwrap();
    }
    p.frame(UiInput::default());
    p
}

#[cfg(feature = "tools")]
#[test]
fn copies_left_by_a_crash_are_offered_for_every_file() {
    let dir = two_files();
    unsaved_files(dir.path()).editor.autosave().unwrap();
    let mut p = open_files(dir.path());
    assert!(p.editor.scene().nodes.is_empty());
    p.click("button:recovery restore");
    assert!(p.editor.scene().node("work").is_some());
    p.click("button:recovery restore");
    assert!(p.editor.documents().is_dirty("wall.material.json"));
    p.frame(UiInput::default());
    assert!(p.bench.part("button:recovery restore").is_none());
}

#[cfg(feature = "tools")]
#[test]
fn saving_over_another_programs_change_asks_which_to_keep() {
    let dir = two_files();
    let mut p = unsaved_files(dir.path());
    let scene = dir.path().join("level.scene.json");
    let material = dir.path().join("wall.material.json");
    let theirs = Scene::new("theirs").to_text();
    std::fs::write(&scene, &theirs).unwrap();
    std::fs::write(&material, r#"{"metal": 1.0}"#).unwrap();
    p.refusable = &["scene.save", "doc.save"];
    p.key("Ctrl+S");
    p.click("button:conflict cancel");
    assert_eq!(std::fs::read_to_string(&scene).unwrap(), theirs);
    p.key("Ctrl+S");
    p.click("button:conflict theirs");
    assert_eq!(p.editor.scene().name, "theirs");
    p.click("button:conflict mine");
    assert!(!p.editor.documents().is_dirty("wall.material.json"));
    let kept = std::fs::read_to_string(&material).unwrap();
    assert!(kept.contains("0.25"), "{kept}");
    p.frame(UiInput::default());
    assert!(p.bench.part("button:conflict mine").is_none());
}

#[test]
fn a_dialog_takes_the_clicks_behind_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Person::with(art_editor(dir.path()));
    let (tile, view) = (p.at("asset:ship.glb"), p.at("viewport"));
    p.bench.open_form(&p.editor, "scene.new");
    p.frame(UiInput::default());
    p.drag(tile, view, PointerButton::Primary);
    assert!(p.editor.scene().nodes.is_empty());
    let camera = p.editor.state().camera;
    let corner = Vec2::new(view.x + 200.0, view.y + 200.0);
    p.drag(corner, view, PointerButton::Secondary);
    assert_eq!(p.editor.state().camera, camera);
    assert!(p.bench.form().is_some());
}

#[test]
fn an_animation_picks_from_the_clips_of_its_model() {
    use quasar_editor::workbench::{clip_choices, property_request, property_rows};
    use quasar_ui::property::PropertyValue;
    let dir = tempfile::tempdir().unwrap();
    let model = json!({
        "asset": {"version": "2.0"},
        "accessors": [{"max": [1.5]}, {"max": [0.75]}],
        "animations": [
            {"name": "Walk", "samplers": [{"input": 1}, {"input": 0}]},
            {"samplers": [{"input": 1}]},
            {"name": "Run", "samplers": [{"input": 1}]}
        ]
    })
    .to_string();
    std::fs::write(dir.path().join("fox.gltf"), &model).unwrap();
    // The same in a binary file.
    let mut glb = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
    glb.extend((model.len() as u32).to_le_bytes());
    glb.extend(b"JSON");
    glb.extend(model.as_bytes());
    glb.extend(b"\x04\0\0\0BIN\0abcd");
    std::fs::write(dir.path().join("fox.glb"), glb).unwrap();
    let mut e = art_editor(dir.path());
    let act = |e: &mut Editor, line: &str| {
        let request = ActionRequest::parse_command(line).unwrap();
        e.perform(request).unwrap()
    };
    let listed = act(&mut e, "asset.clips path=fox.gltf");
    assert_eq!(listed["clips"][0], json!({"name": "Walk", "seconds": 1.5}));
    assert_eq!(listed["clips"][2], json!({"name": "Run", "seconds": 0.75}));
    assert_eq!(
        act(&mut e, "asset.clips path=fox.glb")["clips"],
        listed["clips"]
    );
    // Added to a scene, it moves at once.
    act(&mut e, "asset.instance path=fox.glb id=pet");
    assert!(e.scene().get("pet:Animation").is_some());
    act(
        &mut e,
        r#"node.create id=n components={"Mesh":{"shape":{"model":"fox.glb"}},"Animation":{}}"#,
    );
    let row = |e: &Editor| {
        let value = e.scene().get("n:Animation").unwrap();
        let full = quasar_editor::choices::complete(e.schema(), "Animation", value);
        let mut rows = property_rows(e.schema(), "n", "Animation", &full);
        clip_choices(e, "n", &mut rows);
        let row = rows.into_iter().find(|r| r.path.contains(".clip")).unwrap();
        let PropertyValue::Choice { options, selected } = row.value else {
            panic!("{:?}", row.value)
        };
        (row.path, options, selected)
    };
    let (path, options, selected) = row(&e);
    assert_eq!(options, ["(the first one)", "Walk", "Run"]);
    assert_eq!(selected, 0);
    let pick = PropertyValue::Choice {
        options: options.clone(),
        selected: 2,
    };
    let request = property_request(&e, &path, &pick).unwrap();
    e.perform(request).unwrap();
    assert_eq!(e.scene().get("n:Animation.clip"), Some(&json!("Run")));
    assert_eq!(row(&e).2, 2);
    let first = PropertyValue::Choice {
        options,
        selected: 0,
    };
    let request = property_request(&e, &path, &first).unwrap();
    e.perform(request).unwrap();
    assert_eq!(e.scene().get("n:Animation.clip"), Some(&json!("")));
    // A clip the model does not have stays as it is.
    e.act(quasar_editor::EditorAction::Edit(
        quasar_editor::EditCommand::SetField {
            address: "n:Animation.clip".into(),
            value: json!("Fly"),
        },
    ))
    .unwrap();
    let (_, options, selected) = row(&e);
    assert_eq!(options[selected], "Fly");
    // So does each layer.
    let layers = json!({"layers": {"neck": {"clip": ""}}});
    let mut rows = property_rows(e.schema(), "n", "AnimationLayers", &layers);
    clip_choices(&e, "n", &mut rows);
    let clip = rows.iter().find(|r| r.path.ends_with("neck.clip#name"));
    let options = ["(none)", "Walk", "Run"].map(str::to_owned).to_vec();
    let nothing = PropertyValue::Choice {
        options,
        selected: 0,
    };
    assert_eq!(clip.unwrap().value, nothing);
}

/// Particles play in the scene while it is edited, so the window has to be
/// drawn again and again; a still scene is not.
#[test]
fn particles_keep_the_window_going() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = art_editor(dir.path());
    let bench = Workbench::new(quasar_ui::Theme::modern());
    let keys = |e: &Editor| {
        let key = bench.paint_key(e);
        std::thread::sleep(std::time::Duration::from_millis(80));
        (key, bench.paint_key(e))
    };
    let act = |e: &mut Editor, line: &str| {
        e.perform(ActionRequest::parse_command(line).unwrap())
            .unwrap();
    };
    let (a, b) = keys(&e);
    assert_eq!(a, b);
    act(&mut e, r#"node.create id=fire components={"Particles":{}}"#);
    let (a, b) = keys(&e);
    assert_ne!(a, b);
    act(
        &mut e,
        r#"edit op=set_field address=fire:Particles.playing value=false"#,
    );
    let (a, b) = keys(&e);
    assert_eq!(a, b);
}

/// A picture becomes a sheet with clips, by pointer and keys alone.
#[cfg(feature = "tools")]
#[test]
fn sprite_sheets_are_made_in_the_window() {
    use quasar_editor::tools::sprites::{SheetDoc, SpritesPlugin};
    let dir = tempfile::tempdir().unwrap();
    let mut editor = art_editor(dir.path());
    editor.add_plugin(SpritesPlugin).unwrap();
    let mut p = Person::with(editor);
    p.screen = Rect::new(0.0, 0.0, 1800.0, 1800.0);
    p.wait();
    let choose = |p: &mut Person, asset: &str, item: &str| {
        let at = p.at(asset);
        p.press(at, PointerButton::Secondary);
        p.release(at, PointerButton::Secondary);
        let at = p.bench.menu_item_point(item).expect(item);
        p.click_at(at);
    };
    choose(&mut p, "asset:sign.png", "Cut into frames…");
    // The form comes with a guess: squares as high as the strip.
    p.click("button:form submit");
    let sheet = |p: &Person| {
        let (_, doc) = p.editor.active_as::<SheetDoc>().expect("a sheet is open");
        doc.sheet.clone()
    };
    assert_eq!(sheet(&p).frame, [32, 32]);

    // Smaller frames: the clip of all frames stays one.
    p.type_into("field:sprites.frames:width", "16");
    p.type_into("field:sprites.frames:height", "16");
    assert_eq!(sheet(&p).clips[0].1.frames, [0, 1, 2, 3, 4, 5, 6, 7]);

    // A clip of three frames, one of which tells the game something.
    p.click("button:+ Clip");
    p.type_into("field:sprites.clip.set:name", "run");
    p.type_into("field:sprites.clip.set:fps", "12");
    p.click("tile:sprites.frame.add:5");
    p.click("tile:sprites.frame.add:6");
    p.type_into("field:sprites.frame.set:event", "step");
    p.click("button:Earlier");
    let run = |p: &Person| sheet(p).clips[1].clone();
    let (name, clip) = run(&p);
    assert_eq!((name.as_str(), clip.fps), ("run", 12.0));
    assert_eq!(clip.frames, [0, 6, 5]);
    assert_eq!(clip.events.get(&1).map(String::as_str), Some("step"));

    // Times, and taking a frame out.
    p.type_into("field:sprites.frame.set:seconds", "0.5");
    assert_eq!(run(&p).1.times.len(), 3);
    p.click("button:Remove frame");
    let clip = run(&p).1;
    assert_eq!((clip.frames.len(), clip.times.len()), (2, 1));
    assert!(clip.events.is_empty());
    p.key("ctrl+z");
    assert_eq!(run(&p).1.frames, [0, 6, 5]);

    // The file reads as if written by hand.
    p.click("button:Save");
    let text = std::fs::read_to_string(dir.path().join("sign.sprites.json")).unwrap();
    assert!(text.contains("\"frame\": [16, 16]"), "{text}");
    assert!(text.contains("\"all\": { \"frames\": [0, 1, 2, 3, 4, 5, 6, 7] }"));
    assert!(text.contains("\"run\": { \"frames\": [0, 6, 5], \"fps\": 12, \"times\""));
    let read: quasar_components::SpriteSheet = serde_json::from_str(&text).unwrap();
    assert_eq!(read, sheet(&p));

    // Onto a node that shows something else.
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("asset.instance", json!({"path": "sign.png", "id": "hero"})).unwrap();
    act("sprites.use", json!({"clip": "run"})).unwrap();
    // What can't be is refused, and changes nothing.
    assert!(act("sprites.frames", json!({"width": 100})).is_err());
    assert!(act("sprites.frame.add", json!({"frame": 8})).is_err());
    assert!(act("sprites.clip.add", json!({"name": "run"})).is_err());
    assert_eq!(
        p.editor.scene().get("hero:Sprite.image"),
        Some(&json!("sign.sprites.json"))
    );
    assert_eq!(
        p.editor.scene().get("hero:Animation.clip"),
        Some(&json!("run"))
    );

    // A deleted file is kept aside, and says what still needs it.
    let delete = ActionRequest::new("asset.delete", json!({"path": "sign.sprites.json"}));
    let gone = p.editor.perform(delete).unwrap();
    assert_eq!(gone["uses"], 1);
    assert!(!dir.path().join("sign.sprites.json").exists());
    let kept = dir.path().join(gone["moved_to"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(kept).unwrap(), text);
}

#[cfg(all(feature = "tools", feature = "tilemap"))]
#[test]
fn tile_maps_are_made_in_the_window() {
    use quasar_editor::tools::tilemap::{Place, TileMapDoc, TilemapPlugin, tile_of};
    let dir = tempfile::tempdir().unwrap();
    let mut editor = art_editor(dir.path());
    editor.add_plugin(TilemapPlugin).unwrap();
    let mut p = Person::with(editor);
    p.screen = Rect::new(0.0, 0.0, 1800.0, 1800.0);
    p.wait();
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));

    // A map in a folder, with tiles of a picture outside of it.
    let args =
        json!({"path": "levels/one", "image": "sign.png", "tile_width": 16, "tile_height": 16});
    let made = act("tilemap.new", args.clone()).unwrap();
    assert_eq!(made["path"], "levels/one.tilemap.json");
    assert!(act("tilemap.new", args).is_err(), "never over another");
    act(
        "asset.instance",
        json!({"path": made["path"], "id": "level"}),
    )
    .unwrap();
    act("select", json!({"ids": ["level"]})).unwrap();
    act("tilemap.edit", json!({})).unwrap();
    act("panel.open", json!({"panel": "Tiles"})).unwrap();
    p.wait();
    let map = |p: &Person| {
        let (_, doc) = p.editor.active_as::<TileMapDoc>().expect("a map is open");
        assert!(doc.images.iter().all(Option::is_some));
        doc.map.clone()
    };
    assert_eq!(map(&p).tilesets[0].image, "../sign.png");
    assert_eq!(map(&p).tilesets[0].tile_count, 8);

    // Which tiles are solid is a click on them.
    p.click("button:Solid");
    p.click("tile:tilemap.property:3");
    let solid = |p: &Person| {
        let tiles = &map(p).tilesets[0].tiles;
        tiles.get(&2).is_some_and(|t| !t.properties.is_empty())
    };
    assert!(solid(&p));
    p.click("tile:tilemap.property:3");
    assert!(!solid(&p));
    p.click("tile:tilemap.property:3");
    p.click("button:Paint with");
    p.click("tile:tool.set:3");

    // A second layer, renamed.
    p.click("button:+ Tile layer");
    assert_eq!(map(&p).layers.len(), 2);
    p.type_into("field:tilemap.layer:name", "back");
    let names: Vec<String> = map(&p).layers.iter().map(|l| l.name.clone()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"back".to_owned()), "{names:?}");

    // The brush works where the node has the map: here tiles are half as
    // large and the map is moved.
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act(
        "edit",
        json!({"op": "set_field", "address": "level:TileMap.tile_size", "value": 0.5}),
    )
    .unwrap();
    act(
        "edit",
        json!({"op": "set_field", "address": "level:Transform.translation", "value": [10.0, 4.0, 0.0]}),
    )
    .unwrap();
    let place = Place::of(&p.editor);
    assert_eq!(place.node.as_deref(), Some("level"));
    let tile = tile_of(&place, ViewMode::TwoD, [11.2, 3.9, 0.0]);
    assert_eq!(tile, [2, 0]);
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("tilemap.paint", json!({"cells": [[2, 0], [3, 0]]})).unwrap();

    // Selecting something else puts the brush down.
    assert_eq!(p.editor.state().tool.as_deref(), Some("tilemap.paint"));
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("node.create", json!({"id": "other", "components": {}})).unwrap();
    act("select", json!({"ids": ["other"]})).unwrap();
    assert_eq!(p.editor.state().tool, None);
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("tilemap.edit", json!({"node": "level"})).unwrap();
    assert_eq!(p.editor.state().tool.as_deref(), Some("tilemap.paint"));
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));

    // Tiles in use stay; others can go.
    act("tilemap.tileset.add", json!({"image": "sign.png"})).unwrap();
    assert!(act("tilemap.tileset.remove", json!({"tileset": 0})).is_err());
    act("tilemap.tileset.remove", json!({"tileset": 1})).unwrap();
    act("doc.save", json!({})).unwrap();
    // Another level with these tiles knows which are solid.
    let next = json!({"path": "two", "image": "sign.png", "tile_width": 16, "tile_height": 16});
    act("tilemap.new", next).unwrap();
    let two = std::fs::read_to_string(dir.path().join("two.tilemap.json")).unwrap();
    assert!(two.contains("solid"), "{two}");
    // A new sprite is in front of the map's layers.
    act("asset.instance", json!({"path": "sign.png", "id": "sign"})).unwrap();
    act("node.add", json!({"kind": "sprite", "id": "plain"})).unwrap();
    for (id, layer) in [("sign", 2), ("plain", 2)] {
        let layer = json!(layer);
        assert_eq!(
            p.editor.scene().get(&format!("{id}:Sprite.layer")),
            Some(&layer)
        );
    }
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    // Coming back to the first, the brush paints on the layer the level is
    // on; the empty one comes before it.
    act("tilemap.edit", json!({"path": "levels/one.tilemap.json"})).unwrap();
    act("tilemap.layer.add", json!({"name": "sky", "index": 0})).unwrap();
    act("tilemap.edit", json!({"path": "two.tilemap.json"})).unwrap();
    act("tilemap.edit", json!({"path": "levels/one.tilemap.json"})).unwrap();
    let at = json!({"cells": [[2, 0], [3, 0]], "gid": 3});
    let painted = act("tilemap.paint", at).unwrap();
    let doc = map(&p);
    let tiles = quasar_editor::tools::tilemap::gid_at;
    let layer = painted["layer"].as_u64().unwrap() as u32;
    assert_eq!(tiles(&doc, layer, 2, 0), 3);
    assert_ne!(doc.layers[0].id, layer);
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("doc.save", json!({})).unwrap();
    let text = std::fs::read_to_string(dir.path().join("levels/one.tilemap.json")).unwrap();
    assert!(text.lines().all(|l| l.len() < 200), "{text}");
}

#[cfg(feature = "tools")]
#[test]
fn particle_effects_are_made_in_the_window() {
    use quasar_editor::tools::particles::{EffectDoc, ParticlesPlugin};
    let dir = tempfile::tempdir().unwrap();
    let mut editor = art_editor(dir.path());
    editor.add_plugin(ParticlesPlugin).unwrap();
    let mut p = Person::with(editor);
    p.screen = Rect::new(0.0, 0.0, 1400.0, 2400.0);
    p.wait();
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));

    // An effect that is made on a node moves into a file.
    act("view.mode", json!({"mode": "two_d"})).unwrap();
    let own = json!({"id": "lamp", "components": {"Transform": {}, "Particles": {"effect": {"rate": 7.0}}}});
    act("node.create", own).unwrap();
    let new = json!({"path": "effects/lamp", "node": "lamp"});
    act("particles.new", new).unwrap();
    let file = p.editor.scene().get("lamp:Particles.file");
    assert_eq!(file, Some(&json!("effects/lamp.particles.json")));
    let file = dir.path().join("effects/lamp.particles.json");
    let read = std::fs::read_to_string(&file).unwrap();
    assert_eq!(read, "{\n  \"rate\": 7\n}\n");

    // One from an example is made for the view that is open.
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("particles.new", json!({"path": "fire", "like": "fire"})).unwrap();
    act("doc.open", json!({"path": "fire.particles.json"})).unwrap();
    act("panel.open", json!({"panel": "Particles"})).unwrap();
    p.wait();
    let parts = |p: &Person| {
        let (_, doc) = p
            .editor
            .active_as::<EffectDoc>()
            .expect("an effect is open");
        doc.parts.clone()
    };
    assert!(parts(&p).len() == 3 && parts(&p).iter().all(|e| e.flat));
    p.click("button:Part 2");
    p.type_into("field:particles.set:rate", "12.5");
    assert_eq!(parts(&p)[1].rate, 12.5);
    let colors = parts(&p)[1].colors.len();
    p.click("button:+ Color");
    assert_eq!(parts(&p)[1].colors.len(), colors + 1);
    p.click("button:Behind");
    assert_eq!(parts(&p)[0].rate, 12.5);
    p.click("button:Remove part");
    assert!(parts(&p).len() == 2 && parts(&p).iter().all(|e| e.rate != 12.5));
    p.key("ctrl+z");
    assert_eq!(parts(&p).len(), 3);

    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    let color = json!({"at": 0, "color": [1.0, 0.5, 0.0, 1.0]});
    act("particles.color.set", color).unwrap();
    // What can't be is refused.
    assert!(act("particles.set", json!({"part": 3, "rate": 1})).is_err());
    assert!(act("particles.set", json!({"life": [1]})).is_err());
    assert!(act("particles.color.remove", json!({"at": 99})).is_err());
    assert!(act("particles.new", json!({"path": "fire"})).is_err());
    assert!(act("particles.new", json!({"path": "x", "like": "soup"})).is_err());
    assert_eq!(parts(&p)[0].colors[0], [1.0, 0.5, 0.0, 1.0]);

    // It reads back as it is.
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act("doc.save", json!({})).unwrap();
    act("doc.close", json!({"path": "fire.particles.json"})).unwrap();
    act("doc.open", json!({"path": "fire.particles.json"})).unwrap();
    assert_eq!(parts(&p)[0].rate, 12.5);
}

#[cfg(feature = "tools")]
#[test]
fn materials_are_made_in_the_window() {
    use quasar_editor::tools::materials::{MaterialDoc, MaterialsPlugin};
    let dir = tempfile::tempdir().unwrap();
    let mut editor = art_editor(dir.path());
    editor.add_plugin(MaterialsPlugin).unwrap();
    let mut p = Person::with(editor);
    p.screen = Rect::new(0.0, 0.0, 1400.0, 1600.0);
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));

    // What a node looks like moves into a file, and it stays as it was.
    let lamp = json!({"id": "lamp", "components": {"Transform": {},
        "Mesh": {"shape": "cube", "color": [1.0, 0.5, 0.0, 1.0], "emissive": [0.1, 0.0, 0.0]},
        "Material": {"metal": 1.0, "roughness": 0.2}}});
    act("node.create", lamp).unwrap();
    let steps = p.editor.session().undo_len();
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act(
        "material.new",
        json!({"path": "materials/lamp", "node": "lamp"}),
    )
    .unwrap();
    let file = dir.path().join("materials/lamp.material.json");
    let read = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        read,
        "{\n  \"color\": [1, 0.5, 0, 1],\n  \"emissive\": [0.1, 0, 0],\n  \"metal\": 1,\n  \"roughness\": 0.2\n}\n"
    );
    assert_eq!(p.editor.session().undo_len(), steps + 1);
    let get = |p: &Person, field: &str| p.editor.scene().get(field).cloned();
    assert_eq!(get(&p, "lamp:Mesh.color"), Some(json!([1, 1, 1, 1])));

    // Only the file counts now, so the inspector shows nothing else, and
    // opens it.
    let select = ActionRequest::new("select", json!({"ids": ["lamp"]}));
    p.editor.perform(select).unwrap();
    p.wait();
    let rough = "handle:lamp:Material.roughness@0";
    assert!(p.bench.part(rough).is_none());
    assert!(p.bench.part("file:lamp:Material.file").is_some());
    p.click("button:Edit material");
    p.wait();
    let now = |p: &Person| {
        let (_, doc) = p.editor.active_as::<MaterialDoc>().expect("it is open");
        doc.material.clone()
    };
    p.type_into("field:material.set:metal", "0.5");
    assert_eq!(now(&p).material.metal, 0.5);

    // While a number is dragged the material shows it, as one step.
    let from = p.at("handle:material.set:roughness@0");
    p.press(from, PointerButton::Primary);
    let held = ButtonState {
        down: true,
        pressed: false,
        released: false,
    };
    let mut before = now(&p).material.roughness;
    for x in [10.0, 20.0, 30.0] {
        let to = Vec2::new(from.x + x, from.y);
        let input = UiInput {
            pointer: Some(to),
            ..UiInput::default()
        };
        p.frame(input.with_button(PointerButton::Primary, held));
        let shown = now(&p).material.roughness;
        assert!(shown > before, "{shown} after {before}");
        before = shown;
    }
    p.release(Vec2::new(from.x + 30.0, from.y), PointerButton::Primary);
    assert_eq!(now(&p).material.roughness, before);
    p.key("ctrl+z");
    let undone = now(&p).material;
    assert_eq!((undone.roughness, undone.metal), (0.2, 0.5));

    // A picture is chosen from a list.
    p.click("file:material.set:texture");
    p.type_into("input:add", "si");
    assert_eq!(now(&p).texture, "sign.png");

    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    act(
        "material.set",
        json!({"normal_strength": 2, "tiles": [3, 1]}),
    )
    .unwrap();
    // What can't be is refused.
    assert!(act("material.set", json!({"tiles": [1]})).is_err());
    assert!(act("material.set", json!({"metal": "much"})).is_err());
    assert!(act("material.new", json!({"path": "materials/lamp"})).is_err());
    assert!(act("material.new", json!({"path": "x", "node": "lamp"})).is_err());
    assert!(act("material.new", json!({"path": "x", "like": "soup"})).is_err());
    assert!(!dir.path().join("x.material.json").exists());
    act("material.new", json!({"path": "gold", "like": "gold"})).unwrap();
    act("doc.save", json!({})).unwrap();
    let path = json!({"path": "materials/lamp.material.json"});
    act("doc.close", path.clone()).unwrap();
    act("doc.open", path).unwrap();
    let read = now(&p);
    assert_eq!((read.material.tiles, read.color[1]), ([3.0, 1.0], 0.5));
}

#[cfg(feature = "tools")]
#[test]
fn a_model_plays_its_animation_while_it_is_edited() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = art_editor(dir.path());
    (editor.add_plugin(quasar_editor::tools::clips::ClipsPlugin)).unwrap();
    let mut p = Person::with(editor);
    let mut act = |a: &str, args| p.editor.perform(ActionRequest::new(a, args));
    let fox = json!({"id": "fox", "components": {"Transform": {}, "Animation": {},
        "Mesh": {"shape": {"model": "ship.glb"}}}});
    act("node.create", fox).unwrap();
    let hero =
        json!({"id": "hero", "components": {"Transform": {}, "Animation": {}, "Sprite": {}}});
    act("node.create", hero).unwrap();
    // A sprite plays by itself.
    assert!(act("animation.preview", json!({"node": "hero"})).is_err());
    assert!(act("animation.preview", json!({"node": "nobody"})).is_err());
    act("select", json!({"ids": ["hero"]})).unwrap();
    p.wait();
    assert!(p.bench.part("button:Preview").is_none());
    let select = ActionRequest::new("select", json!({"ids": ["fox"]}));
    p.editor.perform(select).unwrap();
    p.wait();
    let steps = p.editor.session().undo_len();
    p.click("button:Preview");
    assert!(p.editor.animated().contains_key("fox"));
    // The window goes on drawing.
    let key = p.bench.paint_key(&p.editor);
    std::thread::sleep(std::time::Duration::from_millis(70));
    assert_ne!(p.bench.paint_key(&p.editor), key);
    p.click("button:Stop preview");
    assert!(p.editor.animated().is_empty());
    assert_eq!(p.editor.session().undo_len(), steps);
}

/// Two boxes and a light in a project with art, the first box selected.
fn boxes(dir: &std::path::Path) -> Person {
    let mut p = Person::with(art_editor(dir));
    for (id, at) in [("one", [1.0, 0.0, 0.0]), ("two", [5.0, 0.0, 0.0])] {
        let parts = json!({"Transform": {"translation": at}, "Mesh": {}});
        let add = json!({"id": id, "components": parts});
        let add = ActionRequest::new("node.create", add);
        p.editor.perform(add).unwrap();
    }
    p.frame(UiInput::default());
    p.select_row("one");
    p
}

#[test]
fn the_inspector_is_in_the_order_of_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    // The place first, then the fields as `Mesh` declares them.
    let fields = [
        "Transform.translation",
        "Transform.rotation#euler",
        "Transform.scale",
        "Mesh.shape",
        "Mesh.color",
        "Mesh.texture",
        "Mesh.emissive",
        "Mesh.unlit",
        "Mesh.shadows",
    ];
    let down = fields.map(|f| p.at(&format!("field:one:{f}")).y);
    assert!(down.is_sorted(), "{down:?}");
    // A click on a component's band folds it away.
    p.click("head:Transform");
    assert!(p.bench.part("field:one:Transform.scale").is_none());
    assert!(p.at("field:one:Mesh.shape").y < down[3]);
    p.click("head:Transform");
    assert!(p.bench.part("field:one:Transform.scale").is_some());
}

#[test]
fn dragging_a_number_shows_at_once_and_is_one_step() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    let get = |p: &Person, field: &str| p.editor.scene().get(field).cloned();
    p.editor
        .perform(ActionRequest::new("select", json!({"ids": ["two", "one"]})))
        .unwrap();
    p.frame(UiInput::default());
    let steps = p.editor.session().undo_len();
    // The letter before the second number.
    let from = p.at("handle:one:Transform.translation@1");
    p.press(from, PointerButton::Primary);
    let held = ButtonState {
        down: true,
        pressed: false,
        released: false,
    };
    let to = Vec2::new(from.x + 40.0, from.y);
    let input = UiInput {
        pointer: Some(to),
        ..UiInput::default()
    };
    p.frame(input.with_button(PointerButton::Primary, held));
    let up = |x: f64| Some(json!([x, 2.0, 0.0]));
    assert_eq!(get(&p, "one:Transform.translation"), up(1.0));
    assert_eq!(p.editor.session().undo_len(), steps, "only shown so far");
    p.release(to, PointerButton::Primary);
    // Both nodes moved up, and neither sideways, in one step.
    assert_eq!(get(&p, "one:Transform.translation"), up(1.0));
    assert_eq!(get(&p, "two:Transform.translation"), up(5.0));
    assert_eq!(p.editor.session().undo_len(), steps + 1);
    p.key("ctrl+z");
    assert_eq!(
        get(&p, "two:Transform.translation"),
        Some(json!([5.0, 0.0, 0.0]))
    );
}

#[test]
fn fields_of_several_nodes_show_where_they_differ() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    let places = |p: &Person| {
        ["one", "two"].map(|id| {
            let place = p.editor.scene().get(&format!("{id}:Transform.translation"));
            place.unwrap()[0].as_f64().unwrap()
        })
    };
    p.editor
        .perform(ActionRequest::new("select", json!({"ids": ["two", "one"]})))
        .unwrap();
    p.frame(UiInput::default());
    let shown = |p: &Person, name: &str| {
        let tree = p.bench.ui().access_tree();
        let field = tree
            .nodes
            .values()
            .find(|node| node.name == name && node.role == quasar_ui::AccessRole::TextInput);
        field.unwrap().value.clone().unwrap()
    };
    assert_eq!(shown(&p, "Translation x"), "");
    assert_eq!(shown(&p, "Translation y"), "0");

    // Dragging moves them together.
    let from = p.at("handle:one:Transform.translation@0");
    p.press(from, PointerButton::Primary);
    let held = ButtonState {
        down: true,
        pressed: false,
        released: false,
    };
    for x in [20.0, 40.0] {
        let input = UiInput {
            pointer: Some(from + Vec2::new(x, 0.0)),
            ..UiInput::default()
        };
        p.frame(input.with_button(PointerButton::Primary, held));
    }
    p.release(from + Vec2::new(40.0, 0.0), PointerButton::Primary);
    assert_eq!(places(&p), [3.0, 7.0]);

    // What is typed goes to both, also what the first had already.
    p.type_into("field:one:Transform.translation", "3");
    assert_eq!(places(&p), [3.0, 3.0]);
    assert_eq!(shown(&p, "Translation x"), "3");
}

#[test]
fn colours_and_files_are_chosen_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    let get = |p: &Person, field: &str| p.editor.scene().get(field).cloned();
    assert!(p.bench.part("reset:one:Mesh.color").is_none());
    p.click("swatch:one:Mesh.color");
    assert!(p.bench.picker_open());
    // The top right corner of the square is a full colour, of the first
    // hue as the box was grey.
    let picker = p.bench.part("picker").unwrap();
    let corner = Vec2::new(picker.right() - 9.0, picker.y + 9.0);
    p.click_at(corner);
    let red = get(&p, "one:Mesh.color").unwrap();
    assert!(
        red[0].as_f64() > Some(0.9) && red[1].as_f64() < Some(0.05),
        "{red}"
    );
    assert_eq!(red[3], json!(1.0));
    // What is behind it stays as it is, also when the whole click comes at
    // once.
    let unlit = p.at("field:one:Mesh.unlit");
    assert!(picker.contains(unlit));
    p.click_at(unlit);
    let both = ButtonState {
        down: false,
        pressed: true,
        released: true,
    };
    p.frame(
        UiInput {
            pointer: Some(unlit),
            ..UiInput::default()
        }
        .with_button(PointerButton::Primary, both),
    );
    p.frame(UiInput::default());
    assert_eq!(get(&p, "one:Mesh.unlit"), None);
    // A click elsewhere closes it, and the button takes the colour back.
    p.click("viewport");
    assert!(!p.bench.picker_open());
    p.select_row("one");
    p.click("reset:one:Mesh.color");
    assert_eq!(get(&p, "one:Mesh.color"), Some(json!([0.8, 0.8, 0.8, 1.0])));
    assert!(p.bench.part("reset:one:Mesh.color").is_none());

    // Only pictures are offered for a texture.
    p.click("file:one:Mesh.texture");
    p.type_into("input:add", "si");
    assert_eq!(get(&p, "one:Mesh.texture"), Some(json!("sign.png")));
    // A picture on a sprite that was a plain rectangle brings its size, and
    // one undo takes both back.
    let plain = json!({"id": "flat", "components": {"Transform": {}, "Sprite": {"tint": [0.2, 0.4, 1.0, 1.0]}}});
    p.editor
        .perform(ActionRequest::new("node.create", plain))
        .unwrap();
    p.frame(UiInput::default());
    p.select_row("flat");
    p.click("file:flat:Sprite.image");
    p.type_into("input:add", "si");
    assert_eq!(get(&p, "flat:Sprite.image"), Some(json!("sign.png")));
    assert_eq!(get(&p, "flat:Sprite.size"), Some(json!([2.0, 1.0])));
    assert_eq!(
        get(&p, "flat:Sprite.tint"),
        Some(json!([1.0, 1.0, 1.0, 1.0]))
    );
    p.key("ctrl+z");
    assert_eq!(
        get(&p, "flat:Sprite.tint"),
        Some(json!([0.2, 0.4, 1.0, 1.0]))
    );
    p.select_row("one");
    p.click("file:one:Mesh.texture");
    p.key("escape");
    assert!(!p.bench.add_open());
    p.click("reset:one:Mesh.texture");
    assert_eq!(get(&p, "one:Mesh.texture"), Some(json!("")));

    // What a camera draws is offered like a picture.
    let camera = json!({"id": "eye", "components": {"Transform": {}, "Camera": {}, "CameraPicture": {"name": "gate"}}});
    p.editor
        .perform(ActionRequest::new("node.create", camera))
        .unwrap();
    p.frame(UiInput::default());
    p.select_row("one");
    p.click("file:one:Mesh.texture");
    p.type_into("input:add", "gate");
    assert_eq!(get(&p, "one:Mesh.texture"), Some(json!("camera:gate")));
}

#[test]
fn every_component_of_the_engine_says_what_it_is_for() {
    let mut app = quasar_runtime::App::new();
    app.add_plugins(quasar_components::ComponentsPlugin);
    let registry = app.world().resource::<quasar_reflect::TypeRegistry>();
    let names = quasar_editor::Schema::components(registry).into_iter();
    let bare: Vec<_> = names
        .filter(|name| quasar_editor::about::about(name).is_none())
        .collect();
    assert!(bare.is_empty(), "add these to src/about.rs: {bare:?}");
}

#[test]
fn components_are_copied_between_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    let clipboard: Box<dyn quasar_ui::Clipboard> = Box::<quasar_ui::MemoryClipboard>::default();
    p.bench
        .set_clipboard(Arc::new(std::sync::Mutex::new(clipboard)));
    p.type_into("field:one:Mesh.color", "0.25");
    let menu = |p: &mut Person, component: &str, item: &str| {
        let head = p.at(&format!("head:{component}"));
        p.press(head, PointerButton::Secondary);
        p.release(head, PointerButton::Secondary);
        let item = p.bench.menu_item_point(item);
        p.click_at(item.expect("the menu has it"));
    };
    menu(&mut p, "Mesh", "Copy");
    p.select_row("two");
    menu(&mut p, "Transform", "Paste Mesh");
    let color = p.editor.scene().get("two:Mesh.color").cloned();
    assert_eq!(color, Some(json!([0.25, 0.8, 0.8, 1.0])));
    menu(&mut p, "Mesh", "Remove Mesh");
    assert!(p.editor.scene().get("two:Mesh").is_none());
}

#[test]
fn a_prefab_is_changed_in_the_inspector_and_opened() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    let level = json!({"path": dir.path().join("level.scene.json")});
    p.editor
        .perform(ActionRequest::new("scene.save", level))
        .unwrap();
    p.key("ctrl+z");
    p.key("ctrl+shift+z");
    // "Save as prefab" from the row's menu.
    let row = p.bench.tree_row_point("one").unwrap();
    p.press(row, PointerButton::Secondary);
    p.release(row, PointerButton::Secondary);
    let item = p.bench.menu_item_point("Save as prefab").unwrap();
    p.click_at(item);
    assert!(dir.path().join("prefabs/one.scene.json").is_file());
    // The node inside is folded until it is clicked, and a change to it is
    // a change to this one only.
    assert!(p.bench.part("field:one/one:Mesh.color").is_none());
    p.click("head:+one/one");
    assert!(p.bench.part("reset:one/one:Mesh.color").is_none());
    p.type_into("field:one/one:Mesh.color", "0.25");
    let overrides = |p: &Person| {
        let node = p.editor.scene().node("one").unwrap();
        node.instance.as_ref().unwrap().overrides.clone()
    };
    let made = overrides(&p);
    assert_eq!(made["one:Mesh.color"], json!([0.25, 0.8, 0.8, 1.0]));
    p.click("reset:one/one:Mesh.color");
    assert!(overrides(&p).is_empty());
    // Open shows the prefab, and the button above the tree goes back.
    p.click("button:prefab Open");
    assert!(p.editor.scene_before().is_some());
    p.click("button:Back");
    assert!(p.editor.scene_before().is_none());
    p.click("button:prefab Unpack");
    assert!(p.editor.scene().node("one").unwrap().instance.is_none());
}

#[test]
fn a_scale_keeps_its_proportions_when_it_is_linked() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    let scale = |p: &Person| p.editor.scene().get("one:Transform.scale").cloned();
    // A box is stretched to any size at first.
    let field = "field:one:Transform.scale";
    p.type_into(field, "2");
    assert_eq!(scale(&p), Some(json!([2.0, 1.0, 1.0])));
    p.click("link:one:Transform.scale");
    p.type_into(field, "6");
    assert_eq!(scale(&p), Some(json!([6.0, 3.0, 3.0])));
    p.click("link:one:Transform.scale");
    p.type_into(field, "1");
    assert_eq!(scale(&p), Some(json!([1.0, 3.0, 3.0])));
}

#[test]
fn a_long_inspector_scrolls_and_stays_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = boxes(dir.path());
    for component in ["Light", "Camera", "Sprite", "Text"] {
        let add = json!({"op": "set_component", "id": "one", "component": component, "value": {}});
        p.editor.perform(ActionRequest::new("edit", add)).unwrap();
    }
    p.frame(UiInput::default());
    let head = p.at("head:Transform");
    let button = p.at("button:Add component").y;
    let wheel = |p: &mut Person, y: f32| {
        p.frame(UiInput {
            pointer: Some(head),
            scroll: Vec2::new(0.0, y),
            ..UiInput::default()
        });
    };
    for _ in 0..100 {
        wheel(&mut p, -1.0);
    }
    let end = p.at("button:Add component").y;
    assert!(end < button && end < p.screen.height, "{button} to {end}");
    // An edit keeps the place; another node starts from its top.
    let edit = json!({"op": "set_field", "address": "one:Text.size", "value": 2.0});
    p.editor.perform(ActionRequest::new("edit", edit)).unwrap();
    p.frame(UiInput::default());
    assert_eq!(p.at("button:Add component").y, end);
    p.select_row("two");
    assert_eq!(p.at("head:Transform").y, head.y);
}
