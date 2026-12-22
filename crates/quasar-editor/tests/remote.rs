//! The same command list through the remote-control API and the console.
use quasar_editor::remote::{EditorExt, EditorHandle};
use quasar_editor::{DataSchema, EditCommand, EditSession, Editor};
use quasar_runtime::prelude::*;
use quasar_scene::{AssetFiles, Scene};
use quasar_tools::{RemoteControl, ToolsPlugin, console::execute};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture")
}

fn app() -> App {
    let schema =
        DataSchema::from_json(&std::fs::read_to_string(fixture().join("schema.json")).unwrap())
            .unwrap();
    let editor = Editor::new(
        Scene::new("fixture"),
        std::sync::Arc::new(schema),
        fixture().join("assets"),
    )
    .unwrap();
    let mut app = App::new();
    app.add_plugins(ToolsPlugin).add_editor(editor);
    app
}

fn call(app: &mut App, request: Value) -> Value {
    let line = RemoteControl::handle_now(app.world_mut(), &request.to_string());
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

#[test]
fn remote_control_builds_the_fixture_level_like_the_command_line() {
    let commands = EditCommand::parse_lines(
        &std::fs::read_to_string(fixture().join("level.commands")).unwrap(),
    )
    .unwrap();
    let mut app = app();
    let result = call(
        &mut app,
        json!({"cmd": "query", "name": "editor.apply", "args": serde_json::to_value(&commands).unwrap()}),
    );
    assert_eq!(result["applied"], commands.len());
    let history: Vec<EditCommand> = serde_json::from_value(call(
        &mut app,
        json!({"cmd": "query", "name": "editor.history"}),
    ))
    .unwrap();
    assert_eq!(history, commands);
    let rows = call(
        &mut app,
        json!({"cmd": "query", "name": "editor.hierarchy"}),
    );
    assert_eq!(rows[0]["id"], "arena");
    let lamp = call(
        &mut app,
        json!({"cmd": "query", "name": "editor.inspect", "args": {"id": "lamp"}}),
    );
    assert_eq!(lamp["Light"]["Light.range"], 14.5);

    // Same file as the command line writes for the same list.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("remote.scene.json");
    call(
        &mut app,
        json!({"cmd": "query", "name": "editor.save", "args": {"path": path}}),
    );
    let mut session = EditSession::new(
        Scene::new("fixture"),
        DataSchema::from_json(&std::fs::read_to_string(fixture().join("schema.json")).unwrap())
            .unwrap(),
        AssetFiles::folder(fixture().join("assets")),
    )
    .unwrap();
    session.apply_all(commands).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        session.scene().to_text()
    );

    // Refusals are errors and change nothing.
    let before = call(&mut app, json!({"cmd": "query", "name": "editor.scene"}));
    let line = RemoteControl::handle_now(
        app.world_mut(),
        &json!({"cmd": "query", "name": "editor.apply", "args": {"op": "set_field", "address": "lamp:Light.range", "value": "far"}}).to_string(),
    );
    assert!(line.contains("\"ok\":false"), "{line}");
    assert_eq!(
        call(&mut app, json!({"cmd": "query", "name": "editor.scene"})),
        before
    );
}

#[test]
fn console_commands_edit_undo_and_redo() {
    let mut app = app();
    let out = execute(
        app.world_mut(),
        "node.add room; node.add torch room; node.set torch:Light.range 3",
    );
    // Light must exist before a field write fills it from nothing: the
    // schema rejects a partial component.
    assert!(
        out[0].is_ok() && out[1].is_ok() && out[2].is_err(),
        "{out:?}"
    );
    let doc = app.world().resource::<EditorHandle>().lock();
    assert_eq!(doc.session().history().len(), 2);
    drop(doc);
    let out = execute(app.world_mut(), "edit.undo; edit.undo; edit.redo");
    assert!(out.iter().all(Result::is_ok), "{out:?}");
    let doc = app.world().resource::<EditorHandle>().lock();
    assert!(doc.scene().node("room").is_some());
    assert!(doc.scene().node("torch").is_none());
}

#[test]
fn actions_state_and_log_through_remote_control() {
    let mut app = app();
    let actions = call(&mut app, json!({"cmd": "query", "name": "editor.actions"}));
    let names: Vec<&str> = actions
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"node.create") && names.contains(&"play"));
    let out = call(
        &mut app,
        json!({"cmd": "query", "name": "editor.do", "args": [
            {"action": "node.create", "args": {"id": "room"}},
            {"action": "node.create", "args": {"id": "torch", "parent": "room"}},
            {"action": "select", "args": {"ids": ["room"]}},
            {"action": "gizmo.set", "args": {"mode": "scale"}}
        ]}),
    );
    assert_eq!(out[1]["id"], "torch");
    let state = call(&mut app, json!({"cmd": "query", "name": "editor.state"}));
    assert_eq!(state["selection"], json!(["room"]));
    assert_eq!(state["gizmo"]["mode"], "scale");
    let log = call(
        &mut app,
        json!({"cmd": "query", "name": "editor.log", "args": {"since": 2}}),
    );
    assert_eq!(log.as_array().unwrap().len(), 2);
    let line = RemoteControl::handle_now(
        app.world_mut(),
        &json!({"cmd": "query", "name": "editor.screenshot", "args": {"path": "x.png"}})
            .to_string(),
    );
    assert!(
        line.contains("\"ok\":false") && line.contains("screenshots need"),
        "{line}"
    );
    let out = execute(
        app.world_mut(),
        "editor.do node.duplicate ids=room; editor.do transform.translate ids=room delta=[1,0,0]",
    );
    assert!(
        out[0].as_ref().is_ok_and(|o| o.contains("room2")),
        "{out:?}"
    );
    assert!(
        out[1].as_ref().is_err_and(|e| e.contains("Transform")),
        "{out:?}"
    );
}
