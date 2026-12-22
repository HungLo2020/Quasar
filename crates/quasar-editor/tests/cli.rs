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
    assert!(text.contains("\"torch_copy\""), "{text}");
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
