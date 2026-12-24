//! Skies and weather in the standard renderer. Needs a GPU or a software one.
#![cfg(all(feature = "sky", feature = "terrain"))]
use quasar_components::render::Projection;
use quasar_components::{Atmosphere, Camera, DayTime, Mesh, Sky, Transform};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_render_standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::App;
use quasar_systems::terrain::{Terrain, TerrainLand};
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

/// How bright a part of the picture is on average.
fn bright(rgba: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> f32 {
    let mut sum = 0.0;
    let mut count = 0.0;
    for y in y {
        for x in x.clone() {
            let i = ((y * SIZE.0 + x) * 4) as usize;
            sum += rgba[i..i + 3].iter().map(|c| f32::from(*c)).sum::<f32>() / 3.0;
            count += 1.0;
        }
    }
    sum / count
}

fn scene(terrain: Terrain, to: Vec3) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    let land = world.spawn(terrain).id();
    let sky = world.spawn((Sky::default(), DayTime::new(12.0, 0.0))).id();
    app.startup();
    app.frame(Duration::from_millis(16));
    let world = app.world_mut();
    let ground = world.get::<TerrainLand>(land).unwrap().height(0.0, 0.0);
    let eye = Vec3::Y * (ground.unwrap() + 1.8);
    world.spawn((
        Camera {
            projection: Projection::Perspective {
                fov_y: 60.0,
                near: 0.1,
                far: 6000.0,
            },
            ..Camera::default()
        },
        Transform::from_translation(eye).looking_at(eye + to),
    ));
    (app, sky)
}

fn stretched(at: [f32; 3], size: [f32; 3]) -> Transform {
    let mut place = Transform::from_translation(at.into());
    place.scale = size.into();
    place
}

fn set(app: &mut App, sky: Entity, hour: f32) {
    app.world_mut().get_mut::<DayTime>(sky).unwrap().hour = hour;
}

#[test]
#[ignore = "requires a GPU"]
fn a_day_goes_by() {
    // East, where the sun rises.
    let (mut app, sky) = scene(Terrain::endless("hills", 11), Vec3::new(1.0, 0.22, 0.25));
    let mut all = Vec::new();
    for hour in [0.0, 6.6, 9.0, 12.0] {
        set(&mut app, sky, hour);
        let rgba = shoot(&mut app, &format!("day{hour}"));
        all.push((
            bright(&rgba, 0..SIZE.0, 0..60),
            bright(&rgba, 0..SIZE.0, 300..SIZE.1),
        ));
    }
    assert!(all.is_sorted_by(|a, b| a.1 < b.1), "{all:?}");
    assert!(all[..3].is_sorted_by(|a, b| a.0 < b.0), "{all:?}");
}

fn air(kind: &str) -> Atmosphere {
    let mut air = Atmosphere::default();
    match kind {
        "rain" => (air.clouds, air.gloom, air.rain) = (1.0, 0.6, 0.55),
        "storm" => {
            (air.clouds, air.gloom, air.sun, air.rain) = (1.0, 0.85, 0.03, 1.0);
            air.wind = [13.0, -5.0];
        }
        "snow" => (air.clouds, air.sun, air.snow) = (1.0, 0.2, 0.7),
        "fog" => (air.sight, air.haze) = (90.0, [0.66, 0.7, 0.73, 0.9]),
        "dust" => (air.dust, air.sight, air.haze) = (1.0, 160.0, [0.62, 0.42, 0.25, 0.95]),
        _ => {}
    }
    air
}

#[test]
#[ignore = "requires a GPU"]
fn weather_shows_and_roofs_keep_it_out() {
    let (mut app, sky) = scene(Terrain::default(), Vec3::new(0.0, 0.05, -1.0));
    let mut clear = Vec::new();
    // The same time passes before each picture, so that only the weather differs.
    for kind in ["clear", "storm", "snow", "fog", "dust"] {
        set(&mut app, sky, 12.0);
        app.world_mut().entity_mut(sky).insert(air(kind));
        for _ in 0..30 {
            app.frame(Duration::from_millis(50));
        }
        let rgba = shoot(&mut app, kind);
        if kind == "clear" {
            clear = rgba;
            continue;
        }
        let differs = clear.chunks(4).zip(rgba.chunks(4)).filter(|(a, b)| {
            let most = a.iter().zip(*b).map(|(a, b)| a.abs_diff(*b)).max();
            most > Some(8)
        });
        let differs = differs.count();
        assert!(differs > 1000, "{kind} changes {differs} pixels");
    }
    // Rain in front of a dark wall, and the same under a roof.
    let count = |app: &mut App, name: &str| {
        app.world_mut().entity_mut(sky).insert(air("rain"));
        app.frame(Duration::from_millis(50));
        shoot(app, name)
    };
    let wall = Mesh {
        color: [0.02, 0.02, 0.02, 1.0],
        ..Mesh::default()
    };
    app.world_mut()
        .spawn((wall, stretched([0.0, 0.0, -6.0], [20.0, 8.0, 0.2])));
    let outside = count(&mut app, "outside");
    let roof = Mesh::default();
    app.world_mut()
        .spawn((roof, stretched([0.0, 4.5, 0.0], [20.0, 0.2, 14.0])));
    let inside = count(&mut app, "inside");
    // How uneven the dark wall is.
    let drops = |rgba: &[u8]| {
        let mut sum = 0;
        for y in 130..200 {
            for x in 100..500 {
                let of = |x: u32| i32::from(rgba[((y * SIZE.0 + x) * 4) as usize]);
                sum += i32::from((of(x) - of(x + 1)).abs() > 6);
            }
        }
        sum
    };
    let (outside, inside) = (drops(&outside), drops(&inside));
    assert!(outside > 100 && inside == 0, "{outside} {inside}");
}
