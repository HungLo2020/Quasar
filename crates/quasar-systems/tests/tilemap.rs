//! Tile maps in a running game: loaded, solid, and changed while playing.
#![cfg(all(feature = "tilemap", feature = "physics-2d", feature = "physics-3d"))]
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::physics::*;
use quasar_systems::tilemap::{TileGrid, TileMap, TileMapFiles};
use std::path::Path;
use std::time::Duration;

/// 40 by 8 tiles: a floor in the bottom row across two chunks, and a wall
/// at the right end. Tile 1 is grass (not solid), tile 2 is stone (solid).
fn write_map(folder: &Path, floor: u32) {
    let mut cells = vec![0u32; 40 * 8];
    for (i, cell) in cells.iter_mut().enumerate() {
        let (x, y) = (i % 40, i / 40);
        *cell = match (x, y) {
            (_, 7) => floor,
            (39, _) => 2,
            (_, 6) => 1,
            _ => 0,
        };
    }
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 16, "tile_height": 16, "width": 40, "height": 8,
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 32, "image_height": 16,
            "tile_width": 16, "tile_height": 16, "columns": 2, "tile_count": 2,
            "tiles": {"1": {"properties": [{"name": "solid", "type": "bool", "value": true}]}}
        }],
        "layers": [{
            "id": 1, "name": "ground",
            "content": {"kind": "tiles", "chunks":
                [{"x": 0, "y": 0, "width": 40, "height": 8, "cells": cells}]}
        }]
    });
    std::fs::write(folder.join("level.tilemap.json"), map.to_string()).unwrap();
}

fn app(plugin: PhysicsPlugin, root: &Path) -> (App, Entity) {
    let mut app = App::new();
    app.insert_resource(AssetRoot(root.into()));
    app.add_plugins((ComponentsPlugin::default(), plugin));
    let map = app
        .world_mut()
        .spawn((
            TileMap::new("level.tilemap.json"),
            Collider::default(),
            Transform::IDENTITY,
        ))
        .id();
    (app, map)
}

fn both(f: impl Fn(App, Entity, &str)) {
    for (plugin, d) in [
        (PhysicsPlugin::two_d(), "2D"),
        (PhysicsPlugin::three_d(), "3D"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write_map(dir.path(), 2);
        let (app, map) = app(plugin, dir.path());
        f(app, map, d);
    }
}

fn ticks(app: &mut App, n: u32) {
    for _ in 0..n {
        app.frame(Duration::from_millis(50));
    }
}

fn place(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

fn walker(app: &mut App, x: f32) -> Entity {
    app.world_mut()
        .spawn((
            Character::default(),
            Collider::cuboid(0.8, 0.8, 0.8),
            Transform::from_xyz(x, -5.0, 0.0),
        ))
        .id()
}

#[test]
fn solid_tiles_hold_what_falls_and_stop_what_walks() {
    both(|mut app, _, d| {
        let hero = walker(&mut app, 2.0);
        let stone = app
            .world_mut()
            .spawn((
                Body::default(),
                Collider::cuboid(0.6, 0.6, 0.6),
                Transform::from_xyz(5.0, -3.0, 0.0),
            ))
            .id();
        ticks(&mut app, 40);
        // The floor's top is seven tiles below the map's top; the grass
        // above it is only drawn.
        assert!(
            (place(&app, hero).y + 6.6).abs() < 0.05,
            "{d}: {}",
            place(&app, hero)
        );
        assert!(
            (place(&app, stone).y + 6.7).abs() < 0.05,
            "{d}: {}",
            place(&app, stone)
        );
        app.world_mut().entity_mut(stone).despawn();
        app.world_mut().get_mut::<Character>(hero).unwrap().walk = Vec3::X * 8.0;
        ticks(&mut app, 120);
        // All along the floor without catching on a seam, up to the wall.
        assert!(
            (place(&app, hero).x - 38.6).abs() < 0.1,
            "{d}: {}",
            place(&app, hero)
        );
        assert!(
            (place(&app, hero).y + 6.6).abs() < 0.05,
            "{d}: {}",
            place(&app, hero)
        );
    });
}

#[test]
fn a_dug_tile_lets_things_through_and_a_built_one_holds_them() {
    both(|mut app, map, d| {
        let hero = walker(&mut app, 10.5);
        ticks(&mut app, 40);
        let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
        assert!(grid.set_tile(0, 10, 7, 0).unwrap());
        ticks(&mut app, 20);
        assert!(place(&app, hero).y < -8.0, "{d}: {}", place(&app, hero));

        let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
        grid.set_tile(0, 20, 3, 2).unwrap();
        let next = walker(&mut app, 20.5);
        app.world_mut()
            .get_mut::<Transform>(next)
            .unwrap()
            .translation
            .y = -1.0;
        ticks(&mut app, 40);
        assert!(
            (place(&app, next).y + 2.6).abs() < 0.05,
            "{d}: {}",
            place(&app, next)
        );

        // Every solid tile gone, then one back.
        let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
        for y in 0..8 {
            for x in 0..40 {
                grid.set_tile(0, x, y, 0).unwrap();
            }
        }
        ticks(&mut app, 40);
        assert!(place(&app, next).y < -8.0, "{d}: {}", place(&app, next));
        let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
        grid.set_tile(0, 3, 5, 2).unwrap();
        let last = walker(&mut app, 3.5);
        app.world_mut()
            .get_mut::<Transform>(last)
            .unwrap()
            .translation
            .y = -1.0;
        ticks(&mut app, 40);
        assert!(
            (place(&app, last).y + 4.6).abs() < 0.05,
            "{d}: {}",
            place(&app, last)
        );
    });
}

#[test]
fn a_map_can_be_scaled_moved_and_taken_away() {
    both(|mut app, map, d| {
        let mut at = app.world_mut().get_mut::<Transform>(map).unwrap();
        at.translation = Vec3::new(100.0, 20.0, 0.0);
        at.scale = Vec3::splat(2.0);
        let hero = walker(&mut app, 110.0);
        app.world_mut()
            .get_mut::<Transform>(hero)
            .unwrap()
            .translation
            .y = 10.0;
        ticks(&mut app, 40);
        // Seven tiles of two units below 20.
        assert!(
            (place(&app, hero).y - 6.4).abs() < 0.05,
            "{d}: {}",
            place(&app, hero)
        );
        app.world_mut().entity_mut(map).remove::<TileMap>();
        ticks(&mut app, 20);
        assert!(place(&app, hero).y < 5.0, "{d}: {}", place(&app, hero));
        assert!(app.world().get::<TileGrid>(map).is_none());
    });
}

#[test]
fn a_changed_file_is_loaded_again_unless_the_game_changed_the_map() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, map) = app(PhysicsPlugin::two_d(), dir.path());
    ticks(&mut app, 1);
    assert!(app.world().get::<TileGrid>(map).is_none());
    assert_eq!(app.world().resource::<TileMapFiles>().problems().count(), 1);
    let floor = |app: &App| app.world().get::<TileGrid>(map).map(|g| g.tile(0, 0, 7));
    let wait = || std::thread::sleep(Duration::from_millis(1050));
    write_map(dir.path(), 2);
    wait();
    ticks(&mut app, 1);
    assert_eq!(floor(&app), Some(2));
    write_map(dir.path(), 1);
    wait();
    ticks(&mut app, 1);
    assert_eq!(floor(&app), Some(1));
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    grid.set_tile(0, 1, 1, 2).unwrap();
    write_map(dir.path(), 2);
    wait();
    ticks(&mut app, 1);
    assert_eq!(floor(&app), Some(1));
}
