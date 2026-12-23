//! Pong from the command line, without a window.
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

fn pong(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pong"))
        .current_dir(folder)
        .args(args)
        .output()
        .unwrap()
}

fn works(folder: &Path, args: &[&str]) {
    let output = pong(folder, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
}

fn fails(folder: &Path, args: &[&str]) {
    assert!(!pong(folder, args).status.success(), "{args:?}");
}

#[test]
fn a_replay_ends_like_the_game_it_recorded() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    for mode in [&[][..], &["--two-player"]] {
        let mut args = vec!["--headless", "--autoplay", "--ticks", "12000"];
        args.extend(["--record", "replay.json", "--state", "played.json"]);
        args.extend(["--screenshot", "played.png"]);
        args.extend(mode);
        works(folder, &args);
        let mut args = vec!["--headless", "--replay", "replay.json"];
        args.extend(["--state", "again.json", "--screenshot", "again.png"]);
        works(folder, &args);
        let read = |name: &str| std::fs::read(folder.join(name)).unwrap();
        assert_eq!(read("played.json"), read("again.json"));
        assert_eq!(read("played.png"), read("again.png"));
        let state: Value = serde_json::from_slice(&read("again.json")).unwrap();
        assert_eq!(state["ticks"], 12000);
        assert_ne!(state["longest_rally"], 0);
    }
}

#[test]
fn controls_are_written_changed_and_checked() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    works(folder, &["--write-default-bindings", "controls.json"]);
    let file = folder.join("controls.json");
    let mut controls: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let mut serve_with = |key: &str| {
        controls["bindings"]["actions"]["serve"] =
            serde_json::json!([{"type": "button", "button": {"Key": key}}]);
        std::fs::write(&file, controls.to_string()).unwrap();
    };
    serve_with("Enter");
    works(folder, &["--check-bindings", "controls.json"]);
    serve_with("NotAKey");
    fails(folder, &["--check-bindings", "controls.json"]);
    fails(folder, &["--headless", "--bindings", "controls.json"]);
}

#[test]
fn a_replay_of_another_version_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let replay = r#"{"version": 99, "mode": "Solo", "tick_hz": 120, "inputs": []}"#;
    std::fs::write(folder.join("replay.json"), replay).unwrap();
    fails(folder, &["--headless", "--replay", "replay.json"]);
}
