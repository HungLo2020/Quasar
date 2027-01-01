//! Tile worlds that are only partly in memory.
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::physics::*;
use quasar_systems::tilemap::*;
use std::path::Path;
use std::time::Duration;

const GROUND: i32 = 40;
const STONE: u32 = 2;

fn write_map(folder: &Path, first: &[(&str, u32)]) {
    let mut gid = 1;
    let sets: Vec<_> = first
        .iter()
        .map(|(name, count)| {
            let first = gid;
            gid += count;
            serde_json::json!({
                "first_gid": first, "name": name, "image": "t.png", "image_width": 16 * count,
                "image_height": 16, "tile_width": 16, "tile_height": 16, "columns": count,
                "tile_count": count,
                "tiles": {"1": {"properties": [{"name": "solid", "type": "bool", "value": true}]}}
            })
        })
        .collect();
    // A sign that is always at 3, 5.
    let sign = gid - 2;
    let layer = |id: u32, name: &str, chunks: serde_json::Value| {
        serde_json::json!({"id": id, "name": name,
            "content": {"kind": "tiles", "chunks": chunks}})
    };
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 16, "tile_height": 16, "width": 1, "height": 1,
        "infinite": true, "tilesets": sets,
        "layers": [
            layer(1, "walls", serde_json::json!([])),
            layer(2, "blocks", serde_json::json!(
                [{"x": 3, "y": 5, "width": 1, "height": 1, "cells": [sign]}])),
        ]
    });
    std::fs::write(folder.join("world.tilemap.json"), map.to_string()).unwrap();
}

fn hills(world: &TileWorld) -> impl TileGenerator + use<> {
    let ground = GROUND + world.seed as i32;
    move |chunk: &mut TileChunk| {
        let blocks = chunk.layer("blocks").unwrap();
        let stone = chunk.gid("t", 1).unwrap();
        for (x, y) in chunk.places() {
            if y >= ground {
                chunk.set(blocks, x, y, stone);
            }
        }
        // A pillar on the seam between two chunks.
        for x in 62..66 {
            chunk.set(blocks, x, ground - 1, stone);
        }
    }
}

struct Game {
    app: App,
    map: Entity,
    hero: Entity,
}

fn game(root: &Path, world: TileWorld) -> Game {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(root));
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::two_d()));
    app.world_mut()
        .resource_mut::<TileGenerators>()
        .add("hills", hills);
    let map = app
        .world_mut()
        .spawn((
            TileMap::new("world.tilemap.json"),
            world,
            Collider::default(),
            Transform::IDENTITY,
        ))
        .id();
    let hero = app
        .world_mut()
        .spawn((
            Character::default(),
            TileViewer { range: 64 },
            Collider::cuboid(0.8, 0.8, 0.8),
            Transform::from_xyz(10.5, -(GROUND as f32) + 3.0, 0.0),
        ))
        .id();
    Game { app, map, hero }
}

fn world(saves: &Path) -> TileWorld {
    TileWorld {
        size: [8400, 2400],
        generator: "hills".into(),
        saves: saves.to_string_lossy().into(),
        ..TileWorld::default()
    }
}

impl Game {
    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.app.frame(Duration::from_millis(50));
        }
    }
    /// Until nothing is on its way.
    fn settle(&mut self) {
        self.ticks(1);
        for _ in 0..2000 {
            self.ticks(1);
            let stats = self
                .app
                .world()
                .get::<TileWorldState>(self.map)
                .unwrap()
                .stats();
            if stats.loading == 0 && stats.loaded > 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("chunks never arrived");
    }
    fn grid(&self) -> &TileGrid {
        self.app.world().get::<TileGrid>(self.map).unwrap()
    }
    fn tile(&self, x: i32, y: i32) -> u32 {
        self.grid().tile(1, x, y)
    }
    fn dig(&mut self, x: i32, y: i32, gid: u32) -> bool {
        let mut grid = self.app.world_mut().get_mut::<TileGrid>(self.map).unwrap();
        grid.set_tile(1, x, y, gid).unwrap()
    }
    fn state(&mut self) -> Mut<'_, TileWorldState> {
        let world = self.app.world_mut();
        world.get_mut::<TileWorldState>(self.map).unwrap()
    }
    fn go(&mut self, x: f32) {
        self.go_to(x, -(GROUND as f32) + 3.0);
    }
    fn go_to(&mut self, x: f32, y: f32) {
        let mut at = self
            .app
            .world_mut()
            .get_mut::<Transform>(self.hero)
            .unwrap();
        at.translation = Vec3::new(x, y, 0.0);
    }
    fn place(&self) -> Vec3 {
        self.app
            .world()
            .get::<Transform>(self.hero)
            .unwrap()
            .translation
    }
}

#[test]
fn tiles_come_and_go_around_the_viewer_and_the_ground_is_always_there() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &[("t", 2)]);
    let mut game = game(dir.path(), world(&dir.path().join("save")));
    game.ticks(1);
    // In the very first tick.
    assert_eq!(game.tile(10, GROUND), STONE);
    game.settle();
    assert_eq!(game.tile(3, 5), 1, "the map's own tiles are laid over");
    assert_eq!(game.tile(62, GROUND - 1), STONE);
    assert_eq!(game.tile(65, GROUND - 1), STONE);
    game.ticks(40);
    assert!(
        (game.place().y + GROUND as f32 - 0.4).abs() < 0.05,
        "{}",
        game.place()
    );

    // Far away, nothing has been loaded before, and still nobody falls.
    game.go(6000.5);
    game.ticks(60);
    assert!(
        (game.place().y + GROUND as f32 - 0.4).abs() < 0.05,
        "{}",
        game.place()
    );
    game.settle();
    let grid = game.grid();
    assert!(!grid.is_loaded(10, GROUND));
    assert!(grid.loaded().count() <= 49, "{}", grid.loaded().count());
    // Beyond the end there is nothing, and nothing can be put there.
    game.go(8390.0);
    game.settle();
    let mut grid = game.app.world_mut().get_mut::<TileGrid>(game.map).unwrap();
    assert!(grid.set_tile(1, 8400, 5, STONE).is_err());
    assert!(grid.set_tile(1, 10, GROUND, 0).is_err(), "not loaded");
}

#[test]
fn changes_last_when_they_are_left_behind_and_in_the_next_game() {
    for folder in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        write_map(dir.path(), &[("t", 2)]);
        let save = dir.path().join("save");
        let mut settings = world(&save);
        if !folder {
            settings.saves.clear();
        }
        let mut first = game(dir.path(), settings.clone());
        first.settle();
        assert!(first.dig(20, GROUND + 9, 0));
        assert!(first.dig(21, 10, 1));
        first.go(3000.5);
        first.settle();
        assert!(!first.grid().is_loaded(20, GROUND + 9));
        first.go(10.5);
        first.settle();
        assert_eq!((first.tile(20, GROUND + 9), first.tile(21, 10)), (0, 1));
        // Changed right before the end.
        first.dig(22, 10, 1);
        first.app.shutdown();
        drop(first);
        if !folder {
            continue;
        }
        // Only what was changed is in files, and they can be read.
        let files: Vec<_> = std::fs::read_dir(save.join("chunks"))
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(files.len(), 2, "{files:?}");
        let text = std::fs::read_to_string(save.join("chunks/0.0.0.json")).unwrap();
        assert!(text.contains("\"21*0 2*1 9*0\""), "{text}");

        // The map has more tiles now, and the old ones have other numbers.
        write_map(dir.path(), &[("new", 5), ("t", 2)]);
        let mut second = game(dir.path(), settings);
        second.settle();
        assert_eq!(second.tile(20, GROUND + 9), 0);
        assert_eq!(second.tile(21, 10), 6);
        assert_eq!(second.tile(20, GROUND + 10), 7);
    }
}

#[test]
fn a_file_that_cannot_be_read_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &[("t", 2)]);
    let save = dir.path().join("save");
    let file = save.join("chunks/0.1.0.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "half a fi").unwrap();
    let mut game = game(dir.path(), world(&save));
    game.settle();
    assert_eq!(game.tile(10, GROUND), STONE, "made anew");
    assert!(game.dig(10, GROUND, 0));
    game.ticks(1);
    let mut state = game
        .app
        .world_mut()
        .get_mut::<TileWorldState>(game.map)
        .unwrap();
    state.flush().unwrap();
    assert!(
        state.problems()[0].contains("(0, 1)"),
        "{:?}",
        state.problems()
    );
    drop(game);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "half a fi");
}

/// A change that can't be saved, because a folder is in the place of its
/// file.
#[test]
fn what_cannot_be_saved_is_kept_and_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &[("t", 2)]);
    let save = dir.path().join("save");
    let file = save.join("chunks/0.1.0.json");
    let mut game = game(dir.path(), world(&save));
    game.settle();
    std::fs::create_dir_all(&file).unwrap();
    assert!(game.dig(10, GROUND, 0));
    game.ticks(1);
    for _ in 0..2 {
        let error = game.state().flush().unwrap_err();
        assert!(error.contains("chunks 0,1,0"), "{error}");
        game.ticks(1);
    }
    assert_eq!(game.state().not_saved(), 1);
    let problems = game.state().problems().to_vec();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("(0, 1)"), "{problems:?}");
    // It is there when the viewer comes back, also in another world with the
    // same folder.
    game.go(3000.5);
    game.settle();
    assert!(!game.grid().is_loaded(10, GROUND));
    game.go(10.5);
    game.settle();
    assert_eq!(game.tile(10, GROUND), 0);
    let map = game.map;
    let change = |game: &mut Game, change: &dyn Fn(&mut TileWorld)| {
        change(&mut game.app.world_mut().get_mut::<TileWorld>(map).unwrap());
        game.settle();
    };
    change(&mut game, &|world| world.seed = 1);
    assert_eq!(game.state().not_saved(), 1);
    assert_eq!((game.tile(10, GROUND), game.tile(11, GROUND)), (0, STONE));
    // A newer change takes its place.
    assert!(game.dig(11, GROUND, 0));
    game.ticks(1);
    game.state().flush().unwrap_err();
    assert_eq!(game.state().not_saved(), 1);

    // With another folder the old one is still tried, without being asked.
    let other = dir.path().join("other");
    change(&mut game, &|world| {
        world.saves = other.to_string_lossy().into();
    });
    assert_eq!(game.tile(10, GROUND + 1), STONE);
    assert_eq!(game.state().not_saved(), 1);
    game.state().flush().unwrap_err();
    std::fs::remove_dir(&file).unwrap();
    for _ in 0..1000 {
        if game.state().not_saved() == 0 && file.is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        game.ticks(1);
    }
    game.state().flush().unwrap();
    assert!(!other.join("chunks/0.1.0.json").exists());
    change(&mut game, &|world| {
        world.saves = save.to_string_lossy().into();
    });
    assert_eq!((game.tile(10, GROUND), game.tile(11, GROUND)), (0, 0));
}

#[test]
fn the_last_save_tries_again_what_failed() {
    for forget in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        write_map(dir.path(), &[("t", 2)]);
        let save = dir.path().join("save");
        let file = save.join("chunks/0.1.0.json");
        let mut first = game(dir.path(), world(&save));
        first.settle();
        std::fs::create_dir_all(&file).unwrap();
        first.dig(10, GROUND, 0);
        first.ticks(1);
        first.state().flush().unwrap_err();
        std::fs::remove_dir(&file).unwrap();
        if forget {
            first.state().forget_not_saved();
            assert_eq!(first.state().not_saved(), 0);
            first.state().flush().unwrap();
        }
        first.app.shutdown();
        drop(first);
        assert_eq!(file.exists(), !forget);
        let mut second = game(dir.path(), world(&save));
        second.settle();
        assert_eq!(second.tile(10, GROUND), if forget { STONE } else { 0 });
    }
}

#[test]
fn another_seed_starts_another_world() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &[("t", 2)]);
    let mut game = game(dir.path(), world(Path::new("")));
    game.settle();
    let map = game.map;
    game.app.world_mut().get_mut::<TileWorld>(map).unwrap().seed = 5;
    game.settle();
    assert_eq!(
        (game.tile(10, GROUND), game.tile(10, GROUND + 5)),
        (0, STONE)
    );
    // Without a TileWorld it is a plain map again.
    game.app.world_mut().entity_mut(map).remove::<TileWorld>();
    game.ticks(3);
    assert!(!game.grid().is_open());
    assert_eq!((game.tile(3, 5), game.tile(10, GROUND + 9)), (1, 0));
}

/// Prints what crossing a large world costs. Run with `--release --ignored
/// --nocapture`.
#[test]
#[ignore = "measures"]
fn crossing_a_large_world() {
    let dir = tempfile::tempdir().unwrap();
    write_map(dir.path(), &[("t", 2)]);
    let mut game = game(dir.path(), world(&dir.path().join("save")));
    let hero = game.hero;
    game.app.world_mut().entity_mut(hero).remove::<Character>();
    game.settle();
    let mut times = Vec::new();
    for i in 0..5000 {
        game.go_to(20.0 + i as f32 * 1.6, -(GROUND as f32) - 20.0);
        let start = std::time::Instant::now();
        game.ticks(1);
        times.push(start.elapsed().as_secs_f64() * 1e3);
        std::thread::sleep(Duration::from_millis(1));
    }
    times.sort_by(f64::total_cmp);
    let stats = game
        .app
        .world()
        .get::<TileWorldState>(game.map)
        .unwrap()
        .stats();
    println!(
        "median {:.3} ms, 99% {:.3} ms, worst {:.3} ms, {stats:?}",
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        times[times.len() - 1]
    );
}
