//! One number that takes the planet along.
use quasar::prelude::*;
use std::time::Duration;
use terra_nova::values::*;

const RULES: &str = r#"{
    "values": {"life": {"range": [0, 1]}},
    "links": [
        {"value": "life", "entity": "Sky", "field": "Sky.day.top",
            "points": [[0, [0.5, 0.2, 0.1]], [0.6, [0.1, 0.2, 0.6]]]},
        {"value": "life", "entity": "Land", "field": "Terrain.amounts.grass",
            "points": [[0.3, 0], [0.9, 1]]},
        {"value": "life", "entity": "Sea", "field": "Transform.translation.1",
            "points": [[0.2, -30], [0.7, 0]]}
    ],
    "stages": [
        {"name": "Rain", "value": "life", "at": 0.25},
        {"name": "Grass", "value": "life", "at": 0.5}
    ]
}"#;

#[test]
fn one_value_changes_a_planet_both_ways_without_jumps() {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, ValuesPlugin))
        .insert_resource(ValueRules::from_json(RULES).unwrap());
    let world = app.world_mut();
    let planet = world.spawn(WorldValues::default()).id();
    let sky = world.spawn((Name::new("Sky"), Sky::default())).id();
    let land = world.spawn((Name::new("Land"), Terrain::default())).id();
    let sea = world.spawn((Name::new("Sea"), Transform::IDENTITY)).id();
    app.startup();
    let look = |app: &App| {
        let world = app.world();
        let amounts = &world.get::<Terrain>(land).unwrap().amounts;
        [
            world.get::<Sky>(sky).unwrap().day.top[0],
            world.get::<Transform>(sea).unwrap().translation.y / 30.0,
            amounts.get("grass").copied().unwrap_or(-9.0),
        ]
    };
    app.frame(Duration::from_millis(50));
    assert_eq!(look(&app), [0.5, -1.0, 0.0]);
    let mut stages = Vec::new();
    let mut go = |app: &mut App, to: f64| {
        let mut values = app.world_mut().get_mut::<WorldValues>(planet).unwrap();
        values.go_to("life", to, 10.0);
        let mut before = look(app);
        for _ in 0..205 {
            app.frame(Duration::from_millis(50));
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
    assert!(values.moves.is_empty() && values.stages.contains("Grass"));
    // One that was saved does not tell again what it knows.
    let text = serde_json::to_string(values).unwrap();
    assert_eq!(&serde_json::from_str::<WorldValues>(&text).unwrap(), values);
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
}

#[test]
fn a_file_with_a_mistake_says_where() {
    let wrong = r#"{"values": {}, "stages": [],
        "links": [{"value": "a", "entity": "E", "field": "B.c", "points": []}]}"#;
    assert!(ValueRules::from_json(wrong).unwrap_err().contains("B.c"));
}
