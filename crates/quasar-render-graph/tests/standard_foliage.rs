//! Plants in the standard renderer. Needs a GPU or a software one.
#![cfg(all(feature = "standard", feature = "terrain"))]
use quasar_components::render::Projection;
use quasar_components::{Camera, DayTime, Foliage, LoosePlant, Sky, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_render_graph::standard::{FoliageDrawing, StandardRenderPlugin, screenshot};
use quasar_runtime::App;
use quasar_systems::foliage::TerrainPlants;
use quasar_systems::terrain::{Brush, Terrain, TerrainLand};

const SIZE: (u32, u32) = (640, 360);

fn shoot(app: &mut App, name: &str) -> Vec<u8> {
    let rgba = screenshot(app, SIZE).unwrap();
    if let Ok(folder) = std::env::var("TERRAIN_SHOTS") {
        let picture = quasar_frame::Image::new(SIZE.0, SIZE.1, rgba.clone()).unwrap();
        picture.write_png(format!("{folder}/{name}.png")).unwrap();
    }
    rgba
}

fn scene(terrain: Terrain, foliage: Foliage, from: Vec3, to: Vec3) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    world.spawn((
        Camera {
            projection: Projection::Perspective {
                fov_y: 60.0,
                near: 0.1,
                far: 6000.0,
            },
            ..Camera::default()
        },
        Transform::from_translation(from).looking_at(to),
    ));
    world.spawn((
        Sky::default(),
        DayTime {
            hour: 10.0,
            ..DayTime::default()
        },
    ));
    let entity = world.spawn((terrain, foliage, Transform::default())).id();
    app.startup();
    (app, entity)
}

/// How many pixels of a part differ.
fn differ(a: &[u8], b: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> usize {
    let mut out = 0;
    for y in y {
        for x in x.clone() {
            let i = ((y * SIZE.0 + x) * 4) as usize;
            let away: i32 = (i..i + 3)
                .map(|i| (i32::from(a[i]) - i32::from(b[i])).abs())
                .sum();
            out += usize::from(away > 24);
        }
    }
    out
}

fn brush(x: f32, z: f32, radius: f32) -> Brush {
    Brush {
        at: [x, z],
        radius,
        soft: 0.0,
    }
}

#[test]
#[ignore = "requires a GPU"]
fn every_shape_can_be_seen_and_felled() {
    let bare = |names: &[&str]| Foliage {
        amounts: names.iter().map(|n| ((*n).into(), 0.0)).collect(),
        ..Foliage::default()
    };
    let foliage = bare(&["flower", "bush", "tree", "pine", "stone"]);
    let (from, to) = (Vec3::new(0.0, 3.4, 13.0), Vec3::new(0.0, 2.9, 0.0));
    let (mut app, entity) = scene(Terrain::default(), foliage, from, to);
    let before = shoot(&mut app, "grass");
    let world = app.world_mut();
    let mut plants = world.get_mut::<TerrainPlants>(entity).unwrap();
    let find = |plants: &TerrainPlants, name| plants.kinds().find(name).unwrap();
    let mut ids = Vec::new();
    for (name, x, z) in [
        ("pine", -7.0, 0.0),
        ("tree", 6.0, 0.0),
        ("bush", -2.0, 2.0),
        ("stone", 1.6, 4.0),
        ("flower", -0.6, 10.5),
        ("flower", 0.2, 10.8),
    ] {
        let kind = find(&plants, name);
        ids.push(plants.add(kind, [x, z], 0.4, 1.0).unwrap());
    }
    let after = shoot(&mut app, "shapes");
    assert!(differ(&before, &after, 60..240, 0..200) > 3000, "the pine");
    assert!(differ(&before, &after, 400..600, 0..200) > 5000, "the tree");

    // A felled one lies on its side as a thing of its own.
    let world = app.world_mut();
    let mut plants = world.get_mut::<TerrainPlants>(entity).unwrap();
    assert!(plants.remove(ids[1]));
    world.spawn((
        LoosePlant {
            kind: "tree".into(),
            ..LoosePlant::default()
        },
        Transform::from_xyz(6.0, 0.3, 0.0).with_rotation(Quat::from_rotation_z(-1.5)),
    ));
    let lies = shoot(&mut app, "felled");
    assert!(differ(&after, &lies, 400..600, 0..150) > 4000);
}

#[test]
#[ignore = "requires a GPU"]
fn a_forest_grows_with_one_number() {
    let terrain = Terrain::endless("hills", 11);
    let (from, to) = (Vec3::new(0.0, 90.0, 0.0), Vec3::new(300.0, 40.0, -300.0));
    let (mut app, entity) = scene(terrain, Foliage::default(), from, to);
    let world = app.world_mut();
    let land = world.get::<TerrainLand>(entity);
    assert!(land.is_none());
    let full = shoot(&mut app, "forest");
    let stats = app.world().resource::<FoliageDrawing>().stats();
    println!("{stats:?}");
    assert!(stats.plants > 2000);
    let set = |app: &mut App, amount: f32| {
        let mut foliage = app.world_mut().get_mut::<Foliage>(entity).unwrap();
        for kind in ["grass", "flower", "bush", "tree", "pine", "stone"] {
            foliage.amounts.insert(kind.into(), amount);
        }
    };
    set(&mut app, 0.4);
    let half = shoot(&mut app, "forest_some");
    set(&mut app, 0.0);
    let none = shoot(&mut app, "forest_none");
    let all = |a: &[u8], b: &[u8]| differ(a, b, 0..SIZE.0, 0..SIZE.1);
    let (more, less) = (all(&none, &full), all(&none, &half));
    assert!(more > less * 3 / 2 && less > 500, "{more} {less}");
}

#[test]
#[ignore = "requires a GPU"]
fn a_meadow_from_the_ground() {
    let terrain = Terrain::endless("hills", 11);
    let (mut app, entity) = scene(terrain, Foliage::default(), Vec3::Y, Vec3::X);
    shoot(&mut app, "meadow");
    let land = app.world().get::<TerrainLand>(entity).unwrap();
    let foot = land.height(60.0, 40.0).unwrap();
    let place =
        Transform::from_xyz(60.0, foot + 1.7, 40.0).looking_at(Vec3::new(90.0, foot + 1.5, 10.0));
    let world = app.world_mut();
    let mut cameras = world.query_filtered::<&mut Transform, With<Camera>>();
    *cameras.single_mut(world).unwrap() = place;
    let before = shoot(&mut app, "meadow");
    let mut query = app
        .world_mut()
        .query::<(&TerrainLand, &mut TerrainPlants)>();
    let (land, mut plants) = query.single_mut(app.world_mut()).unwrap();
    assert!(plants.clear(land, &brush(63.0, 37.0, 3.0), None) > 20);
    let after = shoot(&mut app, "mown");
    assert!(differ(&before, &after, 0..SIZE.0, 200..SIZE.1) > 5000);
}
