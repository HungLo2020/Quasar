#![cfg(feature = "ecs")]

use quasar_ecs::prelude::*;
use quasar_reflect::TypeRegistry;
use quasar_scene::ecs::{SceneId, capture, instantiate};
use quasar_scene::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Component, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Health {
    current: i32,
    max: i32,
}

#[derive(Component, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Transform {
    translation: [f32; 3],
}

fn world() -> World {
    let mut world = World::new();
    world.init_resource::<TypeRegistry>();
    world
        .resource_mut::<TypeRegistry>()
        .register_component::<Health>()
        .register_component::<Transform>();
    world
}

fn scenes() -> (Scene, MemoryAssets) {
    let prefab = Scene::builder("crate")
        .node("box", |n| {
            n.component("Health", json!({"current": 10, "max": 10}))
        })
        .node("lid", |n| {
            n.parent("box")
                .component("Transform", json!({"translation": [0.0, 1.0, 0.0]}))
        })
        .build();
    let mut assets = MemoryAssets::default();
    assets.scenes.insert("crate.scene.json".into(), prefab);
    let level = Scene::builder("level")
        .node("hero", |n| {
            n.name("Hero")
                .with("Health", &Health { current: 3, max: 5 })
                .component("Transform", json!({"translation": [1.0, 2.0, 3.0]}))
        })
        .node("crate", |n| {
            n.parent("hero")
                .instance("crate.scene.json")
                .override_value("box:Health.max", json!(99))
        })
        .build();
    (level, assets)
}

#[test]
fn instantiate_maps_authoring_paths_to_entities() {
    let mut world = world();
    let (level, assets) = scenes();
    let spawned = instantiate(&mut world, &level, &assets).unwrap();
    let keys: Vec<_> = spawned.entities.keys().cloned().collect();
    assert_eq!(keys, ["crate", "crate/box", "crate/lid", "hero"]);
    let hero = spawned.entities["hero"];
    assert_eq!(
        world.get::<Health>(hero),
        Some(&Health { current: 3, max: 5 })
    );
    assert_eq!(world.get::<Name>(hero).unwrap().as_str(), "Hero");
    let boxed = spawned.entities["crate/box"];
    assert_eq!(world.get::<Health>(boxed).unwrap().max, 99);
    assert_eq!(
        world.get::<ChildOf>(boxed).unwrap().parent(),
        spawned.entities["crate"]
    );
    assert_eq!(
        world
            .get::<ChildOf>(spawned.entities["crate"])
            .unwrap()
            .parent(),
        hero
    );
    assert_eq!(
        world.get::<SceneId>(spawned.entities["crate/lid"]),
        Some(&SceneId("crate/lid".into()))
    );
}

#[test]
fn unregistered_components_fail_before_spawning() {
    let mut world = world();
    let scene = Scene::builder("s")
        .node("a", |n| {
            n.component("Health", json!({"current": 1, "max": 1}))
        })
        .node("b", |n| n.component("Mystery", json!(1)))
        .build();
    let err = instantiate(&mut world, &scene, &NoAssets).unwrap_err();
    assert_eq!(
        err,
        SceneError::Invalid(vec![Problem::UnknownComponent {
            node: "b".into(),
            name: "Mystery".into()
        }])
    );
    assert_eq!(world.query::<&SceneId>().iter(&world).count(), 0);
}

#[test]
fn capture_round_trips_the_world() {
    let mut world = world();
    let (level, assets) = scenes();
    instantiate(&mut world, &level, &assets).unwrap();
    let captured = capture(&mut world, "level");
    let text = captured.to_text();
    let ids: Vec<_> = captured.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["crate", "crate~box", "crate~lid", "hero"]);
    assert_eq!(
        captured.node("crate~box").unwrap().parent.as_deref(),
        Some("crate")
    );
    // Re-spawn the capture into a fresh world and capture again: identical.
    let mut other = self::world();
    let reloaded = Scene::from_text(&text).unwrap();
    instantiate(&mut other, &reloaded, &NoAssets).unwrap();
    let again = capture(&mut other, "level");
    // Paths differ only by the ~ spelling, which capture applies again.
    assert_eq!(again.nodes.len(), captured.nodes.len());
    for (a, b) in again.nodes.iter().zip(&captured.nodes) {
        assert_eq!(a.components, b.components);
        assert_eq!(a.name, b.name);
    }
}
