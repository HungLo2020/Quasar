//! Editor actions: every built-in is described, parses and does what its
//! description says, headless.
use quasar_editor::{
    ActionRequest, DataSchema, Editor, EditorAction, PlayMode, SelectMode, SharedSchema, catalog,
};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::sync::Arc;

fn schema() -> SharedSchema {
    let mut s = DataSchema::default();
    s.components.insert(
        "Transform".into(),
        json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
    );
    s.components.insert("Light".into(), json!({"range": 8.0}));
    Arc::new(s)
}

fn editor() -> Editor {
    Editor::new(Scene::new("level"), schema(), ".").unwrap()
}

fn act(e: &mut Editor, line: &str) -> Result<Value, String> {
    e.perform(ActionRequest::from_value(serde_json::from_str(line).unwrap()).unwrap())
}

/// One instance of every built-in variant, so a new variant without a
/// catalog entry fails here.
fn samples() -> Vec<EditorAction> {
    use EditorAction as A;
    let ids = || Some(vec!["a".to_owned()]);
    vec![
        A::Edit(quasar_editor::EditCommand::RemoveNode { id: "a".into() }),
        A::Undo {},
        A::Redo {},
        A::SceneNew {
            name: "x".into(),
            path: None,
            discard: false,
            replace: false,
        },
        A::SceneOpen {
            path: "x".into(),
            discard: false,
        },
        A::SceneSave {
            path: None,
            force: false,
            replace: false,
        },
        A::SceneAutosave {},
        A::PanelFloat {
            panel: "Console".into(),
            rect: None,
        },
        A::PanelDock {
            panel: "Console".into(),
        },
        A::SceneRecover { discard: false },
        A::Select {
            ids: vec![],
            mode: SelectMode::Add,
        },
        A::SelectAll {},
        A::SelectNone {},
        A::NodeCreate {
            id: None,
            parent: None,
            name: None,
            components: Default::default(),
        },
        A::NodeAdd {
            kind: "cube".into(),
            id: None,
            parent: None,
            at: Some([1.0, 0.0, 0.0]),
        },
        A::NodeKinds {},
        A::NodeRename {
            id: "a".into(),
            to: "b".into(),
        },
        A::NodeCopy { ids: ids() },
        A::NodePaste {
            nodes: None,
            parent: None,
        },
        A::PrefabSave {
            id: None,
            path: Some("props/crate.scene.json".into()),
            replace: true,
        },
        A::PrefabOpen {
            id: Some("a".into()),
            path: None,
        },
        A::PrefabClose {},
        A::PrefabUnpack { ids: ids() },
        A::PrefabApply { id: None },
        A::NodeDelete { ids: ids() },
        A::NodeDuplicate { ids: ids() },
        A::NodeReparent {
            ids: ids(),
            parent: None,
            before: None,
            keep_local: false,
        },
        A::Translate {
            ids: ids(),
            delta: [0.0; 3],
        },
        A::Rotate {
            ids: ids(),
            axis: [0.0, 1.0, 0.0],
            degrees: 1.0,
        },
        A::Scale {
            ids: ids(),
            factor: [1.0; 3],
        },
        A::CameraSet {
            camera: Default::default(),
        },
        A::CameraFocus { ids: ids() },
        A::CameraOrbit {
            yaw: 0.0,
            pitch: 0.0,
        },
        A::CameraPan {
            right: 0.0,
            up: 0.0,
        },
        A::CameraZoom { factor: 1.0 },
        A::CameraLook {
            yaw: 0.0,
            pitch: 0.0,
        },
        A::CameraFly {
            right: 0.0,
            up: 0.0,
            forward: 1.0,
        },
        A::CameraSide {
            side: quasar_editor::ViewSide::Top,
        },
        A::CameraToNode {
            id: Some("a".into()),
        },
        A::NodeToCamera { ids: ids() },
        A::NodeDrop { ids: ids() },
        A::ViewMode {
            mode: quasar_editor::ViewMode::TwoD,
        },
        A::GizmoSet {
            mode: None,
            space: None,
            snap: None,
        },
        A::NodeHide {
            ids: ids(),
            hidden: true,
        },
        A::NodeLock {
            ids: ids(),
            locked: true,
        },
        A::FilterSet {
            text: String::new(),
        },
        A::AssetsFolder {
            path: String::new(),
        },
        A::AssetReferences {
            path: "a.png".into(),
        },
        A::AssetClips {
            path: "a.glb".into(),
        },
        A::AssetSheet {
            path: "a.png".into(),
            width: 16,
            height: 16,
            margin: 0,
            spacing: 0,
        },
        A::ViewUi { shown: false },
        A::AssetRename {
            from: "a.png".into(),
            to: "b.png".into(),
        },
        A::AssetDelete {
            path: "a.png".into(),
        },
        A::AssetInstance {
            path: "p.scene.json".into(),
            id: None,
            parent: None,
            at: None,
        },
        A::LayoutSet {
            layout: Value::Null,
        },
        A::PanelOpen {
            panel: "Terminal".into(),
            target: Some("Inspector".into()),
            side: Some(quasar_ui::dock::DockSide::Bottom),
        },
        A::PanelClose {
            panel: "Terminal".into(),
        },
        A::PanelMove {
            panel: "Terminal".into(),
            target: None,
            side: quasar_ui::dock::DockSide::Right,
        },
        A::Play { process: false },
        A::Pause {},
        A::Step { ticks: 1 },
        A::Stop { keep: false },
        A::PlayView {
            view: quasar_editor::PlayView::Scene,
        },
        A::PlayState {
            set: None,
            push: Some("Screen::Paused".into()),
            leave: None,
        },
        A::ViewLevel {
            level: "cave".into(),
        },
        A::PlayFocus { focused: true },
        A::PlayInput {
            events: vec![quasar_input::InputCommand::CursorLeave],
        },
        A::DocOpen {
            path: "a.structure.json".into(),
            kind: None,
            activate: true,
        },
        A::DocEdit {
            path: None,
            op: json!({}),
        },
        A::DocSave {
            path: None,
            force: false,
        },
        A::DocReload {
            path: "a.structure.json".into(),
        },
        A::DocCheck {},
        A::DocAutosave {},
        A::DocRecover {
            path: "a.structure.json".into(),
            discard: false,
        },
        A::DocClose {
            path: "a.structure.json".into(),
            discard: false,
        },
        A::DocList {},
        A::ToolSelect { tool: None },
        A::ToolSet {
            tool: "voxel.place".into(),
            settings: json!({}),
        },
        A::Stats {},
        A::ThemeSet {
            name: "light".into(),
        },
        A::ShortcutSet {
            chord: "ctrl+b".into(),
            action: None,
        },
        A::Screenshot {
            path: "x.png".into(),
            width: None,
            height: None,
        },
    ]
}

#[test]
fn every_action_is_described_and_round_trips() {
    let catalog = catalog();
    let names: Vec<String> = samples().iter().map(EditorAction::name).collect();
    assert_eq!(names.len(), catalog.len(), "catalog and variants differ");
    for (action, name) in samples().into_iter().zip(&names) {
        let info = catalog
            .iter()
            .find(|i| &i.name == name)
            .unwrap_or_else(|| panic!("{name} missing from the catalog"));
        assert!(!info.description.is_empty(), "{name} has no description");
        assert!(info.args.is_object(), "{name} has no argument schema");
        assert_eq!(info.edits_scene, action.edits_scene(), "{name}");
        let request: ActionRequest = action.clone().into();
        assert_eq!(
            request.builtin().unwrap(),
            Some(action),
            "{name} does not round-trip"
        );
    }
}

#[test]
fn bare_commands_and_missing_args_parse() {
    let script = "# a script\n{\"op\":\"add_node\",\"id\":\"a\"}\n{\"action\":\"select.all\"}\n{\"action\":\"node.delete\"}\n";
    let requests = ActionRequest::parse_lines(script).unwrap();
    assert_eq!(requests.len(), 3);
    let mut e = editor();
    e.perform_all(requests).unwrap();
    assert!(e.scene().nodes.is_empty());
    assert!(act(&mut e, r#"{"action":"select","args":{"ids":"a"}}"#).is_err());
    assert!(
        act(&mut e, r#"{"action":"no.such"}"#)
            .unwrap_err()
            .contains("unknown action")
    );
    assert_eq!(e.log().len(), 5);
    assert!(!e.log()[4].ok);
}

#[test]
fn create_duplicate_and_undo_as_one_step() {
    let mut e = editor();
    let r = act(
        &mut e,
        r#"{"action":"node.create","args":{"name":"lamp","components":{"Light":{"range":3.0}}}}"#,
    )
    .unwrap();
    assert_eq!(r["id"], "lamp");
    act(
        &mut e,
        r#"{"action":"node.create","args":{"id":"bulb","parent":"lamp"}}"#,
    )
    .unwrap();
    act(&mut e, r#"{"action":"select","args":{"ids":["lamp"]}}"#).unwrap();
    let r = act(&mut e, r#"{"action":"node.duplicate"}"#).unwrap();
    assert_eq!(r["ids"], json!(["lamp2"]));
    assert_eq!(
        e.scene().node("bulb2").unwrap().parent.as_deref(),
        Some("lamp2")
    );
    assert_eq!(e.scene().get("lamp2:Light.range"), Some(&json!(3.0)));
    assert_eq!(e.state().selection, vec!["lamp2"]);
    act(&mut e, r#"{"action":"undo"}"#).unwrap();
    assert!(e.scene().node("lamp2").is_none() && e.scene().node("bulb2").is_none());
    assert!(
        e.state().selection.is_empty(),
        "selection of removed nodes is dropped"
    );
    // A refused batch changes nothing.
    let before = e.scene().clone();
    assert!(act(&mut e, r#"{"action":"edit","args":{"op":"batch","commands":[{"op":"add_node","id":"x"},{"op":"add_node","id":"x"}]}}"#).is_err());
    assert_eq!(e.scene(), &before);
}

#[test]
fn transforms_move_in_world_space_through_parents() {
    let mut e = editor();
    act(&mut e, r#"{"action":"node.create","args":{"id":"p","components":{"Transform":{"translation":[10,0,0],"rotation":[0,0.7071068,0,0.7071068],"scale":[2,2,2]}}}}"#).unwrap();
    act(&mut e, r#"{"action":"node.create","args":{"id":"c","parent":"p","components":{"Transform":{"translation":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1]}}}}"#).unwrap();
    act(
        &mut e,
        r#"{"action":"transform.translate","args":{"ids":["c"],"delta":[0,0,-2]}}"#,
    )
    .unwrap();
    // World -Z 2 is the parent's local +X 1 (rotated 90 degrees about Y, scaled 2).
    let t = e.scene().get("c:Transform.translation").unwrap();
    let t: Vec<f64> = t
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert!((t[0] - 1.0).abs() < 1e-4 && t[2].abs() < 1e-4, "{t:?}");
    act(
        &mut e,
        r#"{"action":"transform.scale","args":{"ids":["p","c"],"factor":[0.5,0.5,0.5]}}"#,
    )
    .unwrap();
    assert_eq!(
        e.scene().get("p:Transform.scale"),
        Some(&json!([1.0, 1.0, 1.0]))
    );
    assert_eq!(
        e.scene().get("c:Transform.scale"),
        Some(&json!([1.0, 1.0, 1.0])),
        "children of a moved parent are not moved twice"
    );
}

#[test]
fn camera_selection_and_view_state() {
    let mut e = editor();
    act(&mut e, r#"{"action":"node.create","args":{"id":"a","components":{"Transform":{"translation":[4,0,0],"rotation":[0,0,0,1],"scale":[1,1,1]}}}}"#).unwrap();
    act(&mut e, r#"{"action":"node.create","args":{"id":"b","components":{"Transform":{"translation":[-4,0,0],"rotation":[0,0,0,1],"scale":[1,1,1]}}}}"#).unwrap();
    act(&mut e, r#"{"action":"select","args":{"ids":["a","b"]}}"#).unwrap();
    act(
        &mut e,
        r#"{"action":"select","args":{"ids":["a"],"mode":"toggle"}}"#,
    )
    .unwrap();
    assert_eq!(e.state().selection, vec!["b"]);
    act(
        &mut e,
        r#"{"action":"camera.focus","args":{"ids":["a","b"]}}"#,
    )
    .unwrap();
    assert_eq!(e.state().camera.target, [0.0, 0.0, 0.0]);
    act(&mut e, r#"{"action":"camera.zoom","args":{"factor":0.5}}"#).unwrap();
    act(&mut e, r#"{"action":"view.mode","args":{"mode":"two_d"}}"#).unwrap();
    act(
        &mut e,
        r#"{"action":"camera.pan","args":{"right":0.5,"up":0.0}}"#,
    )
    .unwrap();
    assert!(e.state().camera.target[0] > 0.0);
    act(
        &mut e,
        r#"{"action":"gizmo.set","args":{"mode":"rotate","snap":true}}"#,
    )
    .unwrap();
    act(&mut e, r#"{"action":"node.hide","args":{"hidden":true}}"#).unwrap();
    let state = e.state_json();
    assert_eq!(state["gizmo"]["mode"], "rotate");
    assert_eq!(state["hidden"], json!(["b"]));
    assert_eq!(state["dirty"], true);
    // Play mode without a game is refused, and changes nothing.
    assert!(
        act(&mut e, r#"{"action":"play"}"#)
            .unwrap_err()
            .contains("play mode needs the game")
    );
    assert_eq!(e.state().play.mode, PlayMode::Stopped);
}

#[test]
fn save_and_open_resolve_against_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor();
    e.set_project_root(Some(dir.path().to_path_buf()));
    e.set_log_file(Some(dir.path().join(".quasar/editor-history.jsonl")));
    act(&mut e, r#"{"action":"node.create","args":{"id":"a"}}"#).unwrap();
    act(
        &mut e,
        r#"{"action":"scene.save","args":{"path":"scenes/one.scene.json"}}"#,
    )
    .unwrap();
    assert!(dir.path().join("scenes/one.scene.json").is_file());
    act(&mut e, r#"{"action":"scene.new","args":{"name":"two"}}"#).unwrap();
    assert!(e.scene().nodes.is_empty());
    assert!(act(&mut e, r#"{"action":"scene.save"}"#).is_err());
    act(
        &mut e,
        r#"{"action":"scene.open","args":{"path":"scenes/one.scene.json"}}"#,
    )
    .unwrap();
    assert!(e.scene().node("a").is_some());
    let log = std::fs::read_to_string(dir.path().join(".quasar/editor-history.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 5);
    let replay = ActionRequest::parse_lines(
        &log.lines()
            .map(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                json!({"action": v["action"], "args": v["args"]}).to_string()
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    assert_eq!(
        replay.len(),
        5,
        "the history log replays as an action script"
    );
}

#[test]
fn panels_open_close_and_move_by_action() {
    use quasar_ui::dock::DockSide;
    let mut e = Editor::new(
        Scene::new("level"),
        Arc::new(DataSchema::default()),
        std::env::temp_dir(),
    )
    .unwrap();
    let mut go = |line: &str| e.perform(ActionRequest::parse_command(line).unwrap());
    // The Terminal to the right edge of the window.
    go("panel.move panel=Terminal side=right").unwrap();
    let layout = go("panel.close panel=History").unwrap();
    assert!(
        !layout["panels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "History")
    );
    assert!(go("panel.close panel=Viewport").is_err());
    assert!(go("panel.close panel=History").is_err(), "already closed");
    go("panel.open panel=History target=Inspector side=top").unwrap();
    assert!(go("panel.move panel=Scene target=Nope side=left").is_err());
    let layout = e.dock_layout().unwrap();
    assert_eq!(
        layout.placement("History"),
        Some(("Inspector".into(), DockSide::Top))
    );
    let quasar_ui::dock::DockNode::Split { second, .. } = &layout.root else {
        panic!("a split");
    };
    assert_eq!(**second, quasar_ui::dock::DockNode::tabs(&["Terminal"]));
}

#[test]
fn panels_float_into_windows_and_dock_back_by_action() {
    let mut e = Editor::new(
        Scene::new("level"),
        Arc::new(DataSchema::default()),
        std::env::temp_dir(),
    )
    .unwrap();
    let mut go = |line: &str| e.perform(ActionRequest::parse_command(line).unwrap());
    go("panel.float panel=Inspector").unwrap();
    assert!(
        go("panel.float panel=Viewport").is_err(),
        "the viewport stays"
    );
    let state = e.state_json();
    let floating = &state["layout"]["floating"];
    assert_eq!(floating[0]["root"]["tabs"]["panels"], json!(["Inspector"]));
    let layout = e.dock_layout().unwrap();
    assert!(layout.contains("Inspector") && !layout.in_tree("Inspector"));
    // Saved layouts keep their floats; older ones (no `floating`) load.
    let back: quasar_ui::dock::DockLayout =
        serde_json::from_value(state["layout"].clone()).unwrap();
    assert_eq!(back, layout);
    let old: quasar_ui::dock::DockLayout =
        serde_json::from_value(json!({"root": {"tabs": {"panels": ["Scene"], "active": 0}}}))
            .unwrap();
    assert!(old.floating.is_empty());
    let mut go = |line: &str| e.perform(ActionRequest::parse_command(line).unwrap());
    assert!(go("panel.dock panel=Scene").is_err(), "not floating");
    go("panel.dock panel=Inspector").unwrap();
    let layout = e.dock_layout().unwrap();
    assert!(layout.in_tree("Inspector"));
    assert!(layout.floating.is_empty());
    assert!(e.state_json()["layout"].get("floating").is_none());
}

#[test]
fn scene_recovery_copies_survive_a_crash() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("level.scene");
    let open = |dir: &std::path::Path| {
        let mut e = Editor::new(Scene::new("level"), schema(), dir).unwrap();
        e.state_mut().scene_path = Some(file.clone());
        e.check_scene_recovery();
        e
    };
    let mut e = open(dir.path());
    act(&mut e, r#"{"action": "scene.save"}"#).unwrap();
    assert_eq!(
        act(&mut e, r#"{"action": "scene.autosave"}"#).unwrap(),
        json!(false),
        "nothing unsaved"
    );
    act(&mut e, r#"{"action": "node.create", "args": {"id": "lamp", "components": {"Light": {"range": 8.0}}}}"#).unwrap();
    assert_eq!(
        act(&mut e, r#"{"action": "scene.autosave"}"#).unwrap(),
        json!(true)
    );
    assert_eq!(
        act(&mut e, r#"{"action": "scene.autosave"}"#).unwrap(),
        json!(false),
        "unchanged since"
    );
    // The editor stops without saving.
    drop(e);
    let mut e = open(dir.path());
    assert!(e.scene().node("lamp").is_none(), "the file is untouched");
    let offer = e.scene_recovery().cloned().expect("a copy is offered");
    assert_eq!(offer.nodes, 1);
    assert_eq!(e.state_json()["recovery"]["nodes"], json!(1));
    // While it is offered, autosave leaves it alone.
    act(
        &mut e,
        r#"{"action": "node.create", "args": {"id": "other"}}"#,
    )
    .unwrap();
    assert_eq!(
        act(&mut e, r#"{"action": "scene.autosave"}"#).unwrap(),
        json!(false)
    );
    act(&mut e, r#"{"action": "scene.recover"}"#).unwrap();
    assert!(e.scene().node("lamp").is_some(), "the copy came back");
    assert!(e.session().is_dirty(), "as unsaved changes");
    assert!(e.scene_recovery().is_none());
    assert!(
        act(&mut e, r#"{"action": "scene.recover"}"#).is_err(),
        "nothing left to recover"
    );
    // Saving deletes the copy: the next editor is offered nothing.
    act(&mut e, r#"{"action": "scene.save"}"#).unwrap();
    drop(e);
    let e = open(dir.path());
    assert!(e.scene_recovery().is_none());
    let saved = Scene::from_text(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(saved.node("lamp").is_some());
}

#[test]
fn discarded_and_closed_scene_copies_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("level.scene");
    let mut e = Editor::new(Scene::new("level"), schema(), dir.path()).unwrap();
    e.state_mut().scene_path = Some(file.clone());
    act(&mut e, r#"{"action": "scene.save"}"#).unwrap();
    act(
        &mut e,
        r#"{"action": "node.create", "args": {"id": "lamp"}}"#,
    )
    .unwrap();
    assert_eq!(e.autosave().unwrap(), ["scene"]);
    drop(e);
    let mut e = Editor::new(Scene::new("level"), schema(), dir.path()).unwrap();
    e.state_mut().scene_path = Some(file.clone());
    e.check_scene_recovery();
    act(
        &mut e,
        r#"{"action": "scene.recover", "args": {"discard": true}}"#,
    )
    .unwrap();
    assert!(e.scene_recovery().is_none());
    assert!(e.scene().node("lamp").is_none());
    e.check_scene_recovery();
    assert!(e.scene_recovery().is_none(), "the copy is gone");
    // A normal close drops this editor's own copy.
    act(
        &mut e,
        r#"{"action": "node.create", "args": {"id": "lamp"}}"#,
    )
    .unwrap();
    e.autosave_scene().unwrap();
    e.drop_scene_copy();
    e.check_scene_recovery();
    assert!(e.scene_recovery().is_none());
}
