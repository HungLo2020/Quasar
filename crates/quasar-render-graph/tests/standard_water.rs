//! Water in the standard renderer. Needs a GPU or a software one.
#![cfg(all(feature = "standard", feature = "water"))]
use quasar_components::render::Projection;
use quasar_components::{Camera, DayTime, Mesh, Sky, Transform, Water, WaterQuality};
use quasar_math::Vec3;
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::App;
use quasar_systems::terrain::{Terrain, TerrainGenerators};
use std::time::Duration;

const SIZE: (u32, u32) = (640, 360);

fn shoot(app: &mut App, name: &str) -> Vec<u8> {
    let rgba = screenshot(app, SIZE).unwrap();
    if let Ok(folder) = std::env::var("TERRAIN_SHOTS") {
        let picture = quasar_frame::Image::new(SIZE.0, SIZE.1, rgba.clone()).unwrap();
        picture.write_png(format!("{folder}/{name}.png")).unwrap();
    }
    rgba
}

fn at(rgba: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * SIZE.0 + x) * 4) as usize;
    [0, 1, 2].map(|c| i32::from(rgba[i + c]))
}

/// A bay with a beach on one side and hills behind it.
fn bay(x: f32, z: f32) -> f32 {
    let away = (z + 40.0) * -0.08 + (x * 0.05).sin() * 1.5;
    let hills = (x * 0.021).sin() * (z * 0.017).cos() * 18.0 + 14.0;
    away.min(2.0) + hills * ((-z - 80.0) / 60.0).clamp(0.0, 1.0)
}

fn scene(water: Water, from: Vec3, to: Vec3, hour: f32) -> App {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    let mut generators = world.resource_mut::<TerrainGenerators>();
    generators.add("bay", |_: &Terrain| bay);
    generators.add("valley", |_: &Terrain| {
        |x: f32, z: f32| ((z.abs() - 4.0) * 0.5).clamp(-2.0, 6.0) - x * 0.06
    });
    let land = if water.points.is_empty() {
        "bay"
    } else {
        "valley"
    };
    world.spawn(Terrain::endless(land, 0));
    world.spawn((Sky::default(), DayTime::new(hour, 0.0)));
    world.spawn((water, Transform::default()));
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
    let post = Mesh {
        color: [0.8, 0.15, 0.1, 1.0],
        ..Mesh::default()
    };
    let mut place = Transform::from_xyz(4.0, 1.0, -22.0);
    place.scale = Vec3::new(0.5, 6.0, 0.5);
    world.spawn((post, place));
    app.startup();
    for _ in 0..20 {
        app.frame(Duration::from_millis(50));
    }
    app
}

#[test]
#[ignore = "requires a GPU"]
fn the_sea_mirrors_and_shows_the_ground() {
    let (from, to) = (Vec3::new(0.0, 3.0, 0.0), Vec3::new(8.0, 0.5, -40.0));
    let mut app = scene(Water::sea(), from, to, 15.5);
    let high = shoot(&mut app, "sea");
    app.world_mut().insert_resource(WaterQuality::Low);
    let low = shoot(&mut app, "sea-low");
    let differ = (0..SIZE.0 * SIZE.1)
        .filter(|i| {
            let (x, y) = (i % SIZE.0, i / SIZE.0);
            let (a, b) = (at(&high, x, y), at(&low, x, y));
            (0..3).any(|c| (a[c] - b[c]).abs() > 12)
        })
        .count();
    // The land in it, and what is bent, but not all of it.
    assert!((2000..150_000).contains(&differ), "{differ}");
    // Bluer than the grass.
    let near = at(&low, 320, 340);
    assert!(near[2] > near[0], "{near:?}");
}

#[test]
#[ignore = "requires a GPU"]
fn the_camera_goes_below() {
    let mut app = scene(
        Water::sea(),
        Vec3::new(0.0, -1.2, -10.0),
        Vec3::new(4.0, -0.6, -24.0),
        12.0,
    );
    let below = shoot(&mut app, "below");
    // Everything far away has the color of the water.
    let far = at(&below, 40, 200);
    assert!(far[2] > far[0] + 10, "{far:?}");
}

#[test]
#[ignore = "requires a GPU"]
fn a_river_runs_through_its_valley() {
    let points = (0..8)
        .map(|i| {
            let x = i as f32 * 12.0 - 20.0;
            [x, -0.3 - x * 0.06, 0.0, 9.0]
        })
        .collect();
    let mut app = scene(
        Water::river(points, 3.0),
        Vec3::new(-14.0, 5.0, 7.0),
        Vec3::new(10.0, -1.0, -2.0),
        10.0,
    );
    let river = shoot(&mut app, "river");
    let (water, grass) = (at(&river, 260, 250), at(&river, 40, 200));
    assert!(
        water[2] - water[1] > grass[2] - grass[1],
        "{water:?} {grass:?}"
    );
}
