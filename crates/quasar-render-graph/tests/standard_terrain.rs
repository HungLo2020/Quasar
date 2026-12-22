//! Landscapes in the standard renderer. Needs a GPU or a software one.
#![cfg(all(feature = "standard", feature = "terrain"))]
use quasar_components::render::{Light, LightKind, Projection};
use quasar_components::{Camera, Transform};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::App;
use quasar_systems::terrain::{Brush, Stroke, Terrain, TerrainLand};

const SIZE: (u32, u32) = (480, 270);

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

fn scene(terrain: Terrain, from: Vec3, to: Vec3) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    world.spawn((
        Camera {
            projection: Projection::Perspective {
                fov_y: 60.0,
                near: 0.2,
                far: 6000.0,
            },
            clear_color: [0.45, 0.6, 0.8, 1.0],
            ambient: [0.25, 0.3, 0.38],
            ..Camera::default()
        },
        Transform::from_translation(from).looking_at(to),
    ));
    world.spawn((
        Light {
            kind: LightKind::Directional,
            intensity: 1.6,
            shadow_distance: 300.0,
            ..Light::default()
        },
        Transform::default().looking_at(Vec3::new(-0.6, -0.5, -0.35)),
    ));
    let entity = world.spawn((terrain, Transform::default())).id();
    app.startup();
    (app, entity)
}

#[test]
#[ignore = "requires a GPU"]
fn hills_reach_the_horizon() {
    let (mut app, _) = scene(
        Terrain::endless("hills", 11),
        Vec3::new(0.0, 90.0, 0.0),
        Vec3::new(300.0, 60.0, -300.0),
    );
    let rgba = shoot(&mut app, "hills");
    // Sky above, ground below, all the way across.
    for x in (0..SIZE.0).step_by(16) {
        let ground = at(&rgba, x, SIZE.1 - 4);
        assert!(ground[2] < ground[1] + 25, "{ground:?} at {x}");
    }
}

#[test]
#[ignore = "requires a GPU"]
fn digging_painting_and_holes_show() {
    let (mut app, entity) = scene(
        Terrain::default(),
        Vec3::new(0.0, 14.0, 20.0),
        Vec3::new(0.0, 0.0, 0.0),
    );
    let before = shoot(&mut app, "flat");
    let mut land = app.world_mut().get_mut::<TerrainLand>(entity).unwrap();
    let brush = |x: f32, z: f32, radius: f32| Brush {
        at: [x, z],
        radius,
        soft: 0.8,
    };
    land.apply(&brush(-8.0, 0.0, 5.0), &Stroke::Raise(4.0));
    land.apply(&brush(9.0, 2.0, 2.5), &Stroke::Cut);
    let rock = Stroke::Paint {
        ground: "rock".into(),
        strength: 1.0,
    };
    land.apply(
        &Brush {
            soft: 0.1,
            ..brush(0.0, 4.0, 3.0)
        },
        &rock,
    );
    let after = shoot(&mut app, "dug");
    let differs = |x, y| {
        let (a, b) = (at(&before, x, y), at(&after, x, y));
        (0..3).map(|c| (a[c] - b[c]).abs()).sum::<i32>() > 24
    };
    assert!(differs(SIZE.0 / 2, 165), "the paint");
    assert!(differs(337, 155), "the hole");
    assert!(differs(160, 130), "the hill");
}
