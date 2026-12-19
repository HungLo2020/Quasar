//! E5 gate: renaming an asset through an action fixes every reference in
//! every scene, headless.
use quasar_editor::{ActionRequest, Editor, OpenSchema};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn scene(text: Value) -> String {
    Scene::from_text(&text.to_string()).unwrap().to_text()
}

fn act(e: &mut Editor, action: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(action, args))
        .unwrap_or_else(|err| panic!("{action}: {err}"))
}

fn sprite(path: &str) -> Value {
    json!({"texture": {"$asset": path}})
}

#[test]
fn renaming_an_asset_fixes_every_reference() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let assets = root.join("assets");
    write(&assets.join("textures/a.png"), "png");
    write(
        &assets.join("props/crate.scene.json"),
        &scene(json!({"format": 1, "name": "crate", "nodes": [
            {"id": "box", "components": {"Sprite": sprite("textures/a.png")}}
        ]})),
    );
    let main = root.join("scenes/main.scene.json");
    write(
        &main,
        &scene(json!({"format": 1, "name": "main", "nodes": [
            {"id": "c1", "instance": {"scene": "props/crate.scene.json",
                "overrides": {"box:Sprite": sprite("textures/a.png")}}},
            {"id": "sign", "components": {"Sprite": sprite("textures/a.png")}}
        ]})),
    );
    let other = root.join("scenes/other.scene.json");
    write(
        &other,
        &scene(json!({"format": 1, "name": "other", "nodes": [
            {"id": "decal", "components": {"Sprite": {"layers": [sprite("textures/a.png")]}}}
        ]})),
    );

    let text = std::fs::read_to_string(&main).unwrap();
    let mut e = Editor::new(
        Scene::from_text(&text).unwrap(),
        Arc::new(OpenSchema),
        &assets,
    )
    .unwrap();
    e.set_project_root(Some(root.to_path_buf()));
    e.state_mut().scene_path = Some(main.clone());

    // Find references: two in the open scene, one in each other scene.
    let found = act(
        &mut e,
        "asset.references",
        json!({"path": "textures/a.png"}),
    );
    assert_eq!(found["open"].as_array().unwrap().len(), 2, "{found}");
    let files: Vec<&str> = found["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["file"].as_str().unwrap())
        .collect();
    assert_eq!(
        files,
        ["assets/props/crate.scene.json", "scenes/other.scene.json"]
    );

    // Rename the file.
    let r = act(
        &mut e,
        "asset.rename",
        json!({"from": "textures/a.png", "to": "textures/b.png"}),
    );
    assert_eq!(r["files"], 2);
    assert_eq!(r["references"], 4);
    assert!(assets.join("textures/b.png").exists() && !assets.join("textures/a.png").exists());
    for file in [&other, &assets.join("props/crate.scene.json")] {
        let text = std::fs::read_to_string(file).unwrap();
        assert!(
            text.contains("textures/b.png") && !text.contains("textures/a.png"),
            "{text}"
        );
    }
    let open = e.scene().to_text();
    assert!(open.contains("textures/b.png") && !open.contains("textures/a.png"));
    assert!(e.session().is_dirty());

    // Rename a folder: the prefab moves and the instance follows.
    act(
        &mut e,
        "asset.rename",
        json!({"from": "props", "to": "models/props"}),
    );
    assert!(assets.join("models/props/crate.scene.json").exists());
    assert_eq!(
        e.scene()
            .node("c1")
            .unwrap()
            .instance
            .as_ref()
            .unwrap()
            .scene,
        "models/props/crate.scene.json"
    );
    // Nothing left points at the old names anywhere.
    assert!(
        act(&mut e, "asset.references", json!({"path": "props"}))["files"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    act(&mut e, "scene.save", json!({}));
    let saved = std::fs::read_to_string(&main).unwrap();
    assert!(saved.contains("models/props/crate.scene.json") && saved.contains("textures/b.png"));

    // Undo takes the document edit back (the move on disk stays).
    act(&mut e, "undo", json!({}));
    assert_eq!(
        e.scene()
            .node("c1")
            .unwrap()
            .instance
            .as_ref()
            .unwrap()
            .scene,
        "props/crate.scene.json"
    );
    act(&mut e, "redo", json!({}));

    // Bad renames are refused before anything moves.
    for args in [
        json!({"from": "textures/b.png", "to": "../b.png"}),
        json!({"from": "missing.png", "to": "x.png"}),
        json!({"from": "models", "to": "models/inner"}),
    ] {
        assert!(
            e.perform(ActionRequest::new("asset.rename", args.clone()))
                .is_err(),
            "{args}"
        );
    }

    // Instance a prefab at a point.
    let r = act(
        &mut e,
        "asset.instance",
        json!({"path": "models/props/crate.scene.json", "at": [1, 2, 3]}),
    );
    assert_eq!(r["id"], "crate");
    assert_eq!(e.state().primary(), Some("crate"));
    assert_eq!(
        e.scene().get("crate:Transform.translation"),
        Some(&json!([1.0, 2.0, 3.0]))
    );
}
