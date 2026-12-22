//! Big tile worlds in games with several levels, saves and things that sleep.
#![cfg(all(feature = "saves", feature = "tilemap"))]
use quasar_components::{
    AssetRoot, ComponentsPlugin, Floats, InLevel, InLiquid, Level, LevelCommands, Levels,
    Persistent, Resting, Transform,
};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_ecs::system::RunSystemOnce;
use quasar_math::Vec3;
use quasar_reflect::ReflectExt;
use quasar_runtime::App;
use quasar_scene::Scene;
use quasar_scene::ecs::SceneId;
use quasar_systems::saves::{Saves, SavesPlugin, Sleepers, load_now, save_now};
use quasar_systems::scenes::{Scenes, ScenesPlugin, open_now};
use quasar_systems::tilemap::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const GROUND: i32 = 40;

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Bat(u32);

fn write_map(folder: &Path) {
    let map = json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "infinite": true,
        "width": 1, "height": 1,
        "properties": [{"name": "liquids", "type": "file", "value": "liquids.json"}],
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 16,
            "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 2, "tile_count": 2,
            "tiles": {
                "0": {"properties": [{"name": "solid", "type": "bool", "value": true}]},
                "1": {"properties": [{"name": "liquid", "type": "string", "value": "water"}]}
            }
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks": []}}]
    });
    std::fs::write(folder.join("m.tilemap.json"), map.to_string()).unwrap();
    std::fs::write(folder.join("liquids.json"), r#"{"kinds": {"water": {}}}"#).unwrap();
}

fn at(x: f32, y: f32) -> Value {
    json!({"translation": [x, y, 0.0]})
}

/// A world above, and one below that rests while nobody is in it.
fn land() -> Scene {
    let map = json!({"map": "m.tilemap.json"});
    let world = json!({"generator": "hills", "size": [8400, 2400]});
    let below = Level {
        rests: true,
        ..Level::new("below")
    };
    Scene::builder("land")
        .node("map", |n| {
            n.component("Transform", at(0.0, 0.0))
                .component("TileMap", map.clone())
                .component("TileWorld", world.clone())
        })
        .node("below", |n| {
            n.component("Transform", at(0.0, 0.0)).with("Level", &below)
        })
        .node("map-below", |n| {
            n.parent("below")
                .component("Transform", at(0.0, 0.0))
                .component("TileMap", map)
                .component("TileWorld", world)
        })
        .build()
}

fn game(folder: &Path) -> App {
    write_map(folder);
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.into()))
        .add_plugins((
            ComponentsPlugin::default(),
            ScenesPlugin::default(),
            TileMapPlugin,
        ))
        .register_component::<Bat>()
        .add_plugins(SavesPlugin::new(folder.join("saves")));
    app.world_mut()
        .resource_mut::<TileGenerators>()
        .add("hills", |_| {
            |chunk: &mut TileChunk| {
                let stone = chunk.gid("t", 0).unwrap();
                for (x, y) in chunk.places().filter(|(_, y)| *y >= GROUND) {
                    chunk.set(0, x, y, stone);
                }
            }
        });
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    scenes.define("land", land());
    app
}

fn hero(app: &mut App, x: f32) -> Entity {
    let viewer = TileViewer { range: 40 };
    let at = Transform::from_xyz(x, -30.0, 0.0);
    app.world_mut().spawn((viewer, at)).id()
}

fn map(app: &mut App, id: &str) -> Entity {
    let world = app.world_mut();
    let mut all = world.query_filtered::<(Entity, &SceneId), Allow<Resting>>();
    all.iter(world).find(|(_, i)| &*i.0 == id).unwrap().0
}

fn set(app: &mut App, id: &str, x: i32, y: i32, gid: u32) {
    let map = map(app, id);
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    assert!(grid.set_tile(0, x, y, gid).unwrap());
}

fn tile(app: &mut App, id: &str, x: i32, y: i32) -> u32 {
    let map = map(app, id);
    let grid = app.world().get::<TileGrid>(map).unwrap();
    assert!(grid.is_loaded(x, y));
    grid.tile(0, x, y)
}

fn go(app: &mut App, hero: Entity, level: &str, x: f32) {
    let world = app.world_mut();
    let to = if level.is_empty() {
        InLevel::MAIN
    } else {
        let level = level.to_owned();
        let find = move |levels: Levels| levels.find(&level).unwrap();
        world.run_system_once(find).unwrap()
    };
    let at = Transform::from_xyz(x, -30.0, 0.0);
    world.commands().entity(hero).move_to_level(to, at);
    world.flush();
    app.run_ticks(40);
}

fn files(app: &App) -> Vec<String> {
    let saves = app.world().resource::<Saves>();
    let saved = saves.slots().newest("a").unwrap().unwrap();
    let files = saved.info.files.keys();
    files.filter(|f| f.starts_with("tiles")).cloned().collect()
}

fn bats(app: &mut App) -> Vec<u32> {
    let world = app.world_mut();
    let mut all = world.query::<&Bat>();
    let mut all: Vec<u32> = all.iter(world).map(|b| b.0).collect();
    all.sort_unstable();
    all
}

#[test]
fn what_was_dug_is_in_the_save_also_where_nobody_is() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    let hero = hero(&mut app, 10.0);
    app.run_ticks(3);
    set(&mut app, "map", 5, GROUND, 0);
    go(&mut app, hero, "below", 10.0);
    // Only the tiles around who is in the same level are there.
    set(&mut app, "map-below", 7, GROUND, 0);
    go(&mut app, hero, "", 400.0);
    let below = map(&mut app, "map-below");
    assert!(app.world().get::<Resting>(below).is_some());
    set(&mut app, "map", 400, GROUND, 0);
    app.world_mut().resource_mut::<Saves>().start("a", "A");
    save_now(app.world_mut()).unwrap();
    let all = [
        "tiles/land~map-below/0.0.json",
        "tiles/land~map/0.0.json",
        "tiles/land~map/1.0.json",
    ];
    assert_eq!(files(&app), all);
    // Again, with nothing new.
    save_now(app.world_mut()).unwrap();
    assert_eq!(files(&app), all);
    drop(app);

    let mut app = game(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    let hero = self::hero(&mut app, 10.0);
    app.run_ticks(40);
    assert_eq!(tile(&mut app, "map", 5, GROUND), 0);
    assert_eq!(tile(&mut app, "map", 6, GROUND), 1);
    // Nobody was below in this run. What is there still is not lost.
    set(&mut app, "map", 6, GROUND, 0);
    save_now(app.world_mut()).unwrap();
    assert_eq!(files(&app), all);
    drop(app);

    let mut app = game(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    let hero = {
        let _ = hero;
        self::hero(&mut app, 10.0)
    };
    app.run_ticks(40);
    assert_eq!(tile(&mut app, "map", 6, GROUND), 0);
    go(&mut app, hero, "below", 10.0);
    assert_eq!(tile(&mut app, "map-below", 7, GROUND), 0);
    assert_eq!(tile(&mut app, "map-below", 6, GROUND), 1);
    go(&mut app, hero, "", 400.0);
    assert_eq!(tile(&mut app, "map", 400, GROUND), 0);
}

#[test]
fn creatures_sleep_with_their_tiles() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    let hero = hero(&mut app, 10.0);
    app.run_ticks(40);
    // One every 40 tiles, deeper and deeper, and one above the world.
    for i in 0..20 {
        let at = Transform::from_xyz(i as f32 * 40.0, -30.0 - i as f32 * 40.0, 0.0);
        app.world_mut().spawn((Persistent, Bat(i), at));
    }
    let above = Transform::from_xyz(20.0, 100.0, 0.0);
    app.world_mut().spawn((Persistent, Bat(100), above));
    app.run_ticks(3);
    assert_eq!(bats(&mut app), [0, 1, 100]);
    assert_eq!(app.world().resource::<Sleepers>().count(), 18);
    app.world_mut().resource_mut::<Saves>().start("a", "A");
    save_now(app.world_mut()).unwrap();
    drop(app);

    let mut app = game(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    let new = self::hero(&mut app, 10.0);
    let _ = hero;
    app.run_ticks(40);
    assert_eq!(bats(&mut app), [0, 1, 100]);
    // Down, not only along.
    let mut at = app.world_mut().get_mut::<Transform>(new).unwrap();
    at.translation = Vec3::new(400.0, -430.0, 0.0);
    app.run_ticks(60);
    let now = bats(&mut app);
    assert!(
        now.contains(&10) && !now.contains(&0) && now.len() < 6,
        "{now:?}"
    );
    // The one that stood in the same column, but far above, sleeps.
    at_height(&mut app, new, -30.0);
    assert_eq!(bats(&mut app), Vec::<u32>::new());
}

fn at_height(app: &mut App, hero: Entity, y: f32) {
    let mut at = app.world_mut().get_mut::<Transform>(hero).unwrap();
    at.translation.y = y;
    app.run_ticks(60);
}

#[test]
fn liquid_is_saved_and_wets_only_its_own_level() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    // A map that is all in memory.
    let map = (
        Persistent,
        TileMap::new("m.tilemap.json"),
        Transform::IDENTITY,
    );
    let map = app.world_mut().spawn(map).id();
    let other = app.world_mut().spawn(Level::new("other")).id();
    let at = Transform::from_xyz(3.5, -3.5, 0.0);
    let floats = Floats::default();
    let duck = app.world_mut().spawn((floats, at)).id();
    let ghost = app.world_mut().spawn((floats, at, ChildOf(other))).id();
    app.run_ticks(2);
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    for i in 0..5 {
        for (x, y) in [(1, i), (5, i), (1 + i, 5)] {
            grid.set_tile(0, x, y, 1).unwrap();
        }
    }
    for x in 2..5 {
        grid.set_tile(0, x, 4, 2).unwrap();
        grid.set_tile(0, x, 3, 2).unwrap();
    }
    app.run_ticks(60);
    let depth = |app: &App, e| app.world().get::<InLiquid>(e).unwrap().depth;
    assert!(depth(&app, duck) > 0.5);
    assert_eq!(depth(&app, ghost), 0.0);
    app.world_mut().resource_mut::<Saves>().start("a", "A");
    save_now(app.world_mut()).unwrap();
    // The water goes away, and no tile changes.
    app.run_ticks(2);
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    for x in 2..5 {
        grid.set_liquid(x, 3, Liquid::NONE).unwrap();
    }
    save_now(app.world_mut()).unwrap();
    drop(app);
    let mut app = game(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    app.run_ticks(60);
    let world = app.world_mut();
    let grid = world.query::<&TileGrid>().single(world).unwrap();
    assert_eq!(grid.tile(0, 1, 2), 1);
    for x in 2..5 {
        assert_eq!(grid.liquid(x, 4).amount(), 1000);
        assert!(grid.liquid(x, 3).is_none());
    }
}
