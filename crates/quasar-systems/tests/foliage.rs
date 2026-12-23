//! Plants on landscapes in a running game.
use quasar_components::physics::{Character, Collider};
use quasar_components::{AssetRoot, Camera, ComponentsPlugin, Foliage, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::foliage::{FoliageView, PlantSquare, TerrainPlants};
use quasar_systems::physics::{Physics, PhysicsPlugin};
use quasar_systems::terrain::*;
use std::time::Duration;

const PLACE: Vec3 = Vec3::new(100.0, 10.0, 0.0);

fn app(foliage: Foliage) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
    let world = app.world_mut();
    let place = Transform::from_translation(PLACE);
    let entity = world.spawn((Terrain::default(), foliage, place)).id();
    app.startup();
    (app, entity)
}

fn run(app: &mut App, ticks: u32) {
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
}

/// Nothing but what is planted.
fn bare() -> Foliage {
    let names = ["grass", "flower", "bush", "tree", "pine", "stone"];
    Foliage {
        amounts: names.map(|n| (n.into(), 0.0)).into(),
        ..Foliage::default()
    }
}

#[test]
fn trunks_are_in_the_way_until_they_are_felled() {
    let folder = tempfile::tempdir().unwrap();
    let foliage = Foliage {
        saves: folder.path().join("plants").to_str().unwrap().into(),
        ..bare()
    };
    let (mut app, entity) = app(foliage.clone());
    run(&mut app, 1);
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    let tree = plants.kinds().find("tree").unwrap();
    let id = plants.add(tree, [5.0, 0.0], 0.0, 1.0).unwrap();
    plants.add(tree, [5.0, 20.0], 0.0, 1.0).unwrap();
    let walker = app
        .world_mut()
        .spawn((
            Character {
                walk: Vec3::X * 4.0,
                ..Character::default()
            },
            Collider::capsule(0.4, 1.8),
            Transform::from_translation(PLACE + Vec3::Y),
        ))
        .id();
    let at = |app: &App| app.world().get::<Transform>(walker).unwrap().translation.x - 100.0;
    run(&mut app, 25);
    assert!((at(&app) - 4.3).abs() < 0.1, "{}", at(&app));

    // A ray finds the trunk, and tells what it belongs to.
    let hit = |app: &App| {
        let physics = app.world().resource::<Physics>();
        physics.cast_ray(PLACE + Vec3::new(50.0, 1.0, 0.0), Vec3::NEG_X, 48.0)
    };
    let found = hit(&app).unwrap();
    assert!(found.entity == entity && (found.point.x - 105.3).abs() < 0.05);
    assert!(found.normal.dot(Vec3::X) > 0.9);

    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    assert!(plants.remove(id));
    run(&mut app, 60);
    assert!(at(&app) > 12.0, "{}", at(&app));
    app.world_mut().run_schedule(Shutdown);

    // It stays gone, and the other one stays there.
    let (mut again, entity) = self::app(foliage);
    run(&mut again, 1);
    let world = again.world();
    let land = world.get::<TerrainLand>(entity).unwrap();
    let plants = world.get::<TerrainPlants>(entity).unwrap();
    let near = |z: f32| plants.near(land, Vec3::new(5.0, 0.0, z), 1.0, Some(tree));
    assert!(near(0.0).is_empty() && near(20.0).len() == 1);
}

#[test]
fn trees_that_grow_become_solid() {
    let (mut app, entity) = app(bare());
    run(&mut app, 1);
    let world = app.world();
    let land = world.get::<TerrainLand>(entity).unwrap();
    let plants = world.get::<TerrainPlants>(entity).unwrap();
    let tree = plants.kinds().find("tree");
    let square = PlantSquare {
        kind: tree.unwrap(),
        from: [-100.0; 2],
        to: [100.0; 2],
    };
    let tree = plants.in_square(land, &square)[0].at + PLACE;
    app.world_mut().spawn((
        quasar_components::physics::Body::default(),
        Collider::sphere(0.5),
        Transform::from_translation(tree + Vec3::new(1.5, 20.0, 0.0)),
    ));
    run(&mut app, 2);
    let solid = |app: &App| {
        let physics = app.world().resource::<Physics>();
        let found = physics.within(tree + Vec3::Y * 1.5, 0.1);
        found.contains(&entity)
    };
    assert!(!solid(&app));
    let set = |app: &mut App, amount: f32| {
        let mut foliage = app.world_mut().get_mut::<Foliage>(entity).unwrap();
        foliage.amounts.insert("tree".into(), amount);
        run(app, 2);
    };
    set(&mut app, 1.0);
    assert!(solid(&app));
    set(&mut app, 0.0);
    assert!(!solid(&app));
}

#[test]
fn files_say_what_grows_and_only_what_is_near_is_listed() {
    let folder = tempfile::tempdir().unwrap();
    let text = r#"{"format": 1, "plants": [
        {"name": "reed", "density": 40, "distance": 40},
        {"name": "palm", "shape": "tree", "density": 1, "distance": 200}
    ]}"#;
    std::fs::write(folder.path().join("plants.json"), text).unwrap();
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin);
    app.add_plugins(TerrainPlugin);
    app.insert_resource(AssetRoot::folder(folder.path()));
    let foliage = |plants: &str| Foliage {
        plants: plants.into(),
        ..Foliage::default()
    };
    let world = app.world_mut();
    let entity = world
        .spawn((
            Terrain::default(),
            foliage("plants.json"),
            Transform::default(),
        ))
        .id();
    let wrong = world
        .spawn((
            Terrain::default(),
            foliage("nothing.json"),
            Transform::default(),
        ))
        .id();
    app.startup();
    for _ in 0..1000 {
        run(&mut app, 1);
        let view = app.world().get::<FoliageView>(entity);
        if view.is_some_and(|v| !v.is_loading()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let world = app.world();
    assert!(
        !world
            .get::<TerrainPlants>(wrong)
            .unwrap()
            .problems()
            .is_empty()
    );
    let view = world.get::<FoliageView>(entity).unwrap();
    assert!(!view.is_loading());
    for (kind, far, density) in [(0, 40.0, 0.4), (1, 200.0, 0.01)] {
        let tiles = view.tiles().filter(|t| t.kind == kind);
        let all: Vec<_> = tiles.flat_map(|t| t.plants.iter()).collect();
        let near = all.iter().filter(|p| p.at.length() < far).count() as f32;
        let area = std::f32::consts::PI * far * far;
        assert!((near / area / density - 1.0).abs() < 0.1, "{near}");
        assert!(all.iter().all(|p| p.at.length() < far * 2.0));
    }
}

/// More changes in one tick than a landscape remembers one by one.
#[test]
fn trunks_stay_on_the_ground_after_many_changes_at_once() {
    let (mut app, entity) = app(bare());
    run(&mut app, 1);
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    let tree = plants.kinds().find("tree").unwrap();
    plants.add(tree, [5.0, 0.0], 0.0, 1.0).unwrap();
    app.world_mut().spawn((
        Character::default(),
        Collider::capsule(0.4, 1.8),
        Transform::from_translation(PLACE + Vec3::Y),
    ));
    run(&mut app, 2);
    // What physics has of it: rays and `within` look at the plants themselves.
    let trunk = |app: &App| {
        let physics = app.world().resource::<Physics>().dim3().unwrap();
        let mut all = physics.colliders.iter().map(|(_, c)| c);
        let trunk = all.find(|c| c.shape().as_cylinder().is_some());
        trunk.unwrap().translation().y
    };
    let before = trunk(&app);
    let mut land = app.world_mut().get_mut::<TerrainLand>(entity).unwrap();
    for _ in 0..400 {
        let brush = Brush {
            at: [5.0, 0.0],
            radius: 6.0,
            soft: 0.0,
        };
        land.apply(&brush, &Stroke::Raise(0.05)).unwrap();
    }
    run(&mut app, 2);
    let raised = trunk(&app) - before;
    assert!((raised - 20.0).abs() < 0.1, "{raised}");
}

#[test]
fn a_felled_tree_is_gone_also_if_it_was_out_of_sight() {
    let folder = tempfile::tempdir().unwrap();
    let text = r#"{"format": 1, "plants": [{"name": "palm", "density": 0, "distance": 40}]}"#;
    std::fs::write(folder.path().join("plants.json"), text).unwrap();
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, TerrainPlugin));
    app.insert_resource(AssetRoot::folder(folder.path()));
    let foliage = Foliage {
        plants: "plants.json".into(),
        saves: folder.path().join("plants").to_str().unwrap().into(),
        ..Foliage::default()
    };
    let world = app.world_mut();
    let land = (Terrain::default(), foliage.clone(), Transform::default());
    let entity = world.spawn(land).id();
    let camera = world.spawn((Camera::default(), Transform::default())).id();
    app.startup();
    run(&mut app, 1);
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    let tree = plants.add(0, [5.0, 5.0], 0.0, 1.0).unwrap();
    let seen = |x: f32, app: &mut App| {
        let mut at = app.world_mut().get_mut::<Transform>(camera).unwrap();
        at.translation.x = x;
        run(app, 1);
        for _ in 0..1000 {
            app.world_mut().run_schedule(Extract);
            let view = app.world().get::<FoliageView>(entity).unwrap();
            if !view.is_loading() {
                return view.tiles().map(|t| t.plants.len()).sum::<usize>();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the plants never come");
    };
    assert_eq!(seen(0.0, &mut app), 1);
    // A bit too far to see, and not far enough to be forgotten.
    seen(55.0, &mut app);
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    assert!(plants.remove(tree));
    seen(55.0, &mut app);
    assert_eq!(seen(0.0, &mut app), 0);
}

#[test]
fn what_was_planted_is_there_when_the_land_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let foliage = Foliage {
        saves: folder.path().join("plants").to_str().unwrap().into(),
        ..bare()
    };
    let (mut app, entity) = app(foliage.clone());
    run(&mut app, 1);
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    let id = plants.add(0, [5.0, 5.0], 0.0, 1.0).unwrap();
    run(&mut app, 1);
    app.world_mut().despawn(entity);
    let entity = (app.world_mut()).spawn((Terrain::default(), foliage)).id();
    run(&mut app, 1);
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    assert!(plants.remove(id));
}
