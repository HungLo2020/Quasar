//! The project's editor binary knows the game's Rust types and the project.
use std::process::Command;

fn editor(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_editor"))
        .args(args)
        .env("QUASAR_PROJECT", concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
        .output()
        .expect("run the editor")
}

#[test]
fn project_and_scene_come_from_quasar_toml() {
    let out = editor(&["show"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "spinner\n  coin\n");
    let out = editor(&["project"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("editor-hello"));
}

#[test]
fn values_are_checked_against_the_game_types() {
    let dir = tempfile::tempdir().unwrap();
    let commands = dir.path().join("edit.commands");
    let out_scene = dir.path().join("out.scene.json");
    let scene = concat!(env!("CARGO_MANIFEST_DIR"), "/../scenes/main.scene.json");
    std::fs::write(
        &commands,
        r#"{"op":"set_field","address":"coin:Pickup.points","value":"lots"}"#,
    )
    .unwrap();
    let out = editor(&[
        "apply",
        "--commands",
        commands.to_str().unwrap(),
        "--scene",
        scene,
        "--out",
        out_scene.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected u32"));
    std::fs::write(
        &commands,
        r#"{"op":"set_field","address":"coin:Pickup.points","value":40}"#,
    )
    .unwrap();
    let out = editor(&[
        "apply",
        "--commands",
        commands.to_str().unwrap(),
        "--scene",
        scene,
        "--out",
        out_scene.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        std::fs::read_to_string(&out_scene)
            .unwrap()
            .contains("\"points\": 40")
    );
}

#[test]
fn schema_lists_registered_components_with_defaults() {
    let out = editor(&["schema"]);
    let schema: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        schema["components"]["Spin"],
        serde_json::json!({"speed": 0.0})
    );
    assert_eq!(schema["components"]["Pickup"]["points"], 10);
}
