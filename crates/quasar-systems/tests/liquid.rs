//! Liquid in tile maps, and what floats on it.
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_runtime::prelude::*;
use quasar_systems::physics::*;
use quasar_systems::tilemap::*;
use quasar_systems::water::Water;
use std::path::Path;
use std::time::Duration;

const FULL: u16 = 1000;

/// `#` stone, `~` water, `=` lava, `i` a torch.
fn write_map(folder: &Path, rows: &[&str], infinite: bool) {
    let (wide, high) = (rows[0].len(), rows.len());
    let number = |b| "#~=i".find(char::from(b)).map_or(0, |i| i + 1);
    let cells: Vec<usize> = rows.iter().flat_map(|r| r.bytes()).map(number).collect();
    let liquid = |name: &str| serde_json::json!({"properties": [{"name": "liquid", "type": "string", "value": name}]});
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "infinite": infinite,
        "width": wide, "height": high,
        "properties": [{"name": "liquids", "type": "file", "value": "liquids.json"}],
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 32,
            "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 4, "tile_count": 4,
            "tiles": {
                "0": {"properties": [{"name": "solid", "type": "bool", "value": true}]},
                "1": liquid("water"),
                "2": liquid("lava")
            }
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": wide, "height": high, "cells": cells}]}}]
    });
    std::fs::write(folder.join("m.tilemap.json"), map.to_string()).unwrap();
    let liquids = r#"{"kinds": {
        "water": {}, "lava": {"speed": 6, "thinnest": 0.2, "density": 3, "drag": 6}
    }}"#;
    std::fs::write(folder.join("liquids.json"), liquids).unwrap();
}

fn game(root: &Path) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(root));
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::two_d()));
    app
}

fn spawn_map(app: &mut App) -> Entity {
    let map = (
        TileMap::new("m.tilemap.json"),
        Collider::default(),
        Transform::IDENTITY,
    );
    app.world_mut().spawn(map).id()
}

fn run(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.frame(Duration::from_nanos(16_666_667));
    }
}

fn total(app: &App, map: Entity) -> u64 {
    let grid = app.world().get::<TileGrid>(map).unwrap();
    grid.liquid_chunks()
        .flat_map(|(_, c)| c.cells())
        .map(|l| u64::from(l.amount()))
        .sum()
}

fn messages<M: Message + Clone>(app: &mut App) -> Vec<M> {
    let mut all = app.world_mut().resource_mut::<Messages<M>>();
    all.drain().collect()
}

#[test]
fn a_dug_lake_runs_out_and_puts_out_the_torch() {
    let dir = tempfile::tempdir().unwrap();
    write_map(
        dir.path(),
        &[
            "#~~~~#....#", //
            "#~~~~#....#",
            "#~~~~#..i.#",
            "###########",
        ],
        false,
    );
    let mut app = game(dir.path());
    let map = spawn_map(&mut app);
    app.startup();
    run(&mut app, 30);
    let liquids = app.world().get::<TileLiquids>(map).unwrap();
    assert_eq!((liquids.awake(), liquids.work()), (0, 0));
    assert_eq!(total(&app, map), 12_000);
    {
        let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
        grid.set_tile(0, 5, 2, 0).unwrap();
    }
    let mut out = Vec::new();
    for _ in 0..600 {
        run(&mut app, 1);
        out.extend(messages::<LiquidReached>(&mut app));
    }
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!((out[0].at, out[0].liquid.as_str()), ((8, 2), "water"));
    let grid = app.world().get::<TileGrid>(map).unwrap();
    // 12 cells in 9 a row: one full row, and a third of the next.
    assert!(grid.liquid(9, 2).amount() >= FULL - FULL / 100);
    assert_eq!(total(&app, map), 12_000);
    let liquids = app.world().get::<TileLiquids>(map).unwrap();
    assert_eq!(liquids.awake(), 0);
}

#[test]
fn a_game_makes_stone_where_lava_meets_water() {
    fn stone(mut met: MessageReader<LiquidsMet>, mut maps: Query<&mut TileGrid>) {
        for m in met.read() {
            let Ok(mut grid) = maps.get_mut(m.map) else {
                continue;
            };
            let (x, y) = if m.liquid == "lava" { m.at } else { m.other_at };
            let _ = grid.set_liquid(x, y, Liquid::NONE);
            let _ = grid.set_tile(0, x, y, 1);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &["#~~~....==#", "###########"], false);
    let mut app = game(dir.path());
    app.add_systems(FixedTick, stone);
    let map = spawn_map(&mut app);
    app.startup();
    run(&mut app, 400);
    let grid = app.world().get::<TileGrid>(map).unwrap();
    let stones = (1..10).filter(|x| grid.tile(0, *x, 0) == 1).count();
    let row: Vec<_> = (0..11).map(|x| grid.liquid(x, 0)).collect();
    assert!((1..=3).contains(&stones), "{stones} {row:?}");
    // They are apart now.
    let apart = row
        .windows(2)
        .all(|w| w[0].is_none() || w[1].is_none() || w[0].kind() == w[1].kind());
    assert!(apart, "{row:?}");
    assert_eq!(app.world().get::<TileLiquids>(map).unwrap().awake(), 0);
}

#[test]
fn wood_floats_and_stone_sinks_and_a_hero_swims() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec!["#..............#"; 4];
    rows.extend(["#~~~~~~~~~~~~~~#"; 8]);
    rows.push("################");
    write_map(dir.path(), &rows, false);
    let mut app = game(dir.path());
    spawn_map(&mut app);
    let world = app.world_mut();
    let mut drop = |x: f32, density: f32| {
        world
            .spawn((
                Body::default(),
                Collider::cuboid(0.8, 0.8, 0.8),
                Floats::new(density),
                Transform::from_xyz(x, -2.0, 0.0),
            ))
            .id()
    };
    let (wood, stone) = (drop(3.5, 0.5), drop(6.5, 2.5));
    let hero = world
        .spawn((
            Character::default(),
            Collider::capsule(0.3, 1.6),
            Floats::default(),
            Transform::from_xyz(11.5, -2.0, 0.0),
        ))
        .id();
    app.startup();
    run(&mut app, 10);
    assert_eq!(messages::<LiquidTouched>(&mut app).len(), 0);
    let mut touched = Vec::new();
    for _ in 0..900 {
        run(&mut app, 1);
        touched.extend(messages::<LiquidTouched>(&mut app));
    }
    let y = |app: &App, e| app.world().get::<Transform>(e).unwrap().translation.y;
    // The water starts at -4. Half of the wood is in it.
    assert!((y(&app, wood) + 4.0).abs() < 0.1, "{}", y(&app, wood));
    assert!((y(&app, stone) + 11.6).abs() < 0.1, "{}", y(&app, stone));
    // The hero floats just under it.
    assert!((-4.9..=-4.4).contains(&y(&app, hero)), "{}", y(&app, hero));
    let state = app.world().get::<InLiquid>(hero).unwrap();
    assert!(state.liquid == "water" && state.depth > 0.9, "{state:?}");
    assert!(
        touched
            .iter()
            .filter(|t| t.entity == hero && t.entered)
            .count()
            >= 1
    );
    // Strokes take it out of the water.
    let mut highest = f32::MIN;
    for _ in 0..60 {
        let deep = app.world().get::<InLiquid>(hero).unwrap().depth > 0.5;
        app.world_mut().get_mut::<Character>(hero).unwrap().jump = if deep { 6.0 } else { 0.0 };
        run(&mut app, 1);
        highest = highest.max(y(&app, hero));
    }
    assert!(highest > -3.6, "{highest}");
}

#[test]
fn a_world_saves_what_flows_and_goes_on_later() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &["."], true);
    let saves = dir.path().join("saves").to_string_lossy().into_owned();
    let start = || {
        let mut app = game(dir.path());
        app.world_mut()
            .resource_mut::<TileGenerators>()
            .add("cave", |_: &TileWorld| {
                |chunk: &mut TileChunk| {
                    let water = chunk.liquid_kind("water").unwrap();
                    for (x, y) in chunk.places() {
                        // A lake across a seam, over a hall across three.
                        let lake = (20..50).contains(&x) && (10..20).contains(&y);
                        let hall = (10..90).contains(&x) && (28..40).contains(&y);
                        if lake {
                            chunk.set_liquid(x, y, Liquid::new(water, FULL));
                        } else if !hall {
                            chunk.set(0, x, y, 1);
                        }
                    }
                }
            });
        let map = spawn_map(&mut app);
        let world = TileWorld {
            size: [128, 64],
            generator: "cave".into(),
            saves: saves.clone(),
            ..TileWorld::default()
        };
        app.world_mut().entity_mut(map).insert(world);
        let viewer = (
            TileViewer { range: 100 },
            Transform::from_xyz(40.0, -30.0, 0.0),
        );
        app.world_mut().spawn(viewer);
        app.startup();
        (app, map)
    };
    let (mut app, map) = start();
    // The first ticks bring all of it in.
    for _ in 0..200 {
        run(&mut app, 1);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(total(&app, map), 300_000);
    {
        let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
        for y in 20..28 {
            grid.set_tile(0, 33, y, 0).unwrap();
        }
    }
    run(&mut app, 100);
    assert_eq!(total(&app, map), 300_000);
    assert!(app.world().get::<TileLiquids>(map).unwrap().awake() > 0);
    app.shutdown();
    drop(app);
    let (mut app, map) = start();
    for _ in 0..3000 {
        run(&mut app, 1);
        if app
            .world()
            .get::<TileLiquids>(map)
            .is_some_and(|l| l.awake() == 0)
            && total(&app, map) == 300_000
        {
            break;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    assert_eq!(total(&app, map), 300_000);
    let grid = app.world().get::<TileGrid>(map).unwrap();
    assert_eq!(app.world().get::<TileLiquids>(map).unwrap().awake(), 0);
    // 300 cells in 80 a row.
    assert_eq!(grid.liquid(12, 37).amount(), FULL);
    assert!((740..=760).contains(&grid.liquid(85, 36).amount()));
    app.shutdown();
}

#[test]
fn tiles_and_a_lake_agree_on_what_is_in_them() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &["#~~~~#", "#~~~~#", "######"], false);
    let mut app = game(dir.path());
    let map = spawn_map(&mut app);
    let world = app.world_mut();
    let mut lake = Water::lake([10.0; 2]);
    lake.kind = "lake".into();
    world.spawn((lake, Transform::from_xyz(100.0, 0.0, 0.0)));
    let mut thing = |x: f32| {
        let at = Transform::from_xyz(x, -1.0, 0.0);
        world.spawn((Floats::new(0.0), at)).id()
    };
    let (hero, boat) = (thing(2.5), thing(100.0));
    app.startup();
    let touched = |app: &mut App| {
        let mut all = Vec::new();
        for _ in 0..10 {
            run(app, 1);
            let new = messages::<LiquidTouched>(app).into_iter();
            all.extend(new.map(|t| (t.entity, t.liquid, t.entered)));
        }
        all.sort_by_key(|t| t.1 != "water");
        all
    };
    let into = [(hero, "water".into(), true), (boat, "lake".into(), true)];
    assert_eq!(touched(&mut app), into);
    // It leaves with the map.
    app.world_mut().despawn(map);
    assert_eq!(touched(&mut app), [(hero, "water".into(), false)]);
    assert_eq!(
        *app.world().get::<InLiquid>(hero).unwrap(),
        InLiquid::default()
    );
}
