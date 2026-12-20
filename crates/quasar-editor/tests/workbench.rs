//! E3 gate: a person driving the workbench (pointer and keys only) and the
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
}

impl Person {
    fn new() -> Self {
        let mut p = Self {
            bench: Workbench::default(),
            editor: editor(),
            screen: Rect::new(0.0, 0.0, 1600.0, 960.0),
            performed: Vec::new(),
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
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
            self.performed.push(request);
        }
        self.frame(UiInput::default());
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
    p.type_into("input:new_node", "spinner");
    assert_eq!(p.editor.state().primary(), Some("spinner"));
    p.type_into("input:new_node", "coin");
    assert_eq!(
        p.editor.scene().node("coin").unwrap().parent.as_deref(),
        Some("spinner")
    );
    // A component from the inspector, and a field typed into it.
    p.click("button:Add component");
    // The button opens a list of components; choose Spin.
    assert!(p.editor.scene().get("coin:Spin.speed").is_none());
    let spin = p.bench.menu_item_point("Spin").expect("Spin is offered");
    p.click_at(spin);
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
fn inspector_edits_are_field_actions() {
    let mut p = Person::new();
    p.type_into("input:new_node", "lamp");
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
