use quasar_assets::AssetFiles;
use quasar_scene::*;
use serde_json::json;

fn level() -> Scene {
    Scene::builder("level")
        .metadata("gravity", json!(9.8))
        .node("player", |n| {
            n.name("Player")
                .component("Transform", json!({"translation": [0.0, 1.0, 0.0]}))
                .component("Model", json!({"mesh": asset("models/player.glb")}))
        })
        .node("camera", |n| {
            n.parent("player").component("Camera", json!({"order": 1}))
        })
        .node("crate", |n| {
            n.instance("prefabs/crate.scene.json")
                .override_value("box:Health.max", json!(50))
        })
        .build()
}

fn crate_prefab() -> Scene {
    Scene::builder("crate")
        .node("box", |n| {
            n.component("Health", json!({"current": 10, "max": 10}))
                .component("Model", json!({"mesh": asset("models/crate.glb")}))
        })
        .node("lid", |n| {
            n.parent("box")
                .component("Transform", json!({"translation": [0, 1, 0]}))
        })
        .build()
}

fn assets() -> MemoryAssets {
    let mut a = MemoryAssets::default();
    a.assets.insert("models/player.glb".into());
    a.assets.insert("models/crate.glb".into());
    a.scenes
        .insert("prefabs/crate.scene.json".into(), crate_prefab());
    a
}

#[test]
fn text_round_trip_is_deterministic() {
    let scene = level();
    let text = scene.to_text();
    let back = Scene::from_text(&text).unwrap();
    assert_eq!(back, scene);
    assert_eq!(back.to_text(), text, "writing twice gives the same bytes");
    // Keys are sorted, so field order in code does not matter.
    let a = text.find("\"components\"").unwrap();
    let b = text.find("\"id\"").unwrap();
    assert!(a < b);
    assert!(text.ends_with("}\n"));
}

#[test]
fn unknown_fields_survive_a_round_trip() {
    let text = r#"{
        "format": 1, "name": "x", "future_top": {"a": 1},
        "nodes": [{"id": "n", "future_node": [1, 2], "components": {"Foo": 1}}]
    }"#;
    let scene = Scene::from_text(text).unwrap();
    assert_eq!(scene.extra["future_top"], json!({"a": 1}));
    assert_eq!(scene.nodes[0].extra["future_node"], json!([1, 2]));
    let again = Scene::from_text(&scene.to_text()).unwrap();
    assert_eq!(again, scene);
    assert!(scene.to_text().contains("\"future_top\""));
}

#[test]
fn corrupt_documents_are_rejected_with_reasons() {
    for (text, want) in [
        ("not json", "corrupt"),
        ("[1, 2]", "JSON object"),
        (r#"{"name": "x"}"#, "missing 'format'"),
        (r#"{"format": 1, "nodes": [{"name": "no id"}]}"#, "id"),
        (r#"{"format": 1, "nodes": {"id": "x"}}"#, "sequence"),
        (
            r#"{"format": 1, "nodes": [{"id": "a", "instance": {"scene": 3}}]}"#,
            "string",
        ),
    ] {
        let err = Scene::from_text(text).unwrap_err().to_string();
        assert!(err.contains(want), "{text}: {err}");
    }
    assert_eq!(
        Scene::from_text(r#"{"format": 99}"#),
        Err(SceneError::UnsupportedFormat(99))
    );
}

#[test]
fn migrations_rewrite_old_schemas() {
    // Schema 0 called it "Pos"; schema 1 renamed it "Transform"; schema 2
    // moved "translation" into an array.
    let migrations = Migrations::new()
        .step(0, |v| {
            for n in v["nodes"].as_array_mut().unwrap() {
                let comps = n["components"].as_object_mut().unwrap();
                if let Some(p) = comps.remove("Pos") {
                    comps.insert("Transform".into(), p);
                }
            }
        })
        .step(1, |v| {
            for n in v["nodes"].as_array_mut().unwrap() {
                let t = &mut n["components"]["Transform"];
                let (x, y) = (t["x"].clone(), t["y"].clone());
                *t = json!({"translation": [x, y, 0]});
            }
        });
    let old = r#"{"format": 1, "nodes": [{"id": "a", "components": {"Pos": {"x": 1, "y": 2}}}]}"#;
    let scene = Scene::from_text_migrated(old, &migrations).unwrap();
    assert_eq!(scene.schema, 2);
    assert_eq!(scene.get("a:Transform.translation.1"), Some(&json!(2)));
    let newer = r#"{"format": 1, "schema": 5, "nodes": []}"#;
    assert_eq!(
        Scene::from_text_migrated(newer, &migrations),
        Err(SceneError::UnsupportedSchema {
            found: 5,
            latest: 2
        })
    );
}

#[test]
fn validation_finds_ids_parents_cycles_and_assets() {
    let scene = Scene::builder("bad")
        .node("a", |n| n.parent("c"))
        .node("b", |n| n.parent("a"))
        .node("c", |n| n.parent("b"))
        .node("a", |n| n)
        .node("x/y", |n| n.parent("ghost"))
        .node("m", |n| {
            n.component("Model", json!({"mesh": asset("missing.glb")}))
        })
        .build();
    let Err(SceneError::Invalid(problems)) = scene.validate(&assets()) else {
        panic!("expected problems");
    };
    assert!(problems.contains(&Problem::DuplicateId("a".into())));
    assert!(problems.contains(&Problem::BadId("x/y".into())));
    assert!(problems.contains(&Problem::MissingParent {
        node: "x/y".into(),
        parent: "ghost".into()
    }));
    assert!(problems.contains(&Problem::ParentCycle(vec![
        "a".into(),
        "c".into(),
        "b".into(),
        "a".into()
    ])));
    assert!(problems.contains(&Problem::BrokenAsset {
        node: "m".into(),
        path: "missing.glb".into()
    }));
    assert_eq!(
        problems
            .iter()
            .filter(|p| matches!(p, Problem::ParentCycle(_)))
            .count(),
        1,
        "each cycle reported once: {problems:?}"
    );
    assert!(level().validate(&assets()).is_ok());
    let unknown = level().validate_with(&assets(), |name| name != "Camera");
    assert!(
        matches!(unknown, Err(SceneError::Invalid(p)) if p == vec![Problem::UnknownComponent {
        node: "camera".into(), name: "Camera".into() }])
    );
}

#[test]
fn prefab_cycles_broken_prefabs_and_bad_overrides() {
    let mut a = assets();
    a.scenes.insert(
        "a.scene.json".into(),
        Scene::builder("a")
            .node("n", |n| n.instance("b.scene.json"))
            .build(),
    );
    a.scenes.insert(
        "b.scene.json".into(),
        Scene::builder("b")
            .node("n", |n| n.instance("a.scene.json"))
            .build(),
    );
    let root = Scene::builder("root")
        .node("loop", |n| n.instance("a.scene.json"))
        .node("gone", |n| n.instance("nowhere.scene.json"))
        .node("typo", |n| {
            n.instance("prefabs/crate.scene.json")
                .override_value("bx:Health.max", json!(1))
        })
        .build();
    let Err(SceneError::Invalid(problems)) = root.validate(&a) else {
        panic!()
    };
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, Problem::InstanceCycle(c)
        if c == &["a.scene.json", "b.scene.json", "a.scene.json"])),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, Problem::BrokenInstance { node, .. } if node == "gone"))
    );
    assert!(problems.contains(&Problem::BadOverride {
        node: "typo".into(),
        key: "bx:Health.max".into()
    }));
}

#[test]
fn flatten_expands_prefabs_with_portable_paths_and_overrides() {
    let nodes = level().flatten(&assets()).unwrap();
    let paths: Vec<_> = nodes.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(
        paths,
        ["player", "camera", "crate", "crate/box", "crate/lid"]
    );
    let find = |p: &str| nodes.iter().find(|n| n.path == p).unwrap();
    assert_eq!(find("crate/box").parent.as_deref(), Some("crate"));
    assert_eq!(find("crate/lid").parent.as_deref(), Some("crate/box"));
    assert_eq!(
        find("crate/box").components["Health"],
        json!({"current": 10, "max": 50})
    );
    assert_eq!(find("camera").parent.as_deref(), Some("player"));
}

#[test]
fn nested_prefab_overrides_reach_through_instances() {
    let mut a = assets();
    a.scenes.insert(
        "stack.scene.json".into(),
        Scene::builder("stack")
            .node("bottom", |n| n.instance("prefabs/crate.scene.json"))
            .build(),
    );
    let root = Scene::builder("root")
        .node("pile", |n| {
            n.instance("stack.scene.json")
                .override_value("bottom/box:Health.current", json!(1))
        })
        .build();
    root.validate(&a).unwrap();
    let nodes = root.flatten(&a).unwrap();
    let health = &nodes
        .iter()
        .find(|n| n.path == "pile/bottom/box")
        .unwrap()
        .components["Health"];
    assert_eq!(health, &json!({"current": 1, "max": 10}));
    // Written into the scene that is instanced, they are the same.
    let mut stack = a.scenes["stack.scene.json"].clone();
    let overrides = &root.node("pile").unwrap().instance.as_ref().unwrap();
    stack.apply_overrides(&overrides.overrides).unwrap();
    let nodes = stack.flatten(&a).unwrap();
    let inside = nodes.iter().find(|n| n.path == "bottom/box").unwrap();
    assert_eq!(&inside.components["Health"], health);
}

/// A level with one crate, whose lid is at [0, 1, 0], and these overrides.
fn one_crate(overrides: &[(&str, serde_json::Value)]) -> Scene {
    let place = |mut n: NodeBuilder| {
        n = n.instance("prefabs/crate.scene.json");
        for (key, value) in overrides {
            n = n.override_value(key, value.clone());
        }
        n
    };
    Scene::builder("root").node("one", place).build()
}

fn bad(node: &str, key: &str) -> Problem {
    Problem::BadOverride {
        node: node.into(),
        key: key.into(),
    }
}

fn problems<T: std::fmt::Debug>(result: Result<T, SceneError>) -> Vec<Problem> {
    match result {
        Err(SceneError::Invalid(problems)) => problems,
        other => panic!("{other:?}"),
    }
}

#[test]
fn overrides_that_cannot_be_written_are_problems() {
    let a = assets();
    for field in ["7", "x", "-1", "1.x"] {
        let key = format!("lid:Transform.translation.{field}");
        let scene = one_crate(&[(&key, json!(99)), ("lid:Transform.scale", json!(2))]);
        let expected = [bad("one", &key)];
        assert_eq!(problems(scene.validate(&a)), expected);
        assert_eq!(problems(scene.flatten(&a)), expected);
        // Written into the prefab: all of them or none.
        let mut prefab = crate_prefab();
        let all = &scene.nodes[0].instance.as_ref().unwrap().overrides;
        let failed = problems(prefab.apply_overrides(all));
        assert_eq!(failed, [bad("lid", &key)]);
        assert_eq!(prefab, crate_prefab());
    }
    let mut prefab = crate_prefab();
    let nowhere = [("gone:Health".to_owned(), json!(1))].into();
    let failed = problems(prefab.apply_overrides(&nowhere));
    assert_eq!(failed, [bad("gone", "gone:Health")]);
}

#[test]
fn an_override_may_change_the_shape_that_others_write_to() {
    let a = assets();
    let lid = |scene: &Scene| {
        scene.validate(&a).unwrap();
        let nodes = scene.flatten(&a).unwrap();
        let lid = nodes.into_iter().find(|n| n.path == "one/lid").unwrap();
        lid.components["Transform"].clone()
    };
    let scene = one_crate(&[
        ("lid:Transform.translation.1", json!(99)),
        ("lid:Transform.new.key", json!("made")),
    ]);
    let made = json!({"translation": [0, 99, 0], "new": {"key": "made"}});
    assert_eq!(lid(&scene), made);
    let scene = one_crate(&[
        ("lid:Transform", json!({"translation": {"x": 1}})),
        ("lid:Transform.translation.up.y", json!(2)),
    ]);
    let made = json!({"translation": {"x": 1, "up": {"y": 2}}});
    assert_eq!(lid(&scene), made);
    // And the other way around: what was a list is a number now.
    let scene = one_crate(&[
        ("lid:Transform", json!({"translation": 5})),
        ("lid:Transform.translation.1", json!(2)),
    ]);
    let key = "lid:Transform.translation.1";
    assert_eq!(problems(scene.validate(&a)), [bad("one", key)]);
}

#[test]
fn problems_of_nested_overrides_name_the_scene_that_has_them() {
    let mut a = assets();
    let seven = "lid:Transform.translation.7";
    let mut stack = one_crate(&[(seven, json!(1))]);
    a.scenes.insert("stack.scene.json".into(), stack.clone());
    let root = |overrides: &[(&str, serde_json::Value)]| {
        let mut scene = one_crate(overrides);
        scene.nodes[0].id = "pile".into();
        scene.nodes[0].instance.as_mut().unwrap().scene = "stack.scene.json".into();
        scene
    };
    // The one inside is at fault, unless the outer scene writes over it.
    assert_eq!(problems(root(&[]).validate(&a)), [bad("pile/one", seven)]);
    let whole = json!({"translation": [3, 3, 3]});
    let scene = root(&[("one/lid:Transform", whole.clone())]);
    scene.validate(&a).unwrap();
    let nodes = scene.flatten(&a).unwrap();
    let find = |nodes: &[FlatNode], path: &str| {
        let node = nodes.iter().find(|n| n.path == path).unwrap();
        node.components["Transform"].clone()
    };
    assert_eq!(find(&nodes, "pile/one/lid"), whole);
    // Unpacked, it is the same.
    let own = &scene.nodes[0].instance.as_ref().unwrap().overrides;
    stack.apply_overrides(own).unwrap();
    let nodes = stack.flatten(&a).unwrap();
    assert_eq!(find(&nodes, "one/lid"), whole);

    a.scenes.insert("stack.scene.json".into(), one_crate(&[]));
    let key = format!("one/{seven}");
    assert_eq!(
        problems(root(&[(&key, json!(1))]).flatten(&a)),
        [bad("pile", &key)]
    );
}

#[test]
fn headless_editing_by_address() {
    let mut scene = level();
    assert_eq!(
        scene.get("player:Transform.translation.1"),
        Some(&json!(1.0))
    );
    assert!(scene.set("player:Transform.translation.1", json!(5.0)));
    assert!(scene.set("camera:Camera.near", json!(0.1)));
    assert!(scene.set("camera:Light.color.r", json!(1)));
    assert!(!scene.set("ghost:Camera.fov", json!(1)));
    assert_eq!(scene.get("camera:Light.color"), Some(&json!({"r": 1})));
    assert_eq!(
        scene.get("player:Transform.translation.1"),
        Some(&json!(5.0))
    );
}

#[test]
fn files_resolve_relative_to_a_root_without_escaping_it() {
    let dir = std::env::temp_dir().join(format!("quasar-scene-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("prefabs/crate.scene.json"),
        crate_prefab().to_text(),
    )
    .unwrap();
    let res = AssetFiles::folder(&dir);
    assert!(res.exists("prefabs/crate.scene.json"));
    assert!(!res.exists("../etc/passwd"));
    assert!(!res.exists("/etc/passwd"));
    assert_eq!(
        res.scene("prefabs/crate.scene.json").unwrap(),
        crate_prefab()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// Knows one prefab and counts how often it is read.
struct Counted(Scene, std::cell::Cell<u32>);

impl AssetResolver for Counted {
    fn exists(&self, _: &str) -> bool {
        true
    }
    fn scene(&self, _: &str) -> Result<Scene, SceneError> {
        self.1.set(self.1.get() + 1);
        Ok(self.0.clone())
    }
}

#[test]
fn a_prefab_is_read_once_for_all_its_instances() {
    let mut scene = Scene::builder("yard");
    for i in 0..50 {
        scene = scene.node(&format!("crate{i}"), |n| {
            n.instance("crate.scene.json")
                .override_value("box:Health.max", json!(i))
        });
    }
    let assets = Counted(crate_prefab(), 0.into());
    assert_eq!(scene.build().flatten(&assets).unwrap().len(), 150);
    assert_eq!(assets.1.get(), 1);
}

#[test]
fn a_parent_that_comes_last_in_a_large_scene() {
    let mut scene = Scene::builder("forest");
    for i in 0..10_000 {
        scene = scene.node(&format!("tree{i}"), |n| n.parent("forest"));
    }
    let scene = scene.node("forest", |n| n).build();
    let nodes = scene.flatten(&NoAssets).unwrap();
    assert_eq!(nodes[0].path, "forest");
    assert_eq!(nodes[10_000].path, "tree9999");
}

#[test]
fn every_cycle_is_reported_once() {
    let scene = Scene::builder("knots")
        .node("tail", |n| n.parent("b"))
        .node("a", |n| n.parent("b"))
        .node("b", |n| n.parent("a"))
        .node("c", |n| n.parent("c"))
        .build();
    let cycle = |ids: &[&str]| Problem::ParentCycle(ids.iter().map(|s| s.to_string()).collect());
    assert_eq!(
        scene.validate(&NoAssets),
        Err(SceneError::Invalid(vec![
            cycle(&["a", "b", "a"]),
            cycle(&["c", "c"])
        ]))
    );
}
