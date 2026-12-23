//! Landscapes in a running game.
use quasar_components::physics::{Body, Character, CharacterState, Collider};
use quasar_components::{AssetRoot, Camera, ComponentsPlugin, Elsewhere, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::physics::{Physics, PhysicsPlugin};
use quasar_systems::terrain::*;
use std::time::Duration;

fn app(terrain: Terrain) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
    let entity = app
        .world_mut()
        .spawn((terrain, Transform::from_xyz(100.0, 10.0, 0.0)))
        .id();
    app.startup();
    (app, entity)
}

fn run(app: &mut App, ticks: u32) {
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
}

fn brush(x: f32, z: f32, radius: f32) -> Brush {
    Brush {
        at: [x, z],
        radius,
        soft: 0.0,
    }
}

#[test]
fn things_stand_walk_and_fall_on_it() {
    let (mut app, entity) = app(Terrain::endless("hills", 5));
    let land = |app: &App, x: f32, z: f32| {
        let land = app.world().get::<TerrainLand>(entity).unwrap();
        land.height(x - 100.0, z).unwrap() + 10.0
    };
    run(&mut app, 1);
    let start = land(&app, 0.0, 0.0);
    let ball = app
        .world_mut()
        .spawn((
            Body::default(),
            Collider::sphere(0.5),
            Transform::from_xyz(3.0, start + 6.0, 3.0),
        ))
        .id();
    let walker = app
        .world_mut()
        .spawn((
            Character {
                walk: Vec3::new(6.0, 0.0, 2.0),
                max_slope: 60.0,
                ..Character::default()
            },
            Collider::capsule(0.4, 1.8),
            Transform::from_xyz(0.0, start + 1.0, 0.0),
        ))
        .id();
    let mut on_ground = 0;
    for _ in 0..200 {
        run(&mut app, 1);
        let at = app.world().get::<Transform>(walker).unwrap().translation;
        let foot = at.y - 0.9 - land(&app, at.x, at.z);
        assert!((-0.1..1.5).contains(&foot), "{foot} above ground at {at}");
        let state = app.world().get::<CharacterState>(walker).unwrap();
        on_ground += u32::from(state.on_ground);
    }
    let at = app.world().get::<Transform>(walker).unwrap().translation;
    assert!(at.x > 50.0 && on_ground > 180, "{at} {on_ground}");
    let at = app.world().get::<Transform>(ball).unwrap().translation;
    assert!((at.y - 0.5 - land(&app, at.x, at.z)).abs() < 0.3, "{at}");

    // Rays find it far away from everything that moves.
    let physics = app.world().resource::<Physics>();
    let hit = physics
        .cast_ray(Vec3::new(4000.0, 900.0, -700.0), Vec3::NEG_Y, 2000.0)
        .unwrap();
    assert_eq!(hit.entity, entity);
    assert!((hit.point.y - land(&app, 4000.0, -700.0)).abs() < 0.01);
}

#[test]
fn digging_takes_the_ground_away_from_below() {
    let folder = tempfile::tempdir().unwrap();
    let terrain = Terrain {
        saves: folder.path().join("land").to_str().unwrap().into(),
        ..Terrain::default()
    };
    let (mut app, entity) = app(terrain.clone());
    let crate_ = app
        .world_mut()
        .spawn((
            Body::default(),
            Collider::cuboid(1.0, 1.0, 1.0),
            Transform::from_xyz(100.0, 11.0, 0.0),
        ))
        .id();
    let height = |app: &App| app.world().get::<Transform>(crate_).unwrap().translation.y;
    run(&mut app, 40);
    assert!((height(&app) - 10.5).abs() < 0.05, "{}", height(&app));
    let change = |app: &mut App, stroke: Stroke| {
        let mut land = app.world_mut().get_mut::<TerrainLand>(entity).unwrap();
        land.apply(&brush(0.0, 0.0, 6.0), &stroke).unwrap();
    };
    change(&mut app, Stroke::Raise(-3.0));
    run(&mut app, 60);
    assert!((height(&app) - 7.5).abs() < 0.05, "{}", height(&app));
    change(&mut app, Stroke::Cut);
    run(&mut app, 60);
    assert!(height(&app) < -5.0);
    app.world_mut().run_schedule(Shutdown);

    // Another start finds it as it was left.
    let (mut again, entity) = self::app(terrain);
    run(&mut again, 1);
    let land = again.world().get::<TerrainLand>(entity).unwrap();
    assert_eq!(land.height(0.0, 0.0), None);
    assert_eq!(land.surface(0.0, 0.0).0, -3.0);
    assert_eq!(land.height(8.0, 0.0), Some(0.0));
}

#[test]
fn files_make_it_and_mistakes_are_told() {
    let folder = tempfile::tempdir().unwrap();
    let values = (0..33 * 33).map(|i| (i % 33 * 1985) as u16).collect();
    let picture = HeightPicture::new(33, 33, values).unwrap();
    std::fs::write(folder.path().join("h.png"), picture.to_png().unwrap()).unwrap();
    std::fs::write(
        folder.path().join("g.json"),
        r#"{"format": 1, "grounds": [{"name": "sand"}, {"name": "snow", "height": [30, 99]}]}"#,
    )
    .unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder.path()))
        .add_plugins((ComponentsPlugin, TerrainPlugin));
    let mut terrain = Terrain::picture("h.png", [320.0, 320.0], 50.0);
    terrain.grounds = "g.json".into();
    terrain.amounts.insert("snow".into(), 0.0);
    let entity = app.world_mut().spawn(terrain).id();
    let bad = app
        .world_mut()
        .spawn(Terrain::picture("no.png", [9.0; 2], 1.0));
    let bad = bad.id();
    app.startup();
    run(&mut app, 1);
    let land = app.world().get::<TerrainLand>(entity).unwrap();
    assert!(land.problems().is_empty(), "{:?}", land.problems());
    assert!(land.height(0.0, 0.0).unwrap() > 20.0);
    assert_eq!(land.height(161.0, 0.0), None);
    assert_eq!(land.ground(-100.0, 0.0), Some("sand"));
    // There would be snow, but there is none of it yet.
    assert_eq!(land.ground(140.0, 0.0), Some("sand"));
    let problems = app.world().get::<TerrainLand>(bad).unwrap().problems();
    assert!(problems[0].contains("no.png"), "{problems:?}");
    app.world_mut()
        .get_mut::<Terrain>(entity)
        .unwrap()
        .amounts
        .clear();
    run(&mut app, 1);
    let land = app.world().get::<TerrainLand>(entity).unwrap();
    assert_eq!(land.ground(140.0, 0.0), Some("snow"));
}

fn dig(app: &mut App, entity: Entity) {
    let mut land = app.world_mut().get_mut::<TerrainLand>(entity).unwrap();
    land.apply(&brush(0.0, 0.0, 6.0), &Stroke::Raise(-3.0))
        .unwrap();
}

#[test]
fn a_save_that_fails_is_tried_again() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("land");
    // Nothing can be written into it.
    std::fs::write(&path, "in the way").unwrap();
    let terrain = Terrain {
        saves: path.to_str().unwrap().into(),
        ..Terrain::default()
    };
    let (mut app, entity) = app(terrain);
    run(&mut app, 1);
    dig(&mut app, entity);
    let mut land = app.world_mut().get_mut::<TerrainLand>(entity).unwrap();
    for _ in 0..2 {
        assert!(land.save().is_err());
        assert_eq!(land.problems().len(), 1);
    }
    std::fs::remove_file(&path).unwrap();
    land.save().unwrap();
    assert!(land.problems().is_empty());
    assert!(path.read_dir().unwrap().next().is_some());
}

#[test]
fn what_was_dug_is_there_when_the_terrain_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let terrain = Terrain {
        saves: folder.path().join("land").to_str().unwrap().into(),
        ..Terrain::default()
    };
    let (mut app, mut entity) = app(terrain.clone());
    // It goes with its entity, and without it.
    for whole in [true, false] {
        run(&mut app, 1);
        dig(&mut app, entity);
        run(&mut app, 1);
        if whole {
            app.world_mut().despawn(entity);
        } else {
            app.world_mut().entity_mut(entity).remove::<Terrain>();
        }
        run(&mut app, 1);
        entity = app.world_mut().spawn(terrain.clone()).id();
    }
    run(&mut app, 1);
    let land = app.world().get::<TerrainLand>(entity).unwrap();
    assert_eq!(land.height(0.0, 0.0), Some(-6.0));
}

#[test]
fn the_land_is_seen_from_the_camera_of_this_player() {
    let (mut app, entity) = app(Terrain::default());
    let world = app.world_mut();
    let camera = |order, y| {
        let camera = Camera {
            order,
            ..Camera::default()
        };
        (camera, Transform::from_xyz(100.0, y, 0.0))
    };
    world.spawn(camera(0, 15.0));
    world.spawn((camera(-1, 300.0), Elsewhere));
    run(&mut app, 1);
    app.world_mut().run_schedule(Extract);
    let view = app.world().get::<TerrainView>(entity).unwrap();
    assert_eq!(view.above(), 5.0);
}

#[cfg(feature = "navigation")]
#[test]
fn agents_find_their_way_across_it() {
    use quasar_systems::foliage::{Foliage, TerrainPlants};
    use quasar_systems::navigation::*;
    let mut app = App::new();
    let files = tempfile::tempdir().unwrap();
    let kinds = r#"{"format": 1, "plants": [{"name": "tree", "density": 0, "trunk": [0.5, 6]}]}"#;
    std::fs::write(files.path().join("trees.json"), kinds).unwrap();
    app.insert_resource(AssetRoot(files.path().into()));
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d(), NavigationPlugin));
    // So that the test doesn't depend on how busy the computer is.
    app.insert_resource(NavigationSettings {
        fixed_delay: 1,
        ..Default::default()
    });
    let foliage = Foliage {
        plants: "trees.json".into(),
        ..Default::default()
    };
    let terrain = (Terrain::endless("hills", 5), foliage);
    let at = Transform::from_xyz(100.0, 10.0, 0.0);
    let entity = app.world_mut().spawn((terrain, at)).id();
    app.startup();
    run(&mut app, 2);
    let world = app.world_mut();
    let ground = |world: &World, x: f32, z: f32| {
        let land = world.get::<TerrainLand>(entity).unwrap();
        Vec3::new(x, land.height(x - 100.0, z).unwrap() + 10.0, z)
    };
    // A fence of trees between it and where it goes, far from anything that
    // physics makes ground for.
    let mut plants = world.get_mut::<TerrainPlants>(entity).unwrap();
    let mut trees = Vec::new();
    for i in -8..=8 {
        let at = [-60.0, i as f32 * 1.5];
        trees.push(plants.add(0, at, 0.0, 1.0).unwrap());
    }
    let mut agent = Agent {
        speed: 6.0,
        max_slope: 50.0,
        ..Default::default()
    };
    agent.go_to(ground(world, 20.0, 0.0));
    let walker = world
        .spawn((
            agent,
            Character {
                max_slope: 55.0,
                ..Default::default()
            },
            Collider::capsule(0.4, 1.8),
            Transform::from_translation(ground(world, 100.0, 0.0) + Vec3::Y),
        ))
        .id();
    run(&mut app, 12);
    let path = |app: &App| app.world().get::<AgentState>(walker).unwrap().path.clone();
    let aside = |path: &[Vec3]| path.iter().fold(0.0, |far: f32, p| far.max(p.z.abs()));
    assert!(aside(&path(&app)) > 12.0, "{:?}", path(&app));

    // It hears of a tree that is felled, and takes the gap.
    let mut plants = app.world_mut().get_mut::<TerrainPlants>(entity).unwrap();
    for tree in &trees[7..10] {
        assert!(plants.remove(*tree));
    }
    run(&mut app, 12);
    assert!(aside(&path(&app)) < 6.0, "{:?}", path(&app));
    for _ in 0..600 {
        run(&mut app, 1);
        if app.world().get::<AgentState>(walker).unwrap().status == AgentStatus::Arrived {
            return;
        }
    }
    let at = app.world().get::<Transform>(walker).unwrap().translation;
    panic!("only got to {at}: {:?}", path(&app));
}
