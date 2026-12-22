//! Worlds that change bit by bit, in a running game.
use quasar_components::{AssetRoot, Camera, ComponentsPlugin, Sky, Terrain, Transform, Water};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::sky::SkyPlugin;
use quasar_systems::terrain::{TerrainLand, TerrainPlugin};
use quasar_systems::values::*;
use std::time::Duration;

const RULES: &str = r#"{
    "format": 1,
    "values": {"life": {"range": [0, 1]}, "rot": {"range": [0, 100], "start": 5}},
    "links": [
        {"value": "life", "entity": "Sky", "field": "Sky.day.top",
            "points": [[0, [0.5, 0.2, 0.1]], [0.6, [0.1, 0.2, 0.6]]]},
        {"value": "life", "entity": "Land", "field": "Terrain.amounts.grass",
            "points": [[0.3, 0], [0.9, 1]]},
        {"value": "life", "entity": "Sea", "field": "Transform.translation.1",
            "points": [[0.2, -30], [0.7, 0]]},
        {"value": "rot", "field": "WorldValues.radius", "points": [[0, 0]]},
        {"value": "rot", "entity": "Sky", "field": "Sky.haze", "seen": true,
            "points": [[0, 1], [100, 3]]}
    ],
    "stages": [
        {"name": "Rain", "value": "life", "at": 0.25},
        {"name": "Grass", "value": "life", "at": 0.5}
    ]
}"#;

fn app(rules: &str) -> (tempfile::TempDir, App, [Entity; 4]) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("planet.json"), rules).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.path().into()))
        .add_plugins((ComponentsPlugin::default(), SkyPlugin, TerrainPlugin));
    app.add_plugins(ValuesPlugin);
    let world = app.world_mut();
    let planet = world.spawn(WorldValues::new("planet.json")).id();
    let sky = world.spawn((Name::new("Sky"), Sky::default())).id();
    let land = world.spawn((Name::new("Land"), Terrain::default())).id();
    let sea = world.spawn((Name::new("Sea"), Water::sea())).id();
    app.startup();
    (folder, app, [planet, sky, land, sea])
}

fn run(app: &mut App, seconds: f32) {
    for _ in 0..(seconds * 20.0).round() as u32 {
        app.frame(Duration::from_millis(50));
    }
}

#[test]
fn one_value_changes_a_planet_both_ways_without_jumps() {
    let (_folder, mut app, [planet, sky, land, sea]) = app(RULES);
    let look = |app: &App| {
        let world = app.world();
        let amounts = &world.get::<Terrain>(land).unwrap().amounts;
        [
            world.get::<Sky>(sky).unwrap().day.top[0],
            world.get::<Transform>(sea).unwrap().translation.y / 30.0,
            amounts.get("grass").copied().unwrap_or(-9.0),
        ]
    };
    run(&mut app, 0.1);
    assert_eq!(look(&app), [0.5, -1.0, 0.0]);
    let mut stages = Vec::new();
    let mut go = |app: &mut App, to: f64| {
        let mut values = app.world_mut().get_mut::<WorldValues>(planet).unwrap();
        values.go_to("life", to, 10.0);
        let mut before = look(app);
        for _ in 0..205 {
            run(app, 0.05);
            let now = look(app);
            for (a, b) in before.iter().zip(now) {
                assert!((a - b).abs() < 0.02, "{before:?} {now:?}");
            }
            before = now;
            let mut told = app.world_mut().resource_mut::<Messages<StageReached>>();
            stages.extend(told.drain().map(|s| (s.stage, s.reached)));
        }
    };
    go(&mut app, 1.0);
    assert_eq!(look(&app), [0.1, 0.0, 1.0]);
    let values = app.world().get::<WorldValues>(planet).unwrap();
    assert!(values.moves.is_empty() && values.has_reached("Grass"));
    // What is there follows.
    let ground = app.world().get::<TerrainLand>(land).unwrap().amounts();
    assert_eq!(ground[1], 1.0);
    go(&mut app, 0.0);
    assert_eq!(look(&app), [0.5, -1.0, 0.0]);
    let told: Vec<_> = stages.iter().map(|(s, r)| (s.as_str(), *r)).collect();
    let right = [
        ("Rain", true),
        ("Grass", true),
        ("Grass", false),
        ("Rain", false),
    ];
    assert_eq!(told, right);
    let problems = app.world().resource::<ValueFiles>().problems();
    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn areas_have_values_of_their_own() {
    let (_folder, mut app, [_, sky, ..]) = app(RULES);
    let mut swamp = WorldValues::area("", 40.0);
    swamp.set("rot", 95.0);
    app.world_mut()
        .spawn((swamp, Transform::from_xyz(100.0, 0.0, 0.0)));
    let camera = app
        .world_mut()
        .spawn((Camera::default(), Transform::default()))
        .id();
    let haze = |app: &App| app.world().get::<Sky>(sky).unwrap().haze;
    run(&mut app, 0.1);
    assert_eq!(haze(&app), 1.1);
    let mut before = haze(&app);
    for x in 0..=100 {
        let mut at = app.world_mut().get_mut::<Transform>(camera).unwrap();
        at.translation.x = x as f32;
        run(&mut app, 0.05);
        let now = haze(&app);
        assert!((now - before).abs() < 0.3, "{before} {now}");
        before = now;
    }
    run(&mut app, 0.1);
    assert!((haze(&app) - 2.9).abs() < 1e-3, "{before}");
    let at = |place: Vec3| {
        app.world_mut()
            .run_system_cached_with(
                |In(at): In<Vec3>, values: ValuesAt| values.at("rot", at),
                place,
            )
            .unwrap()
    };
    let mut at = at;
    assert_eq!(at(Vec3::ZERO), 5.0);
    assert_eq!(at(Vec3::X * 100.0), 95.0);
}

#[test]
fn it_is_kept_and_mistakes_are_told() {
    let rules = r#"{"format": 1, "values": {"heat": {"range": [0, 9]}}, "links": [
        {"value": "heat", "entity": "Nobody", "field": "Sky.haze", "points": [[0, 0]]},
        {"value": "heat", "entity": "Sky", "field": "Sky.hazy", "points": [[0, 0]]}
    ], "stages": [{"name": "Hot", "value": "heat", "at": 5}]}"#;
    let (_folder, mut app, [planet, ..]) = app(rules);
    let mut values = app.world_mut().get_mut::<WorldValues>(planet).unwrap();
    values.grow("heat", 40.0);
    run(&mut app, 1.0);
    let values = app.world().get::<WorldValues>(planet).unwrap().clone();
    assert_eq!(values.get("heat"), 9.0);
    let problems = app.world().resource::<ValueFiles>().problems();
    assert!(problems.len() == 2, "{problems:?}");
    // One that was saved is not told again what it knows.
    let text = serde_json::to_string(&values).unwrap();
    let back: WorldValues = serde_json::from_str(&text).unwrap();
    assert_eq!(back, values);
    app.world_mut().entity_mut(planet).insert(back);
    app.world_mut()
        .resource_mut::<Messages<StageReached>>()
        .clear();
    run(&mut app, 0.1);
    assert!(app.world().resource::<Messages<StageReached>>().is_empty());

    let wrong = r#"{"format": 1, "links": [{"value": "a", "field": "B.c", "points": []}]}"#;
    assert!(ValueRules::from_json(wrong).unwrap_err().contains("B.c"));
}
