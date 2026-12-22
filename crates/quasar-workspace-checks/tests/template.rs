//! The project template (`templates/game`) is `examples/editor-hello` with
//! the names changed, so the example's tests and CI build keep the template
//! working. Edit the example, then copy it over with the substitutions
//! below.

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rename(text: &str) -> String {
    text.replace("editor_hello", "mygame")
        .replace("editor-hello-editor", "mygame-editor")
        .replace("editor-hello", "mygame")
}

#[test]
fn template_sources_match_the_example() {
    for file in [
        "game/src/lib.rs",
        "game/src/main.rs",
        "game/src/render.rs",
        "game/src/components/mod.rs",
        "game/src/components/pickup.rs",
        "game/src/components/spin.rs",
        "game/src/systems/mod.rs",
        "game/src/systems/spin.rs",
        "editor/src/main.rs",
        "scenes/main.scene.json",
    ] {
        let example = fs::read_to_string(root().join("examples/editor-hello").join(file))
            .unwrap_or_else(|e| panic!("examples/editor-hello/{file}: {e}"));
        let template = fs::read_to_string(root().join("templates/game").join(file))
            .unwrap_or_else(|e| panic!("templates/game/{file}: {e}"));
        assert_eq!(
            rename(&example),
            template,
            "templates/game/{file} differs from examples/editor-hello/{file}; copy it over"
        );
    }
}

#[test]
fn template_never_lets_the_game_depend_on_the_editor() {
    let game = fs::read_to_string(root().join("templates/game/game/Cargo.toml")).unwrap();
    assert!(
        !game.contains("editor"),
        "the game package must not name the editor"
    );
    let workspace = fs::read_to_string(root().join("templates/game/Cargo.toml")).unwrap();
    assert!(
        workspace.contains("default-members = [\"game\"]"),
        "plain cargo build must build only the game"
    );
    let example = fs::read_to_string(root().join("examples/editor-hello/game/Cargo.toml")).unwrap();
    assert!(!example.contains("editor-gui") && !example.contains("\"editor\""));
}

#[test]
fn the_2d_template_runs_like_the_other_one() {
    let read = |path: &str| fs::read_to_string(root().join("templates").join(path)).unwrap();
    for file in ["game/src/main.rs", "game/src/render.rs"] {
        assert_eq!(
            read(&format!("game2d/{file}")),
            read(&format!("game/{file}")),
            "templates/game2d/{file} differs from templates/game/{file}; copy it over"
        );
    }
    assert!(!read("game2d/game/Cargo.toml").contains("editor"));
}
