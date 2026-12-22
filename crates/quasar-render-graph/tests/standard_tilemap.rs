//! The standard renderer draws tile maps with no game code.
#![cfg(all(feature = "standard", feature = "tilemap"))]
use quasar_components::render::{Camera, Sprite};
use quasar_components::{AssetRoot, TileMap, Transform};
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use quasar_systems::tilemap::TileGrid;
use std::path::Path;
use std::time::Duration;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];

/// Four 4x4 tiles: red, green, blue, and white with a black left half.
fn write(folder: &Path) {
    let mut rgba = Vec::new();
    for _ in 0..4 {
        for x in 0..16 {
            rgba.extend(match (x / 4, x % 4) {
                (0, _) => RED,
                (1, _) => GREEN,
                (2, _) => BLUE,
                (_, 0 | 1) => [0, 0, 0, 255],
                _ => WHITE,
            });
        }
    }
    std::fs::create_dir_all(folder.join("maps")).unwrap();
    quasar_frame::Image::new(16, 4, rgba)
        .unwrap()
        .write_png(folder.join("maps/tiles.png"))
        .unwrap();
    // Two rows of four: red, green, blue, white; then white turned around,
    // none, an animated tile (red, then green), and a red one that the
    // front layer covers with green.
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 4, "tile_height": 4, "width": 4, "height": 2,
        "tilesets": [
            {
                "first_gid": 1, "name": "t", "image": "tiles.png", "image_width": 16, "image_height": 4,
                "tile_width": 4, "tile_height": 4, "columns": 4, "tile_count": 4
            },
            {
                "first_gid": 5, "name": "moving", "image": "tiles.png", "image_width": 16, "image_height": 4,
                "tile_width": 4, "tile_height": 4, "columns": 4, "tile_count": 4,
                "tiles": {"0": {"animation": [
                    {"tile_id": 0, "duration_ms": 100}, {"tile_id": 1, "duration_ms": 100}]}}
            }
        ],
        "layers": [
            {"id": 1, "name": "back", "content": {"kind": "tiles", "chunks":
                [{"x": 0, "y": 0, "width": 4, "height": 2,
                  "cells": [1, 2, 3, 4, 4u32 | 0x8000_0000, 0, 5, 1]}]}},
            {"id": 2, "name": "front", "content": {"kind": "tiles", "chunks":
                [{"x": 3, "y": 1, "width": 1, "height": 1, "cells": [2]}]}}
        ]
    });
    std::fs::write(folder.join("maps/level.tilemap.json"), map.to_string()).unwrap();
}

/// The map fills the picture: 20 pixels to a tile.
fn app(folder: &Path) -> (App, Entity) {
    write(folder);
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder));
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    w.spawn((
        Transform::from_xyz(4.0, -2.0, 5.0),
        Camera::orthographic(4.0),
    ));
    let map = w
        .spawn((
            TileMap {
                tile_size: 2.0,
                ..TileMap::new("maps/level.tilemap.json")
            },
            Transform::IDENTITY,
        ))
        .id();
    (app, map)
}

struct Shot(Vec<u8>);
impl Shot {
    fn of(app: &mut App) -> Self {
        Self(screenshot(app, (80, 40)).unwrap())
    }
    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        self.0[(y * 80 + x) * 4..][..4].try_into().unwrap()
    }
}

#[test]
#[ignore = "needs a GPU"]
fn tiles_are_drawn_in_place_turned_sharp_and_in_layers() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, map) = app(dir.path());
    let shot = Shot::of(&mut app);
    let clear = shot.at(30, 30);
    for (x, want) in [(10, RED), (30, GREEN), (50, BLUE)] {
        assert_eq!(shot.at(x, 10), want, "tile at {x}");
    }
    // Sharp up to the edges, in the picture and between tiles.
    assert_eq!((shot.at(19, 0), shot.at(20, 19)), (RED, GREEN));
    assert_eq!((shot.at(69, 10), shot.at(70, 10)), ([0, 0, 0, 255], WHITE));
    // Turned around.
    assert_eq!((shot.at(9, 30), shot.at(10, 30)), (WHITE, [0, 0, 0, 255]));
    // None is see-through, and the front layer wins.
    assert!(![RED, GREEN, BLUE, WHITE].contains(&clear));
    assert_eq!(shot.at(70, 30), GREEN);

    // A sprite on the back layer is behind the front one.
    let sprite = |layer| {
        (
            Sprite {
                size: [2.0, 2.0],
                tint: [0.0, 0.0, 1.0, 1.0],
                layer,
                ..Sprite::default()
            },
            Transform::from_xyz(7.0, -3.0, 0.1),
        )
    };
    let e = app.world_mut().spawn(sprite(0)).id();
    assert_eq!(Shot::of(&mut app).at(70, 30), GREEN);
    app.world_mut().entity_mut(e).insert(sprite(2));
    assert_eq!(Shot::of(&mut app).at(70, 30), BLUE);
    app.world_mut().entity_mut(e).despawn();

    // Changing a tile changes the picture.
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    grid.set_tile(0, 0, 0, 3).unwrap();
    grid.set_tile(1, 3, 1, 0).unwrap();
    let shot = Shot::of(&mut app);
    assert_eq!((shot.at(10, 10), shot.at(70, 30)), (BLUE, RED));
}

#[test]
#[ignore = "needs a GPU"]
fn animated_tiles_move_on() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = app(dir.path());
    app.startup();
    assert_eq!(Shot::of(&mut app).at(50, 30), RED);
    app.frame(Duration::from_millis(120));
    assert_eq!(Shot::of(&mut app).at(50, 30), GREEN);
    app.frame(Duration::from_millis(100));
    assert_eq!(Shot::of(&mut app).at(50, 30), RED);
}
