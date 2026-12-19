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
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "camera\nsun\nground\nspinner\n  post\n  coin\ntitle\n"
    );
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

#[test]
fn play_step_stop_leaves_the_document_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("play.actions");
    let out_scene = dir.path().join("out.scene.json");
    std::fs::write(
        &script,
        "{\"action\":\"play\"}\n{\"action\":\"step\",\"args\":{\"ticks\":20}}\n{\"action\":\"stop\"}\n",
    )
    .unwrap();
    let out = editor(&[
        "run",
        script.to_str().unwrap(),
        "--out",
        out_scene.to_str().unwrap(),
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("{\"tick\":20}"), "{stdout}");
    assert!(stdout.contains("performed 3 actions\n"), "{stdout}");
    assert!(!out_scene.exists());

    // `stop` with `keep` writes the play world's values back as one edit.
    std::fs::write(
        &script,
        "{\"action\":\"step\",\"args\":{\"ticks\":20}}\n{\"action\":\"stop\",\"args\":{\"keep\":true}}\n",
    )
    .unwrap();
    let out = editor(&[
        "run",
        script.to_str().unwrap(),
        "--out",
        out_scene.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let scene: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out_scene).unwrap()).unwrap();
    let spinner = scene["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "spinner")
        .unwrap();
    let y = spinner["components"]["Transform"]["rotation"][1]
        .as_f64()
        .unwrap();
    assert!(y > 0.05, "the spinner turned: {spinner}");
}

/// The editor's viewport draws the scene with the game's own renderer
/// (`game/src/render.rs`): the coin's colour is in the screenshot.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_viewport_uses_the_game_renderer() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("editor.png");
    let out = editor(&["screenshot", "--out", png.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    // The coin: Pickup colour [1.0, 0.85, 0.1], lit by the game's renderer.
    let coin = buf[..info.buffer_size()]
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 150 && p[1] > 120 && p[2] < 60 && p[0] > p[2] + 100)
        .count();
    assert!(coin > 500, "{coin} coin-coloured pixels");
}
