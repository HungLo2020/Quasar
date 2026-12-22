//! Light and darkness in 2D scenes.
#![cfg(all(feature = "standard", feature = "lights-2d"))]
use quasar_components::render::{Camera, Sprite};
use quasar_components::{
    AssetRoot, BlocksLight, Level, Light2d, LightWalls, Lighting2d, ParticleEffect, Particles,
    TileMap, Transform,
};
use quasar_frame::Image;
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use quasar_systems::tilemap::TileGrid;
use std::path::Path;
use std::time::Duration;

const SIZE: (u32, u32) = (200, 100);

/// A map of 20 by 10 tiles: open sky in the first three rows, and rock below
/// with a cave from 4 to 15 along X and 5 to 8 along Y. Tile 1 is rock, tile 2
/// the wall at the back of the cave, and tile 3 lava, all of them white.
fn write_map(folder: &Path, lava: bool) {
    Image::new(24, 8, vec![255; 24 * 8 * 4])
        .unwrap()
        .write_png(folder.join("t.png"))
        .unwrap();
    let cells =
        |f: &dyn Fn(i32, i32) -> u32| -> Vec<u32> { (0..200).map(|i| f(i % 20, i / 20)).collect() };
    let cave = |x: i32, y: i32| (4..16).contains(&x) && (5..9).contains(&y);
    let back = cells(&|_, y| if y >= 3 { 2 } else { 0 });
    let front = cells(&|x, y| match (cave(x, y), y) {
        (true, 8) if lava && x == 14 => 3,
        (true, _) | (_, 0..3) => 0,
        _ => 1,
    });
    let layer = |id: u32, name: &str, cells: Vec<u32>| {
        serde_json::json!({"id": id, "name": name, "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": 20, "height": 10, "cells": cells}]}})
    };
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "width": 20, "height": 10,
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 24, "image_height": 8,
            "tile_width": 8, "tile_height": 8, "columns": 3, "tile_count": 3,
            "tiles": {
                "0": {"properties": [{"name": "solid", "type": "bool", "value": true}]},
                "2": {"properties": [{"name": "light", "type": "color", "value": "#ff0000"}]}
            }
        }],
        "layers": [layer(1, "back", back), layer(2, "front", front)]
    });
    std::fs::write(folder.join("cave.tilemap.json"), map.to_string()).unwrap();
}

/// Ten pixels to a unit; the map's top left is at 0, 0.
fn app(folder: &Path, lighting: Option<Lighting2d>) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder))
        .add_plugins(StandardRenderPlugin::default());
    let camera = Camera {
        clear_color: [1.0; 4],
        ..Camera::orthographic(10.0)
    };
    app.world_mut()
        .spawn((camera, Transform::from_xyz(10.0, -5.0, 100.0)));
    app.world_mut()
        .spawn((TileMap::new("cave.tilemap.json"), Transform::IDENTITY));
    if let Some(lighting) = lighting {
        app.world_mut().spawn(lighting);
    }
    app
}

fn dark() -> Lighting2d {
    Lighting2d {
        ambient: [0.0; 3],
        daylight: [1.0; 3],
        reach: 6.0,
        ..Default::default()
    }
}

fn shot(app: &mut App, name: &str) -> Vec<u8> {
    let rgba = screenshot(app, SIZE).unwrap();
    if let Ok(folder) = std::env::var("QUASAR_SHOTS") {
        Image::new(SIZE.0, SIZE.1, rgba.clone())
            .unwrap()
            .write_png(Path::new(&folder).join(name))
            .unwrap();
    }
    rgba
}

/// The color at a place in the world.
fn at(rgba: &[u8], x: f32, y: f32) -> [u8; 3] {
    let i = ((-y * 10.0) as usize * SIZE.0 as usize + (x * 10.0) as usize) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn torch(walls: LightWalls) -> Light2d {
    Light2d {
        color: [1.0; 3],
        range: 6.0,
        walls,
        softness: 0.0,
        ..Default::default()
    }
}

#[test]
#[ignore = "needs a GPU"]
fn without_lighting_a_scene_is_as_it_was() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path(), true);
    let mut app = app(folder.path(), None);
    app.world_mut().spawn((
        torch(LightWalls::Through),
        Transform::from_xyz(8.0, -7.0, 0.0),
    ));
    assert!(shot(&mut app, "none.png").iter().all(|v| *v == 255));
}

#[test]
#[ignore = "needs a GPU"]
fn light_in_another_level_is_not_seen() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path(), true);
    let mut app = app(folder.path(), Some(dark()));
    let before = shot(&mut app, "one level.png");
    let there = app.world_mut().spawn(Level::new("there")).id();
    let place = Transform::from_xyz(8.0, -7.0, 0.0);
    let torch = torch(LightWalls::Through);
    app.world_mut().spawn((torch, place, ChildOf(there)));
    let noon = Lighting2d {
        ambient: [1.0; 3],
        ..dark()
    };
    app.world_mut().spawn((noon, place, ChildOf(there)));
    assert!(shot(&mut app, "two levels.png") == before);
}

#[test]
#[ignore = "needs a GPU"]
fn caves_are_dark_and_a_torch_lights_them() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path(), true);
    let mut app = app(folder.path(), Some(dark()));
    let rgba = shot(&mut app, "dark.png");
    assert_eq!(at(&rgba, 10.0, -1.0), [255; 3], "the sky");
    assert!(at(&rgba, 10.0, -3.1)[0] > 100, "the ground's top");
    assert!(at(&rgba, 8.0, -7.0)[0] < 45, "the cave");
    let lava = at(&rgba, 14.5, -8.5);
    assert!(lava[0] > 220 && lava[1] < 45, "{lava:?}");
    assert!(at(&rgba, 13.3, -7.5)[0] > 60, "beside the lava");

    app.world_mut().spawn((
        torch(LightWalls::Around),
        Transform::from_xyz(7.0, -7.0, 0.0),
    ));
    let rgba = shot(&mut app, "torch.png");
    assert!(at(&rgba, 7.0, -7.0)[1] > 230);
    let (near, far) = (at(&rgba, 8.5, -7.0)[1], at(&rgba, 11.0, -7.0)[1]);
    assert!(near > far && far > 40, "{near} {far}");
    let wall = at(&rgba, 7.0, -4.5)[1];
    assert!(wall > 0 && wall < near / 2 + 60, "{wall}");
    assert!(at(&rgba, 13.5, -5.5)[1] < 45, "out of reach");

    // A shaft lets the sky in, in the next picture.
    let mut maps = app.world_mut().query::<&mut TileGrid>();
    let mut grid = maps.single_mut(app.world_mut()).unwrap();
    for y in 3..9 {
        for layer in 0..2 {
            grid.set_tile(layer, 12, y, 0).unwrap();
        }
    }
    let rgba = shot(&mut app, "shaft.png");
    assert_eq!(at(&rgba, 12.5, -7.5), [255; 3]);
}

#[test]
#[ignore = "needs a GPU"]
fn sharp_shadows_fall_behind_walls_and_boxes() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path(), false);
    let mut app = app(folder.path(), Some(dark()));
    app.world_mut().spawn((
        torch(LightWalls::Shadows),
        Transform::from_xyz(7.0, -7.0, 0.0),
    ));
    app.world_mut().spawn((
        Sprite {
            size: [0.5, 1.0],
            ..Default::default()
        },
        BlocksLight::default(),
        Transform::from_xyz(9.0, -7.0, 0.0),
    ));
    let rgba = shot(&mut app, "shadows.png");
    assert!(at(&rgba, 8.0, -7.0)[0] > 200);
    assert!(at(&rgba, 11.0, -7.0)[0] < 45, "behind the box");
    assert!(at(&rgba, 9.0, -5.5)[0] > 100, "over the box");
    assert!(at(&rgba, 7.0, -4.7)[0] > 100, "the wall's face");
    assert!(at(&rgba, 7.0, -4.3)[0] < 45, "inside the wall");
    // Only half of it, with a beam.
    let mut lights = app.world_mut().query::<&mut Light2d>();
    lights.single_mut(app.world_mut()).unwrap().angle = 90.0;
    let rgba = shot(&mut app, "beam.png");
    assert!(at(&rgba, 8.2, -7.0)[0] > 200);
    assert!(at(&rgba, 5.5, -7.0)[0] < 45);
}

#[test]
#[ignore = "needs a GPU"]
fn glowing_things_are_seen_in_the_dark_and_light_can_have_steps() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path(), false);
    let lighting = Lighting2d {
        pixel: 0.5,
        levels: 4,
        ..dark()
    };
    let mut app = app(folder.path(), Some(lighting));
    app.world_mut().spawn((
        Sprite {
            size: [1.0, 1.0],
            tint: [0.0, 1.0, 0.0, 1.0],
            glow: 1.0,
            layer: 5,
            ..Default::default()
        },
        Transform::from_xyz(14.0, -7.0, 0.0),
    ));
    let spark = ParticleEffect {
        rate: 0.0,
        burst: 1,
        duration: 1.0,
        life: [9.0; 2],
        speed: [0.0; 2],
        size: [1.0; 2],
        glow: true,
        flat: true,
        colors: vec![[1.0; 4]],
        layer: 5,
        ..Default::default()
    };
    app.world_mut()
        .spawn((Particles::from(spark), Transform::from_xyz(5.0, -8.0, 0.0)));
    app.world_mut().spawn((
        torch(LightWalls::Around),
        Transform::from_xyz(9.0, -7.0, 0.0),
    ));
    app.frame(Duration::from_millis(100));
    let rgba = shot(&mut app, "steps.png");
    assert_eq!(at(&rgba, 14.0, -7.0), [0, 255, 0]);
    assert!(at(&rgba, 5.0, -8.0)[0] > 240);
    // Everything in one square is as bright, and there are few steps.
    assert_eq!(at(&rgba, 10.05, -7.05), at(&rgba, 10.45, -7.45));
    let mut steps: Vec<u8> = (40..160)
        .map(|x| at(&rgba, x as f32 / 10.0, -6.0)[0])
        .collect();
    steps.sort_unstable();
    steps.dedup();
    assert!(steps.len() <= 5, "{steps:?}");
}
