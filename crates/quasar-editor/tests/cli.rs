//! The command line's action scripts, action list and headless server.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quasar-editor"));
    c.env_remove("QUASAR_PROJECT");
    c
}

#[test]
fn run_performs_an_action_script_and_saves() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("build.actions");
    std::fs::write(
        &script,
        "# build a room\n\
         {\"action\":\"node.create\",\"args\":{\"id\":\"room\"}}\n\
         {\"op\":\"add_node\",\"id\":\"torch\",\"parent\":\"room\"}\n\
         {\"action\":\"select\",\"args\":{\"ids\":[\"room\"]}}\n\
         {\"action\":\"node.duplicate\"}\n",
    )
    .unwrap();
    let out_path = dir.path().join("room.scene.json");
    let out = bin()
        .current_dir(dir.path())
        .args([
            "run",
            script.to_str().unwrap(),
            "--new",
            "room",
            "--out",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = std::fs::read_to_string(&out_path).unwrap();
    assert!(text.contains("\"torch2\""), "{text}");
    // A refused action fails the run and writes nothing.
    std::fs::write(
        &script,
        "{\"action\":\"node.delete\",\"args\":{\"ids\":[\"nope\"]}}\n",
    )
    .unwrap();
    let out = bin()
        .current_dir(dir.path())
        .args([
            "run",
            script.to_str().unwrap(),
            "--scene",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("action 1: no node 'nope'"));
}

#[test]
fn actions_lists_every_action_with_a_schema() {
    let out = bin().arg("actions").output().unwrap();
    assert!(out.status.success());
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let list = list.as_array().unwrap();
    // The built-ins, plus the domain tools' actions in builds that have them.
    for builtin in quasar_editor::catalog() {
        assert!(
            list.iter().any(|a| a["name"] == builtin.name.as_str()),
            "{}",
            builtin.name
        );
    }
    assert!(list.iter().all(|a| a["args"]["type"] == "object"));
    #[cfg(feature = "voxel")]
    assert!(list.iter().any(|a| a["name"] == "voxel.place"));
}

#[test]
fn serve_answers_remote_control_on_stdio_until_quit() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("level.scene.json");
    let mut child = bin()
        .current_dir(dir.path())
        .args(["--headless", "--stdio", "--scene", scene.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut call = |request: serde_json::Value| -> serde_json::Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let line = lines.next().unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let r = call(
        serde_json::json!({"id": 1, "cmd": "query", "name": "editor.do",
        "args": {"action": "node.create", "args": {"id": "lamp"}}}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let r = call(
        serde_json::json!({"id": 2, "cmd": "query", "name": "editor.do",
        "args": {"action": "scene.save"}}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let r = call(serde_json::json!({"id": 3, "cmd": "query", "name": "editor.state"}));
    assert_eq!(r["result"]["selection"], serde_json::json!(["lamp"]));
    assert_eq!(r["result"]["dirty"], false);
    call(serde_json::json!({"id": 4, "cmd": "quit"}));
    assert!(child.wait().unwrap().success());
    assert!(
        std::fs::read_to_string(&scene)
            .unwrap()
            .contains("\"lamp\"")
    );
}

#[test]
fn help_is_not_an_error() {
    for args in [&["--help"][..], &["help"], &["show", "-h"]] {
        let out = bin().args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("usage:"));
    }
}

#[test]
fn a_script_leaves_nothing_unsaved() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("level.scene.json");
    std::fs::write(dir.path().join("lib.rs"), "fn a() {}\n").unwrap();
    std::fs::write(
        dir.path().join("quasar.toml"),
        "main_scene = \"level.scene.json\"\n",
    )
    .unwrap();
    let script = dir.path().join("script");
    let write = r#"{"action": "code.write", "args": {"path": "lib.rs", "text": "fn b() {}\n", "save": false}}"#;
    let add = r#"{"action": "node.create", "args": {"id": "lamp"}}"#;
    std::fs::write(&script, format!("{add}\n{write}\n")).unwrap();
    let out = bin()
        .current_dir(dir.path())
        .args(["run", script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let code = std::fs::read_to_string(dir.path().join("lib.rs")).unwrap();
    assert_eq!(code, "fn b() {}\n");
    assert!(std::fs::read_to_string(&scene).unwrap().contains("lamp"));
}

/// The new editor after a reload may refuse the scene: the code has changed.
#[cfg(feature = "gui")]
#[test]
fn a_reload_that_fails_keeps_the_unsaved_scene() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reload-session.json");
    let twice = r#"{"format": 1, "name": "s", "nodes": [{"id": "a"}, {"id": "a"}]}"#;
    let session = quasar_editor::session::Session {
        unsaved_scene: Some(twice.into()),
        ..Default::default()
    };
    session.save(&file).unwrap();
    let shot = dir.path().join("shot.png");
    let out = bin()
        .current_dir(dir.path())
        .args(["screenshot", "--restore", file.to_str().unwrap(), "--out"])
        .arg(&shot)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let kept = quasar_editor::session::Session::load(&file).unwrap();
    assert_eq!(kept.unsaved_scene.as_deref(), Some(twice));
}

/// Answers come on the output alone, whatever else is printed, and unsaved
/// work outlives the client.
#[test]
fn mcp_keeps_unsaved_work_when_its_client_goes() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("level.scene.json");
    let mut child = bin()
        .current_dir(dir.path())
        .args(["mcp", "--scene", scene.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let add = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "node_create", "arguments": {"id": "lamp"}}});
    writeln!(stdin, "{add}").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let copies = std::fs::read_dir(dir.path().join(".quasar-recovery")).unwrap();
    assert_eq!(copies.count(), 2);
}
