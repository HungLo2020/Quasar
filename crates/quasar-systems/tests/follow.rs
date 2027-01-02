//! A 2D camera comes after the player and stays in the level.
use quasar_components::{
    AssetRoot, Camera, CameraPicture, ComponentsPlugin, FollowCamera, GlobalTransform, Motion,
    Transform,
};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::follow::FollowCameraPlugin;
use quasar_systems::tilemap::{TileMap, TileMapPlugin};
use std::time::Duration;

/// Two tiles that are 60 and 20 tiles apart, in a map without an end.
fn write_map(folder: &std::path::Path) {
    let one =
        |x: i32, y: i32| serde_json::json!({"x": x, "y": y, "width": 1, "height": 1, "cells": [1]});
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 16, "tile_height": 16, "width": 0, "height": 0,
        "infinite": true,
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 16, "image_height": 16,
            "tile_width": 16, "tile_height": 16, "columns": 1, "tile_count": 1
        }],
        "layers": [{
            "id": 1, "name": "ground",
            "content": {"kind": "tiles", "chunks": [one(-10, -5), one(49, 14)]}
        }]
    });
    std::fs::write(folder.join("level.tilemap.json"), map.to_string()).unwrap();
}

#[test]
fn a_camera_follows_and_stays_in_the_level() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path());
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((ComponentsPlugin, TileMapPlugin, FollowCameraPlugin));
    let world = app.world_mut();
    world.spawn((TileMap::new("level.tilemap.json"), Transform::IDENTITY));
    let player = world.spawn(Transform::from_xyz(-9.0, 0.0, 0.0)).id();
    // Without a window it is 16 by 9: 18 by 10.125 units.
    let camera = world
        .spawn((
            Transform::from_xyz(0.0, 0.0, 100.0),
            Camera::orthographic(10.125),
            FollowCamera {
                open_sky: false,
                ..FollowCamera::default()
            },
            ChildOf(player),
        ))
        .id();
    let at = |app: &App| {
        let at = app.world().get::<GlobalTransform>(camera).unwrap();
        at.translation()
    };
    app.frame(Duration::from_millis(50));
    // The level is from -10 to 50 and from 5 to -15.
    let start = at(&app);
    assert!(
        start.abs_diff_eq(Vec3::new(-1.0, -0.0625, 100.0), 1e-3),
        "{start}"
    );

    let go = |app: &mut App, x: f32| {
        let mut place = app.world_mut().get_mut::<Transform>(player).unwrap();
        place.translation.x = x;
    };
    go(&mut app, 20.0);
    app.frame(Duration::from_millis(50));
    let soon = at(&app).x;
    assert!(soon > -1.0 && soon < 20.0, "{soon}");
    for _ in 0..200 {
        app.frame(Duration::from_millis(50));
    }
    assert!((at(&app).x - 20.0).abs() < 0.01);

    // It is there at once after a jump, and doesn't look past the end.
    go(&mut app, 49.0);
    app.world_mut().get_mut::<Motion>(player).unwrap().jump();
    app.frame(Duration::from_millis(50));
    assert!((at(&app).x - 41.0).abs() < 1e-3, "{}", at(&app));

    // Under an open sky it goes on up.
    let mut own = app.world_mut().get_mut::<FollowCamera>(camera).unwrap();
    (own.open_sky, own.speed) = (true, 0.0);
    go(&mut app, 20.0);
    app.world_mut()
        .get_mut::<Transform>(player)
        .unwrap()
        .translation
        .y = 30.0;
    app.frame(Duration::from_millis(50));
    assert!((at(&app).y - 30.0).abs() < 1e-3, "{}", at(&app));
    go(&mut app, 49.0);

    // An area of its own instead.
    let mut own = app.world_mut().get_mut::<FollowCamera>(camera).unwrap();
    (own.area, own.speed) = ([0.0, -50.0, 200.0, 100.0], 0.0);
    app.frame(Duration::from_millis(50));
    assert!((at(&app).x - 49.0).abs() < 1e-3);
}

/// A picture has a shape of its own, which is not the window's.
#[test]
fn a_camera_with_a_picture_stays_in_the_level_by_the_shape_of_its_picture() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path());
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((ComponentsPlugin, TileMapPlugin, FollowCameraPlugin));
    let world = app.world_mut();
    world.spawn((TileMap::new("level.tilemap.json"), Transform::IDENTITY));
    let player = world.spawn(Transform::from_xyz(-9.0, 0.0, 0.0)).id();
    let camera = world
        .spawn((
            Transform::from_xyz(0.0, 0.0, 100.0),
            Camera::orthographic(10.0),
            CameraPicture {
                size: [256, 256],
                ..CameraPicture::default()
            },
            FollowCamera::default(),
            ChildOf(player),
        ))
        .id();
    app.frame(Duration::from_millis(50));
    let at = app.world().get::<GlobalTransform>(camera).unwrap();
    assert!((at.translation().x + 5.0).abs() < 1e-3, "{at:?}");
}
