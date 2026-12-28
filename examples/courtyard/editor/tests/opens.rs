//! The yard opens in the editor, and plays there.
use quasar::editor::{ActionRequest, Editor, project::Project};
use serde_json::{Value, json};
use std::path::Path;

fn act(editor: &mut Editor, action: &str, args: Value) -> Value {
    let done = editor.perform(ActionRequest::new(action, args));
    done.unwrap_or_else(|e| panic!("{action}: {e}"))
}

#[test]
fn the_yard_opens_and_plays_in_the_editor() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut context = quasar::editor::game_context(courtyard::Courtyard).unwrap();
    context.project = Some(Project::load(root).unwrap());
    let file = root.join("scenes/yard.scene.json");
    let scene = quasar::editor::cli::load_or_new(&file).unwrap();
    let mut editor = context.editor(scene, Some(file)).unwrap();
    let problems: Vec<String> = editor.session().problems().collect();
    assert!(problems.is_empty(), "{problems:?}");
    // One of the hero's clips, which the guard's own file doesn't have.
    act(
        &mut editor,
        "edit",
        json!({"op": "set_field", "address": "guard:Animation.clip", "value": "Wave"}),
    );
    act(
        &mut editor,
        "animation.preview",
        json!({"node": "guard", "play": true}),
    );
    act(&mut editor, "undo", json!({}));
    act(&mut editor, "play", json!({}));
    act(&mut editor, "step", json!({"ticks": 30}));
    act(&mut editor, "stop", json!({}));
}
