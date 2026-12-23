//! Edit commands: validation, undo and redo, schemas and the inspector.
use quasar_ecs::prelude::*;
use quasar_editor::*;
use quasar_reflect::TypeRegistry;
use quasar_scene::{MemoryAssets, NoAssets, Scene};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Component, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Health {
    current: i32,
    max: i32,
}

fn add(id: &str, parent: Option<&str>) -> EditCommand {
    EditCommand::AddNode {
        id: id.into(),
        parent: parent.map(Into::into),
        name: String::new(),
    }
}

fn registry() -> TypeRegistry {
    let mut r = TypeRegistry::default();
    r.register_component::<Health>().with_default::<Health>();
    r
}

#[test]
fn refused_commands_change_nothing() {
    let mut s = EditSession::new(Scene::new("level"), registry(), NoAssets).unwrap();
    s.apply_all([add("a", None), add("b", Some("a"))]).unwrap();
    let before = s.scene().clone();
    let revision = s.revision();
    let refused = [
        (add("a", None), "duplicate id"),
        (add("x/y", None), "slash"),
        (add("c", Some("missing")), "missing parent"),
        (
            EditCommand::Reparent {
                id: "a".into(),
                parent: Some("b".into()),
            },
            "cycle",
        ),
        (
            EditCommand::SetComponent {
                id: "a".into(),
                component: "Mana".into(),
                value: json!({}),
            },
            "unknown component",
        ),
        (
            EditCommand::SetComponent {
                id: "a".into(),
                component: "Health".into(),
                value: json!({"current": "full"}),
            },
            "bad value",
        ),
        (
            EditCommand::SetField {
                address: "a:Health.current".into(),
                value: json!(3),
            },
            "partial component",
        ),
        (
            EditCommand::SetField {
                address: "nocolon".into(),
                value: json!(3),
            },
            "bad address",
        ),
        (
            EditCommand::SetInstance {
                id: "a".into(),
                scene: Some("missing.scene.json".into()),
            },
            "missing prefab",
        ),
        (EditCommand::RemoveNode { id: "zz".into() }, "no node"),
    ];
    for (command, why) in refused {
        assert!(s.apply(command).is_err(), "{why} was accepted");
        assert_eq!(s.scene(), &before, "{why} changed the scene");
    }
    assert_eq!(s.revision(), revision);
    assert_eq!(s.history().len(), 2);
}

#[test]
fn registered_components_are_checked_by_their_rust_type() {
    let mut s = EditSession::new(Scene::new("level"), registry(), NoAssets).unwrap();
    s.apply(add("hero", None)).unwrap();
    let components = s.schema().components();
    assert_eq!(components, ["Health"]);
    let value = s.schema().default_value("Health").unwrap();
    s.apply(EditCommand::SetComponent {
        id: "hero".into(),
        component: "Health".into(),
        value,
    })
    .unwrap();
    s.apply(EditCommand::SetField {
        address: "hero:Health.max".into(),
        value: json!(10),
    })
    .unwrap();
    assert!(
        s.apply(EditCommand::SetField {
            address: "hero:Health.max".into(),
            value: json!(1.5),
        })
        .is_err(),
        "an i32 field refuses 1.5"
    );
    let fields = inspect(s.scene(), "hero").unwrap();
    assert_eq!(fields[0].name, "Health");
    let max = &fields[0].fields[1];
    assert_eq!(
        (max.address.as_str(), max.kind, max.text()),
        ("hero:Health.max", FieldKind::Number, "10".to_owned())
    );
    assert_eq!(max.parse("12").unwrap(), json!(12));
    assert!(max.parse("lots").is_err());
}

/// A weapon with a field the game can do without, and two it can't.
#[derive(Component, Serialize, Deserialize, Default)]
struct Weapon {
    damage: i32,
    #[serde(default)]
    range: f32,
    #[serde(default)]
    grip: Grip,
}

#[derive(Serialize, Deserialize, Default)]
struct Grip {
    size: f32,
}

#[test]
fn a_written_schema_lets_out_what_the_game_lets_out() {
    let mut registry = registry();
    registry
        .register_component::<Weapon>()
        .with_default::<Weapon>();
    let context = cli::Context {
        registry: Some(registry.clone()),
        ..cli::Context::default()
    };
    let text = serde_json::to_string(&context.data_schema()).unwrap();
    let written = DataSchema::from_json(&text).unwrap();
    for (value, fine) in [
        (json!({"damage": 3}), true),
        (json!({"damage": 3, "range": 2.0}), true),
        (json!({"damage": 3, "grip": {"size": 1.0}}), true),
        (json!({"damage": 3, "grip": {}}), false),
        (json!({"range": 2.0}), false),
        (json!({"damage": 3, "range": "far"}), false),
    ] {
        let game = registry.check("Weapon", &value);
        assert_eq!(game.is_ok(), fine, "the game: {value}");
        let check = written.check("Weapon", &value);
        assert_eq!(check.is_ok(), fine, "{value}: {check:?}");
    }
    let extra = json!({"damage": 3, "reach": 1.0});
    assert!(written.check("Weapon", &extra).is_err());
}

#[test]
fn removing_a_subtree_undoes_into_the_same_document_order() {
    let mut s = EditSession::new(Scene::new("level"), OpenSchema, NoAssets).unwrap();
    s.apply_all([
        add("root", None),
        add("other", None),
        add("child", Some("root")),
        add("grandchild", Some("child")),
        add("last", None),
    ])
    .unwrap();
    s.apply(EditCommand::SetMetadata {
        key: "music".into(),
        value: Some(json!("calm")),
    })
    .unwrap();
    let before = s.scene().to_text();
    s.apply(EditCommand::RemoveNode { id: "root".into() })
        .unwrap();
    let ids: Vec<_> = s.scene().nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["other", "last"]);
    s.undo().unwrap();
    assert_eq!(s.scene().to_text(), before);
    s.redo().unwrap();
    assert_eq!(s.scene().nodes.len(), 2);
    assert!(s.redo().is_err());
    // A new command clears the redo stack.
    s.undo().unwrap();
    s.apply(add("new", None)).unwrap();
    assert!(!s.can_redo());
    let rows = hierarchy(s.scene());
    let labels: Vec<_> = rows.iter().map(HierarchyRow::label).collect();
    assert_eq!(
        labels,
        ["root", "  child", "    grandchild", "other", "last", "new"]
    );
}

#[test]
fn prefab_overrides_and_asset_references_are_validated() {
    let mut assets = MemoryAssets::default();
    assets.assets.insert("tex/a.png".into());
    assets.scenes.insert(
        "door.scene.json".into(),
        Scene::builder("door")
            .node("panel", |n| n.component("Open", json!({"angle": 0})))
            .build(),
    );
    let mut s = EditSession::new(Scene::new("level"), OpenSchema, assets).unwrap();
    s.apply(add("door", None)).unwrap();
    s.apply(EditCommand::SetInstance {
        id: "door".into(),
        scene: Some("door.scene.json".into()),
    })
    .unwrap();
    s.apply(EditCommand::SetOverride {
        id: "door".into(),
        key: "panel:Open.angle".into(),
        value: Some(json!(90)),
    })
    .unwrap();
    assert!(
        s.apply(EditCommand::SetOverride {
            id: "door".into(),
            key: "hinge:Open.angle".into(),
            value: Some(json!(1)),
        })
        .is_err(),
        "an override of a missing prefab node"
    );
    s.apply(EditCommand::SetField {
        address: "door:Look.texture".into(),
        value: json!({"$asset": "tex/a.png"}),
    })
    .unwrap();
    assert!(
        s.apply(EditCommand::SetField {
            address: "door:Look.texture".into(),
            value: json!({"$asset": "tex/missing.png"}),
        })
        .is_err()
    );
    let fields = inspect(s.scene(), "door").unwrap();
    assert_eq!(fields[0].fields[0].kind, FieldKind::Asset);
    assert_eq!(fields[0].fields[0].text(), "tex/a.png");
}

#[test]
fn command_lists_round_trip_as_lines_and_arrays() {
    let commands = vec![
        add("a", None),
        EditCommand::SetField {
            address: "a:T.x".into(),
            value: json!(1.5),
        },
        EditCommand::SetMetadata {
            key: "k".into(),
            value: None,
        },
    ];
    let lines = EditCommand::to_lines(&commands);
    assert_eq!(EditCommand::parse_lines(&lines).unwrap(), commands);
    let array = serde_json::to_string(&commands).unwrap();
    assert_eq!(EditCommand::parse_many(&array).unwrap(), commands);
    assert!(EditCommand::parse_lines("{\"op\":\"fly\"}").is_err());
    assert!(EditCommand::parse_lines("{\"op\":\"add_node\",\"id\":\"a\",\"bogus\":1}").is_err());
}

#[test]
fn a_tried_command_leaves_no_trace() {
    let mut scene = quasar_scene::Scene::new("level");
    scene.nodes.push(quasar_scene::Node {
        id: "box".into(),
        components: [("Size".to_owned(), serde_json::json!(1))].into(),
        ..Default::default()
    });
    let mut s = EditSession::new(scene, quasar_editor::OpenSchema, NoAssets).unwrap();
    let size = |n: i32| EditCommand::SetComponent {
        id: "box".into(),
        component: "Size".into(),
        value: serde_json::json!(n),
    };
    let now = |s: &EditSession| s.scene().get("box:Size").cloned().unwrap();
    s.apply(size(2)).unwrap();
    s.undo().unwrap();
    s.mark_saved();
    s.try_out(Some(&size(3))).unwrap();
    s.try_out(Some(&size(4))).unwrap();
    assert!(s.is_trying() && s.is_dirty());
    assert_eq!(now(&s), 4);
    // Taken back: nothing to save, and what was undone can be redone.
    s.try_out(None).unwrap();
    assert_eq!(now(&s), 1);
    assert!(!s.is_trying() && !s.is_dirty() && s.can_redo());
    // The real change is a step from what was there before.
    s.try_out(Some(&size(5))).unwrap();
    s.apply(size(6)).unwrap();
    assert_eq!((now(&s), s.undo_len()), (6.into(), 1));
    s.undo().unwrap();
    assert_eq!(now(&s), 1);
}

#[test]
fn a_component_the_game_no_longer_has_is_kept_and_listed() {
    let old = |id: &str| quasar_scene::Node {
        id: id.into(),
        components: [("Mana".to_owned(), json!({"full": 3}))].into(),
        ..Default::default()
    };
    let mut scene = Scene::new("level");
    scene.nodes = vec![old("a"), old("b")];
    let mut s = EditSession::new(scene, registry(), NoAssets).unwrap();
    let problems: Vec<String> = s.problems().collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("unknown component 'Mana'"));
    // The rest can be edited, and the old value stays as it was.
    s.apply(EditCommand::SetComponent {
        id: "a".into(),
        component: "Health".into(),
        value: json!({"current": 1, "max": 2}),
    })
    .unwrap();
    assert_eq!(s.scene().nodes[0].components["Mana"], json!({"full": 3}));
    s.apply(EditCommand::RemoveComponent {
        id: "a".into(),
        component: "Mana".into(),
    })
    .unwrap();
    s.undo().unwrap();
    assert!(s.scene().nodes[0].components.contains_key("Mana"));
}
