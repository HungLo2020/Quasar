//! Factories in a running game: scenes, saves, and what is far away.
use quasar_components::voxel::VoxelViewer;
use quasar_components::{AssetRoot, ComponentsPlugin, Level, Persistent, Transform};
use quasar_ecs::prelude::*;
use quasar_runtime::App;
use quasar_scene::Scene;
use quasar_systems::machines::*;
use quasar_systems::saves::{SavesPlugin, Sleepers, load_now, save_now};
use quasar_systems::scenes::{Scenes, ScenesPlugin, open_now};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

const RULES: &str = r#"{
    "recipes": {
        "dig": { "makes": { "ore": 1 }, "ticks": 20 },
        "smelt": { "takes": { "ore": 2 }, "makes": { "iron": 1 }, "ticks": 30 },
        "pump": { "makes": { "water": 10 }, "ticks": 10 },
        "grow": { "takes": { "water": 5 }, "makes": { "food": 1 }, "ticks": 20 }
    },
    "machines": {
        "drill": { "recipes": ["dig"], "power": 5 },
        "furnace": { "recipes": ["smelt", "grow"] },
        "windmill": { "gives": 5 },
        "pump": { "recipes": ["pump"] },
        "chest": { "holds": 1000 }
    }
}"#;

fn factory_scene() -> Scene {
    let at = |x: f32| json!({ "translation": [x, 0.0, 0.0] });
    let keep = json!(null);
    Scene::builder("base")
        .node("factory", |n| {
            n.name("factory")
                .component("Factory", json!({ "rules": "machines.json" }))
                .component("Persistent", keep.clone())
        })
        .node("windmill", |n| {
            n.name("windmill")
                .component("Machine", json!({ "kind": "windmill" }))
                .component("Transform", at(0.0))
                .component("Persistent", keep.clone())
        })
        .node("drill", |n| {
            n.name("drill")
                .component("Machine", json!({ "kind": "drill" }))
                .component("Transform", at(1.0))
                .component("Persistent", keep.clone())
                .component(
                    "Connects",
                    json!({ "wires": ["windmill"], "belts": [{ "to": "furnace", "ticks": 10 }] }),
                )
        })
        .node("furnace", |n| {
            n.name("furnace")
                .component("Machine", json!({ "kind": "furnace", "recipe": "smelt" }))
                .component("Transform", at(500.0))
                .component("Persistent", keep.clone())
                .component("Connects", json!({ "belts": [{ "to": "chest" }] }))
        })
        .node("chest", |n| {
            n.name("chest")
                .component("Machine", json!({ "kind": "chest" }))
                .component("Transform", at(501.0))
                .component("Persistent", keep.clone())
        })
        .build()
}

fn game(folder: &Path) -> App {
    std::fs::write(folder.join("machines.json"), RULES).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.to_owned()))
        .add_plugins((ComponentsPlugin::default(), ScenesPlugin::default()))
        .add_plugins(MachinesPlugin)
        .add_plugins(SavesPlugin::new(folder.join("saves")));
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    scenes.define("base", factory_scene());
    app
}

fn run(app: &mut App, ticks: u32) {
    app.run_ticks(ticks.into());
}

fn factory(app: &mut App) -> &Factory {
    let world = app.world_mut();
    let mut all = world.query::<&Factory>();
    all.single(world).unwrap()
}

fn named(app: &mut App, name: &str) -> Entity {
    let world = app.world_mut();
    let mut all = world.query::<(Entity, &Name)>();
    let found = all.iter(world).find(|(_, n)| n.as_str() == name);
    found.unwrap().0
}

fn id(app: &mut App, name: &str) -> MachineId {
    let entity = named(app, name);
    app.world().get::<InFactory>(entity).unwrap().0
}

#[test]
fn a_scene_has_a_factory_that_is_saved() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    open_now(app.world_mut(), "base").unwrap();
    run(&mut app, 1000);
    let iron = factory(&mut app).made_and_used("iron").0;
    assert!((22..=25).contains(&iron), "{iron}");
    let drill = named(&mut app, "drill");
    let state = *app.world().get::<MachineState>(drill).unwrap();
    assert!(state.done >= 49 && state.speed == 1.0, "{state:?}");
    assert_eq!(state.doing, Doing::Working);
    assert!(app.world().get::<Connects>(drill).is_none());

    app.world_mut()
        .resource_mut::<quasar_systems::saves::Saves>()
        .start("one", "One");
    save_now(app.world_mut()).unwrap();
    let was = factory(&mut app).fingerprint();
    let mut again = game(folder.path());
    load_now(again.world_mut(), "one").unwrap();
    assert_eq!(factory(&mut again).fingerprint(), was);
    run(&mut app, 500);
    run(&mut again, 500);
    let [a, b] = [&mut app, &mut again].map(|app| factory(app).fingerprint());
    assert_eq!(a, b);
    assert_eq!(factory(&mut again).len(), 4);

    // Back again in the same game, where other things were built since.
    let more = Transform::from_xyz(3.0, 0.0, 0.0);
    let more = again
        .world_mut()
        .spawn((Machine::new("chest"), more, Persistent))
        .id();
    run(&mut again, 2);
    assert_eq!(factory(&mut again).len(), 5);
    let furnace = named(&mut again, "furnace");
    again.world_mut().despawn(furnace);
    again.world_mut().flush();
    assert_eq!(factory(&mut again).len(), 4);
    load_now(again.world_mut(), "one").unwrap();
    assert!(again.world().get_entity(more).is_err());
    assert_eq!(factory(&mut again).fingerprint(), was);
    run(&mut again, 500);
    assert_eq!(factory(&mut again).fingerprint(), b);
}

#[test]
fn it_makes_as_much_when_nobody_is_near() {
    let made = |far: bool| {
        let folder = tempfile::tempdir().unwrap();
        let mut app = game(folder.path());
        app.world_mut().resource_mut::<Sleepers>().beyond = Some(100.0);
        open_now(app.world_mut(), "base").unwrap();
        // Two that see it, or one who looks at the drill only.
        app.world_mut()
            .spawn((VoxelViewer::default(), Transform::default()));
        let other = app
            .world_mut()
            .spawn((VoxelViewer::default(), Transform::from_xyz(500.0, 0.0, 0.0)))
            .id();
        run(&mut app, 30);
        if far {
            app.world_mut().despawn(other);
        }
        run(&mut app, 1000);
        let asleep = app.world().resource::<Sleepers>().count();
        let made = factory(&mut app).fingerprint();
        // Back again: it still is the same machine.
        app.world_mut()
            .spawn((VoxelViewer::default(), Transform::from_xyz(500.0, 0.0, 0.0)));
        run(&mut app, 100);
        let chest = id(&mut app, "chest");
        let there = factory(&mut app).has(chest, "iron");
        assert_eq!(factory(&mut app).len(), 4);
        (asleep, made, there, factory(&mut app).fingerprint())
    };
    let (near, far) = (made(false), made(true));
    assert_eq!((near.0, far.0), (0, 2));
    assert_eq!((near.1, near.2, near.3), (far.1, far.2, far.3));
    assert!(near.2 > 20);
}

#[test]
fn each_level_has_its_own_and_time_can_be_caught_up() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    let world = app.world_mut();
    let mut rest = Vec::new();
    for name in ["a", "b"] {
        let level = world.spawn(Level::new(name).resting()).id();
        rest.push(
            world
                .spawn((Factory::new("machines.json"), ChildOf(level)))
                .id(),
        );
        let mut one = Vec::new();
        for (kind, at) in [("pump", 0.0), ("furnace", 1.0), ("chest", 2.0)] {
            let at = Transform::from_xyz(at, 0.0, 0.0);
            let name = Name::new(kind);
            one.push(
                world
                    .spawn((Machine::new(kind), at, name, ChildOf(level)))
                    .id(),
            );
        }
        world.entity_mut(one[0]).insert(Connects {
            pipes: vec![PipeTo {
                to: "furnace".into(),
                item: "water".into(),
                room: 50,
            }],
            ..Connects::default()
        });
        world.entity_mut(one[1]).insert(Connects {
            belts: vec![BeltTo {
                to: "chest".into(),
                ..BeltTo::default()
            }],
            ..Connects::default()
        });
    }
    // Both levels rest, and go on.
    run(&mut app, 1002);
    let food = |app: &App, e: Entity| {
        app.world()
            .get::<Factory>(e)
            .unwrap()
            .made_and_used("food")
            .0
    };
    assert_eq!(food(&app, rest[0]), food(&app, rest[1]));
    assert!(food(&app, rest[0]) >= 48, "{}", food(&app, rest[0]));
    let mut one = app.world_mut().get_mut::<Factory>(rest[0]).unwrap();
    one.behind = 20_000;
    one.hurry = 1000;
    let before = one.now();
    run(&mut app, 1);
    let one = app.world().get::<Factory>(rest[0]).unwrap();
    assert!(one.behind > 0 && one.now() - before > 500);
    run(&mut app, 100);
    let one = app.world().get::<Factory>(rest[0]).unwrap();
    assert_eq!((one.behind, one.now() - before), (0, 20_101));
    assert!(food(&app, rest[0]) > food(&app, rest[1]) + 900);
}

#[test]
fn a_changed_file_changes_the_machines() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    open_now(app.world_mut(), "base").unwrap();
    run(&mut app, 100);
    let slow = factory(&mut app).made_and_used("ore").0;
    assert_eq!(slow, 4);
    let faster = RULES.replace(
        "\"ticks\": 20 },\n        \"smelt\"",
        "\"ticks\": 2 },\n        \"smelt\"",
    );
    assert_ne!(faster, RULES);
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(folder.path().join("machines.json"), faster).unwrap();
    run(&mut app, 100);
    let fast = factory(&mut app).made_and_used("ore").0;
    assert!(fast > slow + 6, "{fast}");
}
