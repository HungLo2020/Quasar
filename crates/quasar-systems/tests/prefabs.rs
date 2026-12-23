//! Prefabs that a running game spawns.
use quasar_components::render::Mesh;
use quasar_components::{AssetRoot, ComponentsPlugin, Persistent, Transform};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_runtime::{App, FixedTick};
use quasar_scene::ecs::SceneId;
use quasar_systems::prefabs::{SpawnPrefab, spawn_prefab};
use std::path::PathBuf;

const WOLF: &str = r#"{"format": 1, "name": "wolf", "nodes": [
    {"id": "wolf", "name": "Wolf", "components": {
        "Transform": {"translation": [0, 1, 0], "scale": [2, 2, 2]}, "Persistent": null}},
    {"id": "body", "parent": "wolf", "components": {
        "Transform": {"translation": [0, 0.5, 0]}, "Mesh": {"color": [1, 0, 0, 1]}}}
]}"#;
const PAIR: &str = r#"{"format": 1, "name": "pair", "nodes": [
    {"id": "a", "components": {"Transform": {}},
     "instance": {"scene": "wolf.scene.json", "overrides": {"body:Mesh.color": [0, 1, 0, 1]}}},
    {"id": "b", "components": {"Transform": {"translation": [3, 0, 0]}}}
]}"#;

fn app(name: &str) -> (App, PathBuf) {
    let folder = std::env::temp_dir().join(format!("quasar-prefabs-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("wolf.scene.json"), WOLF).unwrap();
    std::fs::write(folder.join("pair.scene.json"), PAIR).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(&folder))
        .add_plugins(ComponentsPlugin);
    app.world_mut()
        .get_resource_or_init::<quasar_reflect::TypeRegistry>()
        .register_component::<Mesh>();
    (app, folder)
}

#[derive(Component)]
struct Strength(u32);

#[test]
fn a_system_spawns_a_prefab_and_adds_to_it() {
    let (mut app, folder) = app("system");
    app.add_systems(FixedTick, |mut commands: Commands| {
        commands
            .spawn_prefab("wolf.scene.json", Transform::from_xyz(10.0, 0.0, 0.0))
            .insert(Strength(7));
    });
    app.run_ticks(2);
    let world = app.world_mut();
    let mut wolves = world.query::<(
        &Name,
        &Transform,
        &Strength,
        &SceneId,
        &Children,
        Has<Persistent>,
    )>();
    let found: Vec<_> = wolves.iter(world).collect();
    assert_eq!(found.len(), 2);
    for (name, at, strength, id, children, persistent) in found {
        assert_eq!(
            (name.as_str(), strength.0, id.0.as_str()),
            ("Wolf", 7, "wolf")
        );
        // Where it stands in its file counts, and so does its size.
        assert_eq!(at.translation, Vec3::new(10.0, 1.0, 0.0));
        assert_eq!(at.scale, Vec3::splat(2.0));
        assert!(persistent);
        let body = world.get::<Mesh>(children[0]).unwrap();
        assert_eq!(body.color, [1.0, 0.0, 0.0, 1.0]);
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn several_top_nodes_and_prefabs_inside_are_below_the_entity() {
    let (mut app, folder) = app("pair");
    let world = app.world_mut();
    let pair = spawn_prefab(world, "pair.scene.json", Transform::from_xyz(0.0, 5.0, 0.0)).unwrap();
    assert_eq!(world.get::<Transform>(pair).unwrap().translation.y, 5.0);
    assert_eq!(world.get::<Children>(pair).unwrap().len(), 2);
    let mut meshes = world.query::<(&Mesh, &SceneId)>();
    let (mesh, id) = meshes.single(world).unwrap();
    assert_eq!(mesh.color, [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(id.0, "a/body");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_prefab_with_a_mistake_spawns_nothing_of_it() {
    let (mut app, folder) = app("mistake");
    let bad = WOLF.replace("\"Mesh\"", "\"Mush\"");
    std::fs::write(folder.join("bad.scene.json"), bad).unwrap();
    let world = app.world_mut();
    let before = world.query::<&Transform>().iter(world).count();
    for (path, says) in [("bad.scene.json", "Mush"), ("none.scene.json", "none")] {
        let problem = spawn_prefab(world, path, Transform::default()).unwrap_err();
        assert!(problem.contains(says), "{problem}");
    }
    assert_eq!(world.query::<&Transform>().iter(world).count(), before);
    std::fs::remove_dir_all(folder).unwrap();
}
