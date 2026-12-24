use quasar_ecs::prelude::*;
use quasar_reflect::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Component, Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
struct Mob {
    position: [f64; 3],
    health: i32,
    tags: Vec<String>,
}

#[derive(Resource, Serialize, Deserialize, Default, Debug, PartialEq)]
struct Weather {
    raining: bool,
    time: u32,
}

#[derive(Component, Serialize, Deserialize, Debug, PartialEq)]
struct Wrapper<T>(T);

#[derive(Component, Serialize)]
struct Progress {
    way: f32,
}

#[test]
fn states_can_only_be_read() {
    let (mut world, mob) = world();
    let mut types = world.resource_mut::<TypeRegistry>();
    types.register_state::<Progress>();
    assert_eq!(types.get("Progress").unwrap().kind(), Kind::State);
    assert!(types.prepare("Progress", json!({"way": 1.0})).is_err());
    world.entity_mut(mob).insert(Progress { way: 0.5 });
    assert_eq!(reflect_get(&world, mob, "Progress.way"), Ok(json!(0.5)));
    assert!(reflect_set(&mut world, mob, "Progress.way", json!(1.0)).is_err());
    assert!(reflect_remove(&mut world, mob, "Progress").is_err());
    // It is no part of a scene.
    assert!(!reflect_entity(&world, mob).contains_key("Progress"));
    let states = reflect_states(&world, mob);
    assert_eq!(states.keys().collect::<Vec<_>>(), ["Progress"]);

    // A game's own component goes before a state of the same name.
    mod own {
        #[derive(super::Component, super::Serialize, super::Deserialize)]
        pub struct Progress;
    }
    let mut types = world.resource_mut::<TypeRegistry>();
    types.register_component::<own::Progress>();
    types.register_state::<Progress>();
    assert_eq!(types.get("Progress").unwrap().kind(), Kind::Component);
}

fn world() -> (World, Entity) {
    let mut world = World::new();
    world.init_resource::<TypeRegistry>();
    world.init_resource::<NetworkIds>();
    {
        let mut r = world.resource_mut::<TypeRegistry>();
        r.register_component::<Mob>()
            .with_default::<Mob>()
            .register_component::<Wrapper<u8>>()
            .register_resource::<Weather>();
        register_engine_types(&mut r);
    }
    world.insert_resource(Weather::default());
    let e = world
        .spawn((
            Mob {
                position: [1.0, 2.0, 3.0],
                health: 20,
                tags: vec!["zombie".into()],
            },
            NetworkId(7),
        ))
        .id();
    (world, e)
}

#[test]
fn names_are_short_and_sorted() {
    let (world, _) = world();
    let names: Vec<_> = world
        .resource::<TypeRegistry>()
        .iter()
        .map(|r| r.name().to_owned())
        .collect();
    assert_eq!(
        names,
        [
            "GameUuid",
            "Mob",
            "Name",
            "NetworkId",
            "Weather",
            "Wrapper<u8>"
        ]
    );
    assert_eq!(short_name("a::b::Foo<c::Bar, d::Baz>"), "Foo<Bar, Baz>");
}

#[test]
fn read_and_write_by_path() {
    let (mut world, e) = world();
    assert_eq!(
        reflect_get(&world, e, "Mob.position.1").unwrap(),
        json!(2.0)
    );
    assert_eq!(
        reflect_get(&world, e, "Mob.tags.0").unwrap(),
        json!("zombie")
    );
    assert_eq!(reflect_get(&world, e, "NetworkId").unwrap(), json!(7));
    reflect_set(&mut world, e, "Mob.health", json!(5)).unwrap();
    reflect_set(&mut world, e, "Mob.position.2", json!(-1.5)).unwrap();
    let mob = world.get::<Mob>(e).unwrap();
    assert_eq!(mob.health, 5);
    assert_eq!(mob.position, [1.0, 2.0, -1.5]);
    // Errors name the problem.
    assert_eq!(
        reflect_get(&world, e, "Mob.speed"),
        Err(ReflectError::BadPath("Mob.speed".into()))
    );
    assert!(matches!(
        reflect_set(&mut world, e, "Mob.health", json!("lots")),
        Err(ReflectError::Invalid(_))
    ));
    assert_eq!(
        world.get::<Mob>(e).unwrap().health,
        5,
        "failed write changed nothing"
    );
    assert!(matches!(
        reflect_get(&world, e, "Ghost"),
        Err(ReflectError::UnknownType(_))
    ));
    assert!(matches!(
        reflect_get(&world, e, "Weather"),
        Err(ReflectError::WrongKind(_))
    ));
}

#[test]
fn insert_remove_and_resources() {
    let (mut world, e) = world();
    assert!(matches!(
        reflect_get(&world, e, "Wrapper<u8>"),
        Err(ReflectError::Missing(_))
    ));
    reflect_set(&mut world, e, "Wrapper<u8>", json!(3)).unwrap();
    assert_eq!(world.get::<Wrapper<u8>>(e), Some(&Wrapper(3)));
    assert!(reflect_remove(&mut world, e, "Wrapper<u8>").unwrap());
    assert!(!reflect_remove(&mut world, e, "Wrapper<u8>").unwrap());
    reflect_set_resource(&mut world, "Weather.raining", json!(true)).unwrap();
    assert!(world.resource::<Weather>().raining);
    assert_eq!(reflect_resource(&world, "Weather.time").unwrap(), json!(0));
    let defaults = world
        .resource::<TypeRegistry>()
        .get("Mob")
        .unwrap()
        .default_value();
    assert_eq!(
        defaults,
        Some(serde_json::to_value(Mob::default()).unwrap())
    );
}

#[test]
fn round_trip_every_registered_component() {
    let (mut world, e) = world();
    let snapshot = reflect_entity(&world, e);
    assert_eq!(snapshot.keys().collect::<Vec<_>>(), ["Mob", "NetworkId"]);
    let copy = world.spawn_empty().id();
    for (name, value) in &snapshot {
        reflect_set(&mut world, copy, name, value.clone()).unwrap();
    }
    assert_eq!(reflect_entity(&world, copy), snapshot);
    assert_eq!(world.get::<Mob>(copy), world.get::<Mob>(e));
}

#[cfg(feature = "tools")]
#[test]
fn remote_control_reads_and_writes_by_path() {
    use quasar_runtime::prelude::*;
    use quasar_tools::RemoteControl;
    let mut app = App::new();
    app.add_plugins(ReflectRemotePlugin)
        .register_component::<Mob>()
        .register_resource::<Weather>()
        .insert_resource(Weather::default());
    let e = app
        .world_mut()
        .spawn(Mob {
            health: 3,
            ..Mob::default()
        })
        .id();
    let bits = e.to_bits();
    let mut ask = |line: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&RemoteControl::handle_now(
            app.world_mut(),
            &line.to_string(),
        ))
        .unwrap()
    };
    let r = ask(json!({"cmd": "query", "name": "reflect.entities", "args": {"with": "Mob"}}));
    assert_eq!(r["result"], json!([bits]));
    let r = ask(json!({"cmd": "query", "name": "reflect.set",
        "args": {"entity": bits, "path": "Mob.health", "value": 42}}));
    assert_eq!(r["ok"], json!(true), "{r}");
    let r = ask(json!({"cmd": "query", "name": "reflect.get",
        "args": {"entity": bits, "path": "Mob.health"}}));
    assert_eq!(r["result"], json!(42));
    let r = ask(json!({"cmd": "query", "name": "reflect.set",
        "args": {"path": "Weather.time", "value": 6000}}));
    assert_eq!(r["ok"], json!(true), "{r}");
    let r = ask(json!({"cmd": "query", "name": "reflect.get", "args": {"path": "Weather"}}));
    assert_eq!(r["result"], json!({"raining": false, "time": 6000}));
    let r = ask(json!({"cmd": "query", "name": "reflect.get",
        "args": {"entity": bits, "path": "Mob.nope"}}));
    assert_eq!(r["ok"], json!(false));
    let r = ask(json!({"cmd": "query", "name": "reflect.types"}));
    assert_eq!(r["result"].as_array().unwrap().len(), 2);
    assert_eq!(app.world().get::<Mob>(e).unwrap().health, 42);
}

mod other {
    #[derive(quasar_ecs::prelude::Component, serde::Serialize, serde::Deserialize)]
    pub struct Marker;
}

#[derive(Component, Serialize, Deserialize, Default, Debug, PartialEq)]
struct Marker;

#[test]
#[should_panic(expected = "both reflect::Marker and reflect::other::Marker are called \"Marker\"")]
fn two_types_with_one_name_are_refused() {
    TypeRegistry::default()
        .register_component::<Marker>()
        .register_component::<Marker>()
        .register_component::<other::Marker>();
}

#[test]
fn a_type_without_fields_is_null_or_an_empty_object() {
    let mut types = TypeRegistry::default();
    types.register_component::<Marker>();
    let marker = types.get("Marker").unwrap();
    for value in [json!(null), json!({})] {
        assert_eq!(marker.check(&value), Ok(()));
        assert_eq!(marker.normalize(&value), Ok(json!(null)));
        assert_eq!(marker.unknown_fields(&value), [""; 0]);
        assert!(types.prepare("Marker", value).is_ok());
    }
    assert!(marker.check(&json!({"a": 1})).is_err());
}

#[derive(Component, Serialize, Deserialize, Default)]
#[serde(default)]
struct Tree {
    #[serde(alias = "tall")]
    height: f32,
    #[serde(skip_serializing_if = "String::is_empty")]
    kind: String,
    #[serde(skip_serializing)]
    old: Option<u32>,
    any: serde_json::Value,
    names: std::collections::BTreeMap<String, u32>,
    apples: Vec<Apple>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Apple {
    size: f32,
}

#[test]
fn only_fields_that_a_type_ignores_are_unknown() {
    let mut types = TypeRegistry::default();
    types.register_component::<Tree>();
    let tree = types.get("Tree").unwrap();
    let fine = json!({
        "tall": 2.5, "kind": "", "old": 3, "any": {"a": 1}, "names": {"x": 1},
        "apples": [{"size": 0.1}],
    });
    assert_eq!(tree.unknown_fields(&fine), [""; 0]);
    let wrong = json!({"hieght": 2.5, "kind": "oak", "apples": [{}, {"sise": 1}]});
    assert_eq!(tree.unknown_fields(&wrong), ["apples.1.sise", "hieght"]);
    assert_eq!(tree.unknown_fields(&json!(5)), [""; 0], "check says that");
}
