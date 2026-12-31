//! Prefabs: saving a part of a scene as one, changing one use of it,
//! changing all of them, and taking one apart again.
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn editor(dir: &Path) -> Editor {
    let mut s = DataSchema::default();
    let place = json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]});
    s.components.insert("Transform".into(), place);
    s.components
        .insert("Mesh".into(), json!({"shape": "cube", "color": [1.0, 1.0]}));
    let mut e = Editor::new(Scene::new("level"), Arc::new(s), dir).unwrap();
    let at = |x: f64| json!({"translation": [x, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]});
    let big = |x: f64| {
        let mut place = at(x);
        place["scale"] = json!([2.0, 1.0, 1.0]);
        place
    };
    // A crate with a lid, and a group that holds two posts.
    for (id, parent, components) in [
        (
            "crate",
            None,
            json!({"Transform": big(3.0), "Mesh": {"shape": "cube", "color": [1.0, 1.0]}}),
        ),
        (
            "lid",
            Some("crate"),
            json!({"Transform": at(0.5), "Mesh": {"shape": "cube", "color": [1.0, 1.0]}}),
        ),
        ("fence", None, json!({"Transform": at(7.0)})),
        (
            "post",
            Some("fence"),
            json!({"Transform": at(1.0), "Mesh": {"shape": "cube", "color": [1.0, 1.0]}}),
        ),
        (
            "post2",
            Some("fence"),
            json!({"Transform": at(2.0), "Mesh": {"shape": "cube", "color": [1.0, 1.0]}}),
        ),
    ] {
        let node = json!({"id": id, "parent": parent, "components": components});
        run(&mut e, "node.create", node);
    }
    let level = dir.join("level.scene.json");
    run(&mut e, "scene.save", json!({"path": level}));
    e
}

fn run(e: &mut Editor, action: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(action, args)).unwrap()
}

fn refused(e: &mut Editor, action: &str, args: Value) -> String {
    e.perform(ActionRequest::new(action, args)).unwrap_err()
}

/// What the game would see: each node with where it is.
fn world(e: &Editor) -> Vec<(String, Value)> {
    let assets = quasar_scene::AssetFiles::folder(e.assets_root());
    let nodes = e.scene().flatten(&assets).unwrap();
    let x = |n: &quasar_scene::FlatNode| n.components["Transform"]["translation"][0].clone();
    nodes.iter().map(|n| (n.path.clone(), x(n))).collect()
}

#[test]
fn a_node_becomes_a_prefab_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    let before = e.scene().clone();
    let saved = run(&mut e, "prefab.save", json!({"id": "crate"}));
    assert_eq!(saved["path"], "prefabs/crate.scene.json");
    assert_eq!(saved["nodes"], 2);
    // The node keeps its place, and the prefab starts at 0.
    let place = e.scene().get("crate:Transform.translation");
    assert_eq!(place, Some(&json!([3.0, 0.0, 0.0])));
    assert!(e.scene().node("lid").is_none());
    let text = std::fs::read_to_string(dir.path().join("prefabs/crate.scene.json")).unwrap();
    let prefab = Scene::from_text(&text).unwrap();
    assert_eq!(
        prefab.get("crate:Transform.translation"),
        Some(&json!([0.0, 0.0, 0.0]))
    );
    // Its size is the prefab's, so that the next one is as big.
    let size = json!([2.0, 1.0, 1.0]);
    assert_eq!(prefab.get("crate:Transform.scale"), Some(&size));
    let one = json!([1.0, 1.0, 1.0]);
    assert_eq!(e.scene().get("crate:Transform.scale"), Some(&one));
    // One step back brings the nodes back.
    run(&mut e, "undo", json!({}));
    assert_eq!(e.scene().nodes, before.nodes);

    // A second one takes a free name; a name that is taken is refused.
    let saved = run(&mut e, "prefab.save", json!({"id": "crate"}));
    assert_eq!(saved["path"], "prefabs/crate2.scene.json");
    let again = refused(&mut e, "prefab.save", json!({"id": "crate"}));
    assert!(again.contains("already"), "{again}");
    let taken = json!({"id": "fence", "path": "prefabs/crate.scene.json"});
    assert!(refused(&mut e, "prefab.save", taken).contains("replace"));

    // A folder is enough, too.
    let there = json!({"id": "post", "path": "yard/"});
    let saved = run(&mut e, "prefab.save", there);
    assert_eq!(saved["path"], "yard/post.scene.json");
    run(&mut e, "undo", json!({}));

    // A group is what it holds, without a node more.
    let saved = run(&mut e, "prefab.save", json!({"id": "fence"}));
    assert_eq!(saved["nodes"], 2);
    let paths: Vec<_> = world(&e).into_iter().map(|(path, _)| path).collect();
    assert!(paths.contains(&"fence/post".to_owned()), "{paths:?}");
}

#[test]
fn a_change_to_one_is_applied_to_all_or_unpacked() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    run(&mut e, "prefab.save", json!({"id": "crate"}));
    let made = run(&mut e, "node.duplicate", json!({"ids": ["crate"]}));
    assert_eq!(made["ids"], json!(["crate2"]), "{made}");
    let change = |id: &str, x: f64| {
        json!({"op": "set_override", "id": id, "key": "lid:Transform.translation",
               "value": [x, 0.0, 0.0]})
    };
    run(&mut e, "edit", change("crate", 9.0));
    let lid = |e: &Editor, id: &str| {
        let path = format!("{id}/lid");
        let all = world(e);
        all.into_iter().find(|(p, _)| *p == path).map(|(_, x)| x)
    };
    assert_eq!(lid(&e, "crate"), Some(json!(9.0)));
    assert_eq!(lid(&e, "crate2"), Some(json!(0.5)));
    run(&mut e, "prefab.apply", json!({"id": "crate"}));
    assert_eq!(lid(&e, "crate"), Some(json!(9.0)));
    assert_eq!(lid(&e, "crate2"), Some(json!(9.0)));
    let same = refused(&mut e, "prefab.apply", json!({"id": "crate"}));
    assert!(same.contains("as its prefab"), "{same}");

    // Taken apart, the nodes are where they were, with the changes.
    run(&mut e, "edit", change("crate2", 4.0));
    run(&mut e, "prefab.unpack", json!({"ids": ["crate2"]}));
    let node = e.scene().node("crate2").unwrap();
    assert!(node.instance.is_none());
    let lids: Vec<_> = (e.scene().nodes.iter())
        .filter(|n| n.id.starts_with("lid"))
        .map(|n| n.components["Transform"]["translation"][0].clone())
        .collect();
    assert_eq!(lids, [json!(4.0)]);
}

/// Someone made a list in the prefab shorter: what a scene set in it is not
/// thrown away without a word.
#[test]
fn a_change_that_no_longer_fits_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    run(&mut e, "prefab.save", json!({"id": "crate"}));
    let set = |key: &str| json!({"op": "set_override", "id": "crate", "key": key, "value": 4.0});
    let past = refused(&mut e, "edit", set("lid:Transform.translation.7"));
    assert!(past.contains("lid:Transform.translation.7"), "{past}");
    let key = "lid:Transform.translation.2";
    run(&mut e, "edit", set(key));
    run(&mut e, "scene.save", json!({}));
    let file = dir.path().join("prefabs/crate.scene.json");
    let mut prefab =
        quasar_scene::Scene::from_text(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(prefab.set("lid:Transform.translation", json!([0.0, 1.0])));
    let changed = prefab.to_text();
    std::fs::write(&file, &changed).unwrap();
    for action in ["prefab.unpack", "prefab.apply"] {
        let ids = match action {
            "prefab.apply" => json!({"id": "crate"}),
            _ => json!({"ids": ["crate"]}),
        };
        let why = refused(&mut e, action, ids);
        assert!(why.contains("don't fit") && why.contains(key), "{why}");
        let instance = e.scene().node("crate").unwrap().instance.clone();
        assert_eq!(instance.unwrap().overrides[key], json!(4.0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), changed);
    }
}

#[test]
fn a_prefab_is_opened_and_closed_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    run(&mut e, "prefab.save", json!({"id": "crate"}));
    run(&mut e, "select", json!({"ids": ["crate"]}));
    run(&mut e, "prefab.open", json!({}));
    assert!(e.scene_before().unwrap().ends_with("level.scene.json"));
    assert!(e.scene().node("lid").is_some());
    let edit = json!({"op": "set_field", "address": "lid:Transform.translation",
                      "value": [6.0, 0.0, 0.0]});
    run(&mut e, "edit", edit);
    run(&mut e, "prefab.close", json!({}));
    assert!(e.scene_before().is_none());
    assert_eq!(e.state().selection, ["crate"]);
    assert!(world(&e).contains(&("crate/lid".to_owned(), json!(6.0))));
    assert!(refused(&mut e, "prefab.close", json!({})).contains("another scene"));
}
