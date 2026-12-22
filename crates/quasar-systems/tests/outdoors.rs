//! Landscapes, water, skies and values with levels, saved games and an
//! origin that moves.
use quasar_components::physics::{Body, Collider};
use quasar_components::{
    Camera, ComponentsPlugin, Floats, Foliage, InLevel, InLiquid, Level, MovingOrigin, Origins,
    Transform, Water, Weather, Wind, WorldValues,
};
use quasar_ecs::system::SystemState;
use quasar_math::{DVec3, Vec3};
use quasar_runtime::prelude::*;
use quasar_scene::Scene;
use quasar_systems::foliage::TerrainPlants;
use quasar_systems::physics::{Physics, PhysicsPlugin};
use quasar_systems::saves::{Saves, SavesPlugin, load_now, save_now};
use quasar_systems::scenes::{Scenes, ScenesPlugin, open_now};
use quasar_systems::sky::{SkyNow, SkyPlugin};
use quasar_systems::terrain::*;
use quasar_systems::values::{ValuesAt, ValuesPlugin};
use quasar_systems::water::Waters;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin::default(), PhysicsPlugin::three_d()))
        .add_plugins((SkyPlugin, ValuesPlugin));
    app
}

fn run(app: &mut App, ticks: u32) {
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
}

fn at(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

#[test]
fn every_level_has_a_land_a_sea_a_sky_and_values_of_its_own() {
    let mut app = app();
    let world = app.world_mut();
    let moon = world.spawn((Level::new("moon"), Transform::IDENTITY)).id();
    let values = |heat: f64| {
        let mut values = WorldValues::default();
        values.set("heat", heat);
        values
    };
    let weather = |from: f32| Weather {
        wind_from: from,
        ..Weather::new("storm")
    };
    // Land at 0 and a sea at 5 here; land at 20 and no sea there.
    world.spawn((Terrain::default(), Transform::IDENTITY));
    world.spawn((Water::sea(), Transform::from_xyz(0.0, 5.0, 0.0)));
    world.spawn((weather(0.0), values(10.0)));
    let up = Transform::from_xyz(0.0, 20.0, 0.0);
    world.spawn((Terrain::default(), up, ChildOf(moon)));
    world.spawn((weather(90.0), values(-100.0), ChildOf(moon)));
    let crate_ = || {
        (
            Body::default(),
            Collider::cuboid(1.0, 1.0, 1.0),
            Floats::default(),
            Transform::from_xyz(0.0, 24.0, 0.0),
        )
    };
    let here = world.spawn(crate_()).id();
    let there = world.spawn((crate_(), ChildOf(moon))).id();
    let camera = world.spawn((Camera::default(), Transform::IDENTITY)).id();
    app.startup();
    run(&mut app, 100);
    assert!(at(&app, here).y < 6.0, "{}", at(&app, here));
    assert!(
        (at(&app, there).y - 20.5).abs() < 0.05,
        "{}",
        at(&app, there)
    );
    let depth = |e| app.world().get::<InLiquid>(e).unwrap().depth;
    assert!(depth(here) > 0.1 && depth(there) == 0.0);

    let moon = InLevel::new(moon);
    let physics = app.world().resource::<Physics>();
    let down = |p: &Physics| {
        let hit = p.cast_ray(Vec3::new(30.0, 90.0, 0.0), Vec3::NEG_Y, 200.0);
        hit.unwrap().point.y
    };
    assert!(down(physics).abs() < 0.01);
    assert!((down(physics.level(moon).unwrap()) - 20.0).abs() < 0.01);
    let wind = app.world().resource::<Wind>().clone();
    assert!(wind.level(InLevel::MAIN)[1] > 5.0 && wind.level(moon)[0] < -5.0);
    assert_eq!(wind.level(InLevel::new(camera)), [0.0; 2]);

    let mut state: SystemState<(ValuesAt, Waters)> = SystemState::new(app.world_mut());
    let (values, waters) = state.get(app.world()).unwrap();
    assert_eq!(values.everywhere("heat"), 10.0);
    assert_eq!(values.level(moon).at("heat", Vec3::ZERO), -100.0);
    assert!(waters.depth(Vec3::ZERO) > 4.0);
    assert_eq!(waters.level(moon).depth(Vec3::ZERO), 0.0);

    // The sky and the land that are seen are those where the camera is.
    let seen = |app: &mut App| {
        let mut all = app.world_mut().query::<(&InLevel, &TerrainView)>();
        let world = app.world();
        let mut all: Vec<InLevel> = all.iter(world).map(|(l, _)| *l).collect();
        all.sort();
        (all, world.resource::<SkyNow>().wind)
    };
    assert_eq!(
        seen(&mut app),
        (vec![InLevel::MAIN], wind.level(InLevel::MAIN))
    );
    app.world_mut()
        .entity_mut(camera)
        .insert(ChildOf(moon.entity().unwrap()));
    run(&mut app, 2);
    assert_eq!(
        seen(&mut app),
        (vec![InLevel::MAIN, moon], wind.level(moon))
    );
}

#[test]
fn land_and_waves_stay_where_they_are_when_the_origin_moves() {
    let mut app = app();
    let world = app.world_mut();
    let hills = Terrain {
        generator: "hills".into(),
        size: [0.0; 2],
        ..Terrain::default()
    };
    world.spawn((hills, Foliage::default(), Transform::IDENTITY));
    let sea = Water {
        waves: 1.0,
        ..Water::sea()
    };
    world.spawn((sea, Transform::from_xyz(0.0, 300.0, 0.0)));
    let far = DVec3::new(2500.0, 400.0, 40.0);
    let ball = world
        .spawn((
            Body::default(),
            Collider::sphere(0.5),
            Transform::from_translation(far.as_vec3()),
        ))
        .id();
    let eye = world.spawn(Transform::from_translation(far.as_vec3())).id();
    app.startup();
    run(&mut app, 200);
    let place = |app: &App, e| {
        let origins = app.world().resource::<Origins>();
        origins.to_world(InLevel::MAIN, at(app, e))
    };
    let look = |app: &mut App| {
        let up = far.as_vec3();
        let origins = app.world().resource::<Origins>().clone();
        let local = origins.to_local(InLevel::MAIN, up.as_dvec3());
        let hit = app.world().resource::<Physics>().cast_ray_down(local);
        let mut state: SystemState<Waters> = SystemState::new(app.world_mut());
        let waters = state.get(app.world()).unwrap();
        let wave = waters.surface(local.x, local.z).unwrap().0;
        (origins.to_world(InLevel::MAIN, hit).y, wave)
    };
    let (before, ground) = (place(&app, ball), look(&mut app).0);
    app.world_mut()
        .entity_mut(eye)
        .insert(MovingOrigin::default());
    run(&mut app, 1);
    let origin = app
        .world()
        .resource::<Origins>()
        .to_world(InLevel::MAIN, Vec3::ZERO);
    assert!(origin.x > 2000.0, "{origin}");
    let (_, wave) = look(&mut app);
    run(&mut app, 1);
    let (after, now) = (place(&app, ball), look(&mut app));
    assert!(
        before.distance(after) < 2.0 && after.y > -50.0,
        "{before} {after}"
    );
    assert!((ground - now.0).abs() < 0.1, "{ground} {}", now.0);
    // It rolls on over the same ground, and the waves went on for a tick.
    assert!((wave - now.1).abs() < 0.3, "{wave} {}", now.1);
}

/// Straight down.
trait Down {
    fn cast_ray_down(&self, from: Vec3) -> Vec3;
}

impl Down for Physics {
    fn cast_ray_down(&self, from: Vec3) -> Vec3 {
        self.cast_ray(from, Vec3::NEG_Y, 900.0).unwrap().point
    }
}

fn game(folder: &Path) -> App {
    let mut app = app();
    app.add_plugins((ScenesPlugin::default(), SavesPlugin::new(folder)));
    let scene = Scene::builder("planet")
        .node("land", |n| {
            n.component("Transform", json!({}))
                .component("Terrain", json!({"size": [0, 0]}))
                .component("Foliage", json!({}))
        })
        .node("air", |n| {
            n.component("DayTime", json!({"hour": 6.0, "day_length": 240.0}))
                .component("Weather", json!({}))
                .component("WorldValues", json!({}))
                .component("Persistent", json!(null))
        })
        .build();
    app.world_mut()
        .resource_mut::<Scenes>()
        .define("planet", scene);
    app
}

#[test]
fn what_was_dug_and_felled_is_in_the_saved_game() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    app.startup();
    app.world_mut()
        .resource_mut::<Saves>()
        .start("one", "Planet");
    open_now(app.world_mut(), "planet").unwrap();
    run(&mut app, 2);
    let mut lands = app
        .world_mut()
        .query::<(&mut TerrainLand, &mut TerrainPlants)>();
    let dig = |x: f32| Brush {
        at: [x, 0.0],
        radius: 6.0,
        ..Brush::default()
    };
    let (mut land, mut plants) = lands.single_mut(app.world_mut()).unwrap();
    land.apply(&dig(0.0), &Stroke::Raise(-3.0));
    land.apply(&dig(5000.0), &Stroke::Raise(-3.0));
    let tree = plants.near(&land, Vec3::ZERO, 60.0, plants.kinds().find("tree"));
    let tree = tree[0];
    plants.remove(tree.id);
    let mut values = app.world_mut().query::<&mut WorldValues>();
    values
        .single_mut(app.world_mut())
        .unwrap()
        .set("life", 0.25);
    run(&mut app, 2);
    save_now(app.world_mut()).unwrap();

    // What did not change is the same file in the next save.
    let (mut land, _) = lands.single_mut(app.world_mut()).unwrap();
    land.apply(&dig(5000.0), &Stroke::Raise(-1.0));
    run(&mut app, 1);
    save_now(app.world_mut()).unwrap();
    let mut hour = 0.0;
    for time in app
        .world_mut()
        .query::<&quasar_components::DayTime>()
        .iter(app.world())
    {
        hour = time.hour;
    }

    for again in 0..2u8 {
        let mut app = game(folder.path());
        app.startup();
        load_now(app.world_mut(), "one").unwrap();
        run(&mut app, 1);
        let mut lands = app
            .world_mut()
            .query::<(&TerrainLand, &TerrainPlants, &Terrain)>();
        let (land, plants, _) = lands.single(app.world()).unwrap();
        let height = |x| land.height(x, 0.0).unwrap();
        assert_eq!((height(0.0), height(5000.0)), (-3.0, -4.0), "{again}");
        assert!(plants.get(land, tree.id).is_none());
        let mut air = app
            .world_mut()
            .query::<(&quasar_components::DayTime, &WorldValues)>();
        let (time, values) = air.single(app.world()).unwrap();
        assert!((time.hour - hour).abs() < 0.1 && time.hour > 6.0);
        assert_eq!(values.get("life"), 0.25);
        // Saved again right after loading, it is all still there.
        save_now(app.world_mut()).unwrap();
    }
}
