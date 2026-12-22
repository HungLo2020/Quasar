//! Liquid in tile maps, as it is drawn.
#![cfg(all(feature = "standard", feature = "liquid"))]
use quasar_components::render::Camera;
use quasar_components::{AssetRoot, Lighting2d, TileMap, Transform};
use quasar_frame::Image;
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use quasar_systems::tilemap::{Liquid, TileGrid};
use std::path::Path;

const SIZE: (u32, u32) = (160, 80);

/// 16 by 8 tiles with water on the left, lava on the right and a wall
/// between them.
fn write_map(folder: &Path) {
    Image::new(24, 8, vec![255; 24 * 8 * 4])
        .unwrap()
        .write_png(folder.join("t.png"))
        .unwrap();
    let cells: Vec<u32> = (0..128)
        .map(|i| match (i % 16, i / 16) {
            (0 | 7 | 8 | 15, _) | (_, 7) => 1,
            (0..7, 4..) => 2,
            (9..15, 5..) => 3,
            _ => 0,
        })
        .collect();
    let liquid = |name: &str| serde_json::json!({"properties": [{"name": "liquid", "type": "string", "value": name}]});
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "width": 16, "height": 8,
        "properties": [{"name": "liquids", "type": "file", "value": "liquids.json"}],
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 24, "image_height": 8,
            "tile_width": 8, "tile_height": 8, "columns": 3, "tile_count": 3,
            "tiles": {
                "0": {"properties": [{"name": "solid", "type": "bool", "value": true}]},
                "1": liquid("water"), "2": liquid("lava")
            }
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": 16, "height": 8, "cells": cells}]}}]
    });
    std::fs::write(folder.join("m.tilemap.json"), map.to_string()).unwrap();
    let liquids = r##"{"kinds": {
        "water": {"color": "#0000ff80", "surface": "#ffffff"},
        "lava": {"color": "#ff0000", "light": "#ff8000"}
    }}"##;
    std::fs::write(folder.join("liquids.json"), liquids).unwrap();
}

fn app(folder: &Path) -> (App, Entity) {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder))
        .add_plugins(StandardRenderPlugin::default());
    let camera = Camera {
        clear_color: [0.0, 1.0, 0.0, 1.0],
        ..Camera::orthographic(8.0)
    };
    let world = app.world_mut();
    world.spawn((camera, Transform::from_xyz(8.0, -4.0, 100.0)));
    let map = (TileMap::new("m.tilemap.json"), Transform::IDENTITY);
    let map = world.spawn(map).id();
    (app, map)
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

fn at(rgba: &[u8], x: f32, y: f32) -> [u8; 3] {
    let i = ((-y * 10.0) as usize * SIZE.0 as usize + (x * 10.0) as usize) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

#[test]
#[ignore = "needs a GPU"]
fn liquids_have_their_color_and_level() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path());
    let (mut app, map) = app(folder.path());
    let rgba = shot(&mut app, "full.png");
    assert_eq!(at(&rgba, 3.5, -3.5), [0, 255, 0], "the air above");
    let water = at(&rgba, 3.5, -5.5);
    assert!(
        water[0] < 5 && water[1] > 100 && water[2] > 100,
        "{water:?} is half blue"
    );
    assert_eq!(at(&rgba, 3.5, -4.05), [255; 3], "the line on top");
    assert_eq!(at(&rgba, 11.5, -5.05), [255, 0, 0], "lava has no line");

    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    for x in 9..15 {
        grid.set_liquid(x, 5, Liquid::new(1, 500)).unwrap();
    }
    let rgba = shot(&mut app, "half.png");
    assert_eq!(at(&rgba, 11.5, -5.3), [0, 255, 0], "it is only half full");
    assert_eq!(at(&rgba, 11.5, -5.7), [255, 0, 0]);
}

#[test]
#[ignore = "needs a GPU"]
fn lava_lights_the_dark() {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path());
    let (mut app, _) = app(folder.path());
    app.world_mut().spawn(Lighting2d {
        ambient: [0.0; 3],
        daylight: [0.0; 3],
        ..Default::default()
    });
    let rgba = shot(&mut app, "lava.png");
    assert!(at(&rgba, 11.5, -6.0)[0] > 200);
    assert!(at(&rgba, 11.5, -4.0)[1] > 30, "the air above it");
    assert!(at(&rgba, 1.5, -2.0)[1] < 10, "far away");
}
