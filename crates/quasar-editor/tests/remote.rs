//! The same command list through the remote-control API and the console.
use quasar_editor::remote::{EditorDocument, EditorExt};
use quasar_editor::{DataSchema, EditCommand, EditSession};
use quasar_runtime::prelude::*;
use quasar_scene::{DirAssets, Scene};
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
    let session = EditSession::new(
        Scene::new("fixture"),
        schema,
        DirAssets(fixture().join("assets")),
    )
    .unwrap();
    let mut app = App::new();
    app.add_plugins(ToolsPlugin).add_editor(EditorDocument {
        session,
        path: None,
    });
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
        DirAssets(fixture().join("assets")),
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
    let doc = app.world().resource::<EditorDocument>();
    assert_eq!(doc.session.history().len(), 2);
    let out = execute(app.world_mut(), "edit.undo; edit.undo; edit.redo");
    assert!(out.iter().all(Result::is_ok), "{out:?}");
    let doc = app.world().resource::<EditorDocument>();
    assert!(doc.session.scene().node("room").is_some());
    assert!(doc.session.scene().node("torch").is_none());
}
