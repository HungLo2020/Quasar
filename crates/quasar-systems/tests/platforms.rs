//! Platforms to jump up onto and ladders to climb.
#![cfg(all(feature = "tilemap", feature = "physics-2d", feature = "physics-3d"))]
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::physics::*;
use quasar_systems::tilemap::*;
use std::path::Path;
use std::time::Duration;

/// `#` stone, `-` a platform, `H` a ladder, `+` a ladder that is a platform.
fn write_map(folder: &Path, rows: &[&str]) {
    let (wide, high) = (rows[0].len(), rows.len());
    let number = |b| "#-H+".find(char::from(b)).map_or(0, |i| i + 1);
    let cells: Vec<usize> = rows.iter().flat_map(|r| r.bytes()).map(number).collect();
    let is = |names: &[&str]| {
        let all: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({"name": n, "type": "bool", "value": true}))
            .collect();
        serde_json::json!({ "properties": all })
    };
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "infinite": true,
        "width": wide, "height": high,
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 32,
            "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 4, "tile_count": 4,
            "tiles": {
                "0": is(&["solid"]), "1": is(&["platform"]),
                "2": is(&["climb"]), "3": is(&["climb", "platform"])
            }
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": wide, "height": high, "cells": cells}]}}]
    });
    std::fs::write(folder.join("m.tilemap.json"), map.to_string()).unwrap();
}

struct Game {
    app: App,
    map: Entity,
    _folder: tempfile::TempDir,
}

fn game(rows: &[&str]) -> Game {
    let folder = tempfile::tempdir().unwrap();
    write_map(folder.path(), rows);
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.path().into()));
    app.add_plugins((ComponentsPlugin::default(), PhysicsPlugin::two_d()));
    let map = (TileMap::new("m.tilemap.json"), Collider::default());
    let map = app.world_mut().spawn(map).id();
    Game {
        app,
        map,
        _folder: folder,
    }
}

const TALL: f32 = 1.6;

fn hero(app: &mut App, x: f32, feet: f32) -> Entity {
    app.world_mut()
        .spawn((
            Character::default(),
            Collider::capsule(0.35, TALL),
            Transform::from_xyz(x, feet + TALL / 2.0, 0.0),
        ))
        .id()
}

fn run(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.frame(Duration::from_nanos(16_666_667));
    }
}

fn feet(app: &App, e: Entity) -> f32 {
    app.world().get::<Transform>(e).unwrap().translation.y - TALL / 2.0
}

fn state(app: &App, e: Entity) -> CharacterState {
    *app.world().get(e).unwrap()
}

fn tell(app: &mut App, e: Entity, f: impl FnOnce(&mut Character)) {
    f(&mut app.world_mut().get_mut::<Character>(e).unwrap());
}

#[track_caller]
fn stands(app: &App, e: Entity, at: f32) {
    let (feet, state) = (feet(app, e), state(app, e));
    assert!(
        state.on_ground && (feet - at).abs() < 0.05,
        "{feet} {state:?}"
    );
}

#[test]
fn platform_tiles_are_jumped_through_landed_on_and_dropped_from() {
    let mut game = game(&[
        ".........",
        ".........",
        ".........",
        "..-----..",
        ".........",
        ".........",
        "#########",
    ]);
    let app = &mut game.app;
    let hero = hero(app, 4.5, -5.9);
    app.startup();
    run(app, 20);
    stands(app, hero, -6.0);
    // Up through it.
    tell(app, hero, |c| c.jump = 9.0);
    run(app, 100);
    stands(app, hero, -3.0);
    // Walking on it, over the seams.
    tell(app, hero, |c| c.walk = Vec3::X);
    run(app, 60);
    stands(app, hero, -3.0);
    tell(app, hero, |c| {
        c.walk = Vec3::ZERO;
        c.drop = true;
    });
    run(app, 60);
    stands(app, hero, -6.0);
    // The floor itself holds.
    run(app, 60);
    stands(app, hero, -6.0);
    tell(app, hero, |c| {
        c.drop = false;
        c.jump = 9.0;
    });
    run(app, 100);
    stands(app, hero, -3.0);
    // Someone takes it away.
    let mut grid = app.world_mut().get_mut::<TileGrid>(game.map).unwrap();
    for x in 2..7 {
        grid.set_tile(0, x, 3, 0).unwrap();
    }
    run(app, 60);
    stands(app, hero, -6.0);
}

#[test]
fn ladders_are_climbed_to_their_top_and_down_again() {
    // It goes on over the edge of a chunk.
    let mut rows = vec!["......"; 30];
    rows.extend(["######", "......"]);
    rows[24] = "...H..";
    for row in &mut rows[25..30] {
        *row = "...H..";
    }
    rows[27] = "---+--";
    let mut game = game(&rows);
    let app = &mut game.app;
    let hero = hero(app, 3.5, -29.95);
    app.startup();
    run(app, 20);
    stands(app, hero, -30.0);
    tell(app, hero, |c| c.climb = 3.0);
    run(app, 30);
    assert!(state(app, hero).climbing);
    assert!((feet(app, hero) - -28.5).abs() < 0.1, "{}", feet(app, hero));
    // It hangs on.
    tell(app, hero, |c| c.climb = 0.0);
    run(app, 60);
    assert!(state(app, hero).climbing);
    assert!((feet(app, hero) - -28.5).abs() < 0.1, "{}", feet(app, hero));
    // Past the platform half way, to the top, where it can stand.
    tell(app, hero, |c| c.climb = 3.0);
    run(app, 150);
    let top = feet(app, hero);
    assert!((-24.05..-23.9).contains(&top), "{top}");
    tell(app, hero, |c| c.climb = 0.0);
    run(app, 30);
    stands(app, hero, -24.0);
    // Down from the top to the ground.
    tell(app, hero, |c| c.climb = -3.0);
    run(app, 60);
    assert!(state(app, hero).climbing);
    run(app, 100);
    stands(app, hero, -30.0);
    assert!(!state(app, hero).climbing);
    // Jumping lets go.
    tell(app, hero, |c| c.climb = 3.0);
    run(app, 30);
    tell(app, hero, |c| {
        c.climb = 0.0;
        c.jump = 2.0;
    });
    run(app, 3);
    assert!(!state(app, hero).climbing);
}

#[test]
fn things_land_on_a_platform_but_pass_from_below() {
    let mut game = game(&[
        "......", //
        "......", "......", ".----.", "......", "......", "######",
    ]);
    let app = &mut game.app;
    let thing = |app: &mut App, y: f32, up: f32| {
        app.world_mut()
            .spawn((
                Body::default(),
                Collider::rectangle(0.5, 0.5),
                Velocity {
                    linear: Vec3::Y * up,
                    ..Default::default()
                },
                Transform::from_xyz(3.0, y, 0.0),
            ))
            .id()
    };
    let falls = thing(app, -1.0, 0.0);
    app.startup();
    run(app, 120);
    let at = |app: &App, e| app.world().get::<Transform>(e).unwrap().translation.y;
    assert!((at(app, falls) - -2.75).abs() < 0.05, "{}", at(app, falls));
    app.world_mut().despawn(falls);
    let thrown = thing(app, -5.0, 10.0);
    let mut most = f32::MIN;
    for _ in 0..180 {
        run(app, 1);
        most = most.max(at(app, thrown));
    }
    assert!(most > -1.0, "{most}");
    assert!(
        (at(app, thrown) - -2.75).abs() < 0.05,
        "{}",
        at(app, thrown)
    );
}

#[test]
fn colliders_can_be_platforms_and_ladders_in_3d() {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin::default(), PhysicsPlugin::three_d()));
    let world = app.world_mut();
    world.spawn((
        Collider::cuboid(10.0, 1.0, 10.0),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));
    // A balcony with a ladder up to it.
    world.spawn((
        Collider::cuboid(4.0, 0.2, 4.0).as_one_way(),
        Transform::from_xyz(0.0, 2.9, 0.0),
    ));
    world.spawn((
        Collider::cuboid(0.5, 3.0, 0.5).as_ladder(),
        Transform::from_xyz(0.0, 1.5, 0.0),
    ));
    let hero = hero(&mut app, 0.0, 0.1);
    app.startup();
    run(&mut app, 20);
    stands(&app, hero, 0.0);
    tell(&mut app, hero, |c| c.climb = 2.0);
    run(&mut app, 120);
    tell(&mut app, hero, |c| c.climb = 0.0);
    run(&mut app, 20);
    stands(&app, hero, 3.0);
    // Off to the side it is a platform.
    tell(&mut app, hero, |c| c.walk = Vec3::X);
    run(&mut app, 60);
    tell(&mut app, hero, |c| c.walk = Vec3::ZERO);
    run(&mut app, 5);
    stands(&app, hero, 3.0);
    tell(&mut app, hero, |c| c.drop = true);
    run(&mut app, 60);
    stands(&app, hero, 0.0);
    tell(&mut app, hero, |c| {
        c.drop = false;
        c.jump = 9.0;
    });
    run(&mut app, 100);
    stands(&app, hero, 3.0);
}
