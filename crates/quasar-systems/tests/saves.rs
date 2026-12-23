//! Saving, quitting and loading, and things that sleep with their ground.
use quasar_components::voxel::{VoxelViewer, VoxelWorld};
use quasar_components::{
    AssetRoot, ComponentsPlugin, GlobalTransform, InLevel, KeepsAwake, Level, Persistent, Resting,
    TileMap, Transform,
};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::{IVec3, Vec3};
use quasar_reflect::ReflectExt;
use quasar_runtime::{App, FixedTick, TimeSource, WindowState};
use quasar_scene::Scene;
use quasar_scene::ecs::SceneId;
use quasar_systems::saves::{
    GameLoaded, GameSaved, SaveFailed, Saves, SavesPlugin, Sleepers, Slots, load_now, save_now,
};
use quasar_systems::scenes::{Keep, SceneReady, Scenes, ScenesPlugin, open_now};
use quasar_systems::tilemap::{TileGrid, TileMapPlugin};
use quasar_systems::voxel::{VoxelPlugin, Voxels};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Health(u32);

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Locked;

/// Who a horse is ridden by.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Rider(GameUuid);

#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Quest {
    step: u32,
}

fn place(x: f32) -> Value {
    json!({"translation": [x, 0.0, 0.0]})
}

fn town() -> Scene {
    Scene::builder("town")
        .node("player", |n| {
            n.component("Transform", place(0.0))
                .component("Health", json!(10))
                .component("Persistent", json!(null))
        })
        .node("hat", |n| {
            n.parent("player").component("Transform", place(0.0))
        })
        .node("door", |n| {
            n.component("Transform", place(5.0))
                .component("Locked", json!(null))
                .component("Persistent", json!(null))
        })
        .node("crate", |n| {
            n.component("Transform", place(7.0))
                .component("Persistent", json!(null))
        })
        .node("rat", |n| {
            n.component("Transform", place(9.0))
                .component("Persistent", json!(null))
        })
        .node("wall", |n| n.component("Transform", place(3.0)))
        .build()
}

/// The game, as if it was just started.
fn game(saves: SavesPlugin) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, ScenesPlugin::default()))
        .register_component::<Health>()
        .register_component::<Locked>()
        .register_component::<Rider>()
        .init_resource::<Quest>()
        .add_plugins(saves.with_resource::<Quest>());
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    scenes.define("town", town());
    scenes.define("cellar", Scene::builder("cellar").build());
    app
}

fn saves(app: &mut App) -> Mut<'_, Saves> {
    app.world_mut().resource_mut::<Saves>()
}

/// What every node and every named entity has.
fn everything(app: &mut App) -> BTreeMap<String, Value> {
    let world = app.world_mut();
    let mut all = world.query::<(Entity, Option<&SceneId>, Option<&Name>)>();
    let all: Vec<_> = all
        .iter(world)
        .filter_map(|(e, id, name)| {
            let id = id.map(|i| i.0.clone());
            Some((e, id.or_else(|| Some(name?.as_str().to_owned()))?))
        })
        .collect();
    let name_of = |e: Entity| {
        let found = all.iter().find(|(other, _)| *other == e);
        found.map(|(_, n)| n.clone())
    };
    all.iter()
        .map(|(e, name)| {
            let components = quasar_reflect::reflect_entity(world, *e);
            let on = world.get::<ChildOf>(*e).map(|c| name_of(c.parent()));
            let value = json!({"has": components, "on": on.flatten()});
            (name.clone(), value)
        })
        .collect()
}

fn node(app: &mut App, id: &str) -> Option<Entity> {
    let world = app.world_mut();
    let mut all = world.query_filtered::<(Entity, &SceneId), Allow<Resting>>();
    all.iter(world).find(|(_, n)| n.0 == id).map(|(e, _)| e)
}

/// Changes about everything that can change in the town.
fn play(app: &mut App) {
    open_now(app.world_mut(), "town").unwrap();
    let [player, door, the_crate, rat] =
        ["player", "door", "crate", "rat"].map(|n| node(app, n).unwrap());
    let world = app.world_mut();
    world
        .entity_mut(player)
        .insert((Health(4), Transform::from_xyz(1.5, 0.25, -3.0)));
    world.entity_mut(door).remove::<Locked>();
    world
        .entity_mut(the_crate)
        .insert((ChildOf(player), Transform::from_xyz(0.0, 1.0, 0.0)));
    world.despawn(rat);
    world.resource_mut::<Quest>().step = 3;
    let id = *world.get::<GameUuid>(player).unwrap();
    let horse = world.spawn((
        Persistent,
        Name::new("horse"),
        Transform::from_xyz(20.0, 0.0, 0.0),
        Rider(id),
    ));
    let horse = horse.id();
    world.spawn((
        Name::new("saddle"),
        Transform::from_xyz(0.0, 1.5, 0.0),
        ChildOf(horse),
    ));
    world.spawn((Name::new("smoke"), Transform::IDENTITY));
}

#[test]
fn everything_is_as_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()));
    play(&mut app);
    saves(&mut app).start("a", "Anna");
    app.run_ticks(20);
    save_now(app.world_mut()).unwrap();
    let mut before = everything(&mut app);
    before.remove("smoke").unwrap();
    drop(app);

    let mut app = game(SavesPlugin::new(folder.path()));
    app.run_ticks(1);
    let list = saves(&mut app).list();
    assert_eq!(list[0].info.name, "Anna");
    assert_eq!(list[0].slot, "a");
    // In a game that is played already, with a player of its own.
    open_now(app.world_mut(), "town").unwrap();
    app.world_mut()
        .spawn((Persistent, Keep, Name::new("other")));
    let music = app.world_mut().spawn((Keep, Name::new("music"))).id();
    load_now(app.world_mut(), "a").unwrap();
    app.world_mut().despawn(music);
    assert_eq!(everything(&mut app), before);
    assert_eq!(app.world().resource::<Quest>().step, 3);
    let played = saves(&mut app).played();
    assert_eq!(
        played,
        app.world()
            .resource::<quasar_runtime::Clock>()
            .step_duration()
            * 20
    );

    // The horse still knows its rider.
    let world = app.world_mut();
    let rider = world.query::<&Rider>().single(world).unwrap().0;
    let rider = world.resource::<Uuids>().get(rider).unwrap();
    assert_eq!(world.get::<Health>(rider), Some(&Health(4)));
    // IDs go on where they were.
    let new = world.spawn(Persistent).id();
    world.flush();
    let ids: Vec<GameUuid> = world.query::<&GameUuid>().iter(world).copied().collect();
    let distinct: BTreeSet<_> = ids.iter().collect();
    assert_eq!(distinct.len(), ids.len());
    assert!(world.get::<GameUuid>(new).is_some());
}

#[test]
fn a_game_made_by_code_alone() {
    let folder = tempfile::tempdir().unwrap();
    let app = || {
        let mut app = App::new();
        app.add_plugins(ComponentsPlugin)
            .register_component::<Health>()
            .add_plugins(SavesPlugin::new(folder.path()));
        app
    };
    let mut first = app();
    let level = first.world_mut().spawn((Persistent, Level::new("moon")));
    let level = level.id();
    for i in 0..300 {
        let rock = (
            Persistent,
            Health(i),
            Transform::from_xyz(i as f32, 0.0, 0.0),
        );
        first.world_mut().spawn((rock, ChildOf(level)));
    }
    saves(&mut first).start("b", "B");
    saves(&mut first).save();
    first.run_ticks(1);
    let mut second = app();
    saves(&mut second).load("b");
    second.run_ticks(2);
    let world = second.world_mut();
    let mut rocks = world.query::<(&Health, &InLevel)>();
    let healths: BTreeSet<u32> = rocks.iter(world).map(|(h, _)| h.0).collect();
    assert_eq!(healths.len(), 300);
    let level = world.query_filtered::<Entity, With<Level>>().single(world);
    let level = InLevel::new(level.unwrap());
    assert!(rocks.iter(world).all(|(_, l)| *l == level));
}

#[test]
fn a_save_of_an_older_version() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()));
    play(&mut app);
    saves(&mut app).start("a", "Anna");
    save_now(app.world_mut()).unwrap();
    drop(app);

    // Since then health is counted in tenths, the game has no locks, and a
    // quest begins at 1.
    let plugin = SavesPlugin::new(folder.path())
        .with_version(2)
        .upgrade_entities(1, |c| {
            if let Some(h) = c.get_mut("Health") {
                *h = json!(h.as_u64().unwrap() + 1);
            }
        })
        .upgrade_entities(0, |c| {
            if let Some(h) = c.get_mut("Health") {
                *h = json!(h.as_u64().unwrap() * 10);
            }
            if let Some(old) = c.remove("Rider") {
                c.insert("Tamer".into(), old);
            }
        })
        .upgrade_resources(0, |r| r.get_mut("Quest").unwrap()["step"] = json!(4));
    let mut app = game(plugin);
    app.run_ticks(1);
    saves(&mut app).load("a");
    let mut loaded = Vec::new();
    for _ in 0..3 {
        app.run_ticks(1);
        let messages = app.world().resource::<Messages<GameLoaded>>();
        loaded.extend(messages.iter_current_update_messages().cloned());
    }
    let player = node(&mut app, "player").unwrap();
    assert_eq!(app.world().get::<Health>(player), Some(&Health(41)));
    assert_eq!(app.world().resource::<Quest>().step, 4);
    // What the game doesn't know is left out, and it says so.
    assert_eq!(loaded.len(), 1, "{loaded:?}");
    assert!(loaded[0].problems[0].contains("Tamer"), "{loaded:?}");

    // The game that wrote it can't read what this one writes.
    save_now(app.world_mut()).unwrap();
    let mut old = game(SavesPlugin::new(folder.path()));
    let e = load_now(old.world_mut(), "a").unwrap_err();
    assert!(e.contains("newer version"), "{e}");
}

#[test]
fn autosave_copies_and_a_damaged_save() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()).keeping(2));
    app.set_clock(quasar_runtime::Clock::new(10.0, 8));
    saves(&mut app).autosave = Some(Duration::from_secs(1));
    app.run_ticks(15);
    assert!(saves(&mut app).list().is_empty(), "no game is played");
    app.world_mut()
        .spawn((Persistent, Health(1), Name::new("it")));
    saves(&mut app).start("a", "A");
    app.add_systems(FixedTick, |mut all: Query<&mut Health>| {
        all.iter_mut().for_each(|mut h| h.0 += 1);
    });
    app.run_ticks(35);
    let slots = saves(&mut app).slots().clone();
    let copies = slots.copies("a").unwrap();
    assert_eq!(copies.iter().map(|c| c.copy).collect::<Vec<_>>(), [3, 2]);
    assert!(copies[0].info.auto);
    let health = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Health>().single(world).unwrap().0
    };

    std::fs::write(copies[0].path.join("world.json"), "{").unwrap();
    load_now(app.world_mut(), "a").unwrap();
    assert_eq!(health(&mut app), 21);
    let loaded = app.world().resource::<Messages<GameLoaded>>();
    assert!(
        loaded
            .iter_current_update_messages()
            .next()
            .unwrap()
            .is_older
    );
    std::fs::write(copies[1].path.join("world.json"), "{").unwrap();
    assert!(load_now(app.world_mut(), "a").is_err());
    // It goes on as it was.
    assert_eq!(health(&mut app), 21);
    assert!(load_now(app.world_mut(), "nothing").is_err());
    saves(&mut app).leave();
    assert!(save_now(app.world_mut()).is_err());
}

/// Two worlds that the game keeps in folders of its own, each with its saves
/// in a folder inside.
#[test]
fn the_game_chooses_the_folder() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path().join("unused")));
    let health = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Health>().single(world).unwrap().0
    };
    let it = app.world_mut().spawn((Persistent, Health(1))).id();
    for (world, now) in [("north", 1), ("south", 2)] {
        let world = folder.path().join(world);
        std::fs::create_dir(&world).unwrap();
        std::fs::write(world.join("map.dat"), "the game's own").unwrap();
        app.world_mut().get_mut::<Health>(it).unwrap().0 = now;
        saves(&mut app).set_slots(&world);
        assert_eq!(saves(&mut app).slot(), None);
        saves(&mut app).start("things", "Things");
        save_now(app.world_mut()).unwrap();
        assert!(world.join("things/000001/world.json").exists());
    }
    for (world, was) in [("north", 1), ("south", 2)] {
        let world = folder.path().join(world);
        saves(&mut app).set_slots(&world);
        assert_eq!(saves(&mut app).list().len(), 1);
        load_now(app.world_mut(), "things").unwrap();
        assert_eq!(health(&mut app), was);
        saves(&mut app).leave();
        saves(&mut app).slots().delete("things").unwrap();
        assert_eq!(std::fs::read_dir(&world).unwrap().count(), 1);
    }
    assert!(!folder.path().join("unused").exists());
}

/// A world that is saved where it is, beside files of the game's own.
#[test]
fn a_big_world_in_place() {
    let folder = tempfile::tempdir().unwrap();
    let slots = Slots::new(folder.path()).in_place(".quasar");
    let mut app = sea(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    saves(&mut app).set_slots(slots.clone());
    look_from(&mut app, 0.0);
    saves(&mut app).start("a", "A");
    saves(&mut app).picture = Some(b"a picture".to_vec());
    let own = folder.path().join("a/level.dat");
    std::fs::create_dir(own.parent().unwrap()).unwrap();
    std::fs::write(&own, "mine").unwrap();
    launch(&mut app, "ann", 0.0);
    save_now(app.world_mut()).unwrap();
    // It is saved asleep, and wakes from the files.
    look_from(&mut app, 3000.0);
    assert!(ships(&mut app).is_empty());
    save_now(app.world_mut()).unwrap();
    save_now(app.world_mut()).unwrap();
    look_from(&mut app, 0.0);
    let ann = ships(&mut app)["ann"];
    let mut blocks = app.world_mut().get_mut::<Voxels>(ann).unwrap();
    blocks.set(IVec3::new(39, 3, 3), "grass").unwrap();
    save_now(app.world_mut()).unwrap();

    let mut app = sea(folder.path());
    saves(&mut app).set_slots(slots);
    load_now(app.world_mut(), "a").unwrap();
    look_from(&mut app, 0.0);
    let ann = ships(&mut app)["ann"];
    assert_eq!(hull(&app, ann).name(IVec3::new(39, 2, 3)), "stone");
    assert_eq!(hull(&app, ann).name(IVec3::new(39, 3, 3)), "grass");
    let saves = saves(&mut app);
    assert_eq!(saves.picture.as_deref(), Some(&b"a picture"[..]));
    assert!(saves.list()[0].picture().is_some());
    assert_eq!(std::fs::read(own).unwrap(), b"mine");
}

/// Quitting right after asking for a save, which is still being written.
#[test]
fn quitting_waits_for_the_save() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()));
    saves(&mut app).background = Some(true);
    for i in 0..3000 {
        app.world_mut().spawn((Persistent, Health(i)));
    }
    saves(&mut app).start("a", "A");
    saves(&mut app).save();
    app.run_ticks(1);
    app.shutdown();
    assert!(!saves(&mut app).is_saving());
    let mut app = game(SavesPlugin::new(folder.path()));
    load_now(app.world_mut(), "a").unwrap();
    let count = app.world_mut().query::<&Health>().iter(app.world()).count();
    assert_eq!(count, 3000);
}

/// With a window the save waits for a picture first, or for the end of the
/// tick.
#[test]
fn quitting_does_a_save_that_was_only_asked_for() {
    for wants_picture in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let mut app = game(SavesPlugin::new(folder.path()));
        app.world_mut().spawn((Persistent, Health(3)));
        let mut saves = self::saves(&mut app);
        saves.background = Some(true);
        saves.start("a", "A");
        if wants_picture {
            saves.picture_wanted();
        }
        saves.save();
        if wants_picture {
            app.run_ticks(1);
        }
        app.shutdown();
        assert!(!self::saves(&mut app).is_saving());
        assert_eq!(app.world().resource::<Messages<GameSaved>>().len(), 1);
        assert_eq!(self::saves(&mut app).list().len(), 1);
    }
}

/// Who joined has only a part of the game, which is not for their own slot.
#[cfg(feature = "multiplayer")]
#[test]
fn who_joined_does_not_save() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()));
    saves(&mut app).start("a", "A");
    app.insert_resource(quasar_runtime::Role::Client);
    assert!(save_now(app.world_mut()).is_err());
    saves(&mut app).save();
    app.shutdown();
    assert!(saves(&mut app).list().is_empty());
}

/// A game with the scene `land`, whose rock has moved, saved as `a`; and the
/// scenes `slow` and `menu`.
fn with_a_moved_rock(folder: &Path) -> App {
    let mut app = game(SavesPlugin::new(folder));
    for name in ["land", "slow", "menu"] {
        let scene = Scene::builder(name)
            .node(&format!("rock of {name}"), |n| {
                n.component("Transform", place(1.0))
                    .component("Persistent", json!(null))
            })
            .build();
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.define(name, scene);
    }
    open_now(app.world_mut(), "land").unwrap();
    *rock(&mut app, "land").unwrap() = Transform::from_xyz(8.0, 0.0, 0.0);
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    app
}

fn rock<'a>(app: &'a mut App, scene: &str) -> Option<Mut<'a, Transform>> {
    let rock = node(app, &format!("rock of {scene}"))?;
    app.world_mut().get_mut(rock)
}

/// The scene that settles is about to go: the save is for the next one.
#[test]
fn loading_while_another_scene_settles() {
    for at_once in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let mut app = with_a_moved_rock(folder.path());
        app.add_systems(FixedTick, |mut scenes: ResMut<Scenes>| {
            // Nobody ever finishes this one.
            if scenes.is_settling() && scenes.next() == Some("slow") {
                scenes.wait_for("the ground", 0, 1);
            }
        });
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.open("slow");
        app.run_ticks(3);
        assert!(app.world().resource::<Scenes>().is_settling());
        if at_once {
            load_now(app.world_mut(), "a").unwrap();
        } else {
            saves(&mut app).load("a");
            app.run_ticks(1);
            // Impatient, and the first load settles.
            saves(&mut app).load("a");
        }
        app.run_ticks(5);
        assert!(!saves(&mut app).is_loading());
        assert_eq!(saves(&mut app).problem(), None);
        assert!(rock(&mut app, "slow").is_none());
        assert_eq!(rock(&mut app, "land").unwrap().translation.x, 8.0);
        save_now(app.world_mut()).unwrap();
        load_now(app.world_mut(), "a").unwrap();
        assert_eq!(rock(&mut app, "land").unwrap().translation.x, 8.0);
    }
}

/// Back to the menu while the save is on its way.
#[test]
fn another_scene_calls_off_a_load() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = with_a_moved_rock(folder.path());
    app.world_mut().resource_mut::<Scenes>().background = Some(true);
    saves(&mut app).load("a");
    app.run_ticks(1);
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    assert_eq!(scenes.next(), Some("land"));
    assert!(!scenes.is_settling());
    scenes.open("menu");
    app.run_ticks(5);
    assert!(!saves(&mut app).is_loading());
    assert!(saves(&mut app).problem().is_some());
    let failed = app.world().resource::<Messages<SaveFailed>>();
    assert_eq!(failed.len(), 1);
    assert_eq!(rock(&mut app, "menu").unwrap().translation.x, 1.0);
}

/// A game without scenes, loaded from one that has them.
#[test]
fn a_save_without_scenes_has_none() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()));
    app.world_mut().spawn((Persistent, Health(1)));
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    open_now(app.world_mut(), "town").unwrap();
    load_now(app.world_mut(), "a").unwrap();
    assert_eq!(app.world().resource::<Scenes>().names().count(), 0);
}

/// A disk that can't be written to: the game goes on, and the next save has
/// everything.
#[test]
fn a_save_that_fails_loses_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let blocked = folder.path().join("saves");
    std::fs::write(&blocked, "in the way").unwrap();
    let mut app = game(SavesPlugin::new(&blocked));
    app.world_mut().spawn((Persistent, Health(5)));
    saves(&mut app).start("a", "A");
    saves(&mut app).save();
    app.run_ticks(1);
    let failed = app.world().resource::<Messages<SaveFailed>>();
    assert_eq!(failed.len(), 1);
    std::fs::remove_file(&blocked).unwrap();
    save_now(app.world_mut()).unwrap();
    assert_eq!(app.world().resource::<Messages<GameSaved>>().len(), 1);
    load_now(app.world_mut(), "a").unwrap();
}

const BLOCKS: &str = "[[block]]\nname = \"grass\"\ncolor = \"#50a040\"\n\
    [[block]]\nname = \"stone\"\ncolor = \"#808080\"\n";

/// A game with ground that loads around the viewers.
fn big_game(folder: &Path) -> App {
    std::fs::write(folder.join("blocks.toml"), BLOCKS).unwrap();
    let mut app = game(SavesPlugin::new(folder.join("saves")));
    app.insert_resource(AssetRoot::folder(folder))
        .add_plugins((VoxelPlugin, TileMapPlugin));
    let ground = VoxelWorld {
        blocks: "blocks.toml".into(),
        terrain: "flat".into(),
        distance: 3,
        bottom: -16,
        height: 32,
        ..VoxelWorld::default()
    };
    let land = Scene::builder("land")
        .node("ground", |n| {
            n.component("Transform", place(0.0))
                .with("VoxelWorld", &ground)
        })
        .build();
    app.world_mut()
        .resource_mut::<Scenes>()
        .define("land", land);
    app
}

fn voxels(app: &mut App) -> Mut<'_, Voxels> {
    let world = app.world_mut();
    world.query::<&mut Voxels>().single_mut(world).unwrap()
}

#[test]
fn blocks_and_tiles_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let map = json!({
        "type": "map", "version": "1.10", "orientation": "orthogonal",
        "renderorder": "right-down", "width": 4, "height": 4,
        "tilewidth": 8, "tileheight": 8, "infinite": false,
        "nextlayerid": 2, "nextobjectid": 1,
        "layers": [{"type": "tilelayer", "id": 1, "name": "ground", "x": 0, "y": 0,
            "width": 4, "height": 4, "opacity": 1, "visible": true, "data": vec![1; 16]}],
        "tilesets": [{"firstgid": 1, "name": "t", "tilewidth": 8, "tileheight": 8,
            "tilecount": 4, "columns": 2, "image": "t.png", "imagewidth": 16,
            "imageheight": 16}],
    });
    std::fs::write(folder.path().join("map.tmj"), map.to_string()).unwrap();
    let mut app = big_game(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    let map = TileMap {
        map: "map.tmj".into(),
        ..TileMap::default()
    };
    app.world_mut()
        .spawn((Persistent, Transform::IDENTITY, map));
    let eye = app
        .world_mut()
        .spawn((VoxelViewer::default(), Transform::IDENTITY));
    let eye = eye.id();
    app.run_ticks(2);
    let near = IVec3::new(3, 4, 3);
    let far = IVec3::new(1000, 5, -700);
    let set = |app: &mut App, cell, block| voxels(app).set(cell, block).unwrap();
    set(&mut app, near, "stone");
    set(&mut app, far, "stone");
    let tiles = |app: &mut App, change: Option<u32>| {
        let world = app.world_mut();
        let mut grid = world.query::<&mut TileGrid>().single_mut(world).unwrap();
        if let Some(gid) = change {
            grid.set_tile(0, 2, 1, gid).unwrap();
        }
        grid.tile(0, 2, 1)
    };
    tiles(&mut app, Some(3));
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    let files = |app: &mut App| -> Vec<String> {
        let saved = saves(app).slots().newest("a").unwrap().unwrap();
        saved.info.files.keys().cloned().collect()
    };
    let all = [
        "blocks/land~ground/0.0.json",
        "blocks/land~ground/3.-3.json",
        "tiles/1.json",
        "world.json",
    ];
    assert_eq!(files(&mut app), all);

    // Only what is new is written; the rest goes on from the last save.
    set(&mut app, near, "air");
    set(&mut app, near + IVec3::Y, "stone");
    save_now(app.world_mut()).unwrap();
    assert_eq!(files(&mut app), all);
    drop(app);

    let mut app = big_game(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    app.world_mut()
        .spawn((VoxelViewer::default(), Transform::IDENTITY));
    app.run_ticks(2);
    let _ = eye;
    assert_eq!(voxels(&mut app).name(near), "air");
    assert_eq!(voxels(&mut app).name(near + IVec3::Y), "stone");
    assert_eq!(voxels(&mut app).name(far), "stone");
    assert_eq!(tiles(&mut app, None), 3);

    // Another world under the same names starts without all that.
    open_now(app.world_mut(), "land").unwrap();
    app.run_ticks(2);
    assert_eq!(voxels(&mut app).name(near + IVec3::Y), "air");
    saves(&mut app).start("b", "B");
    save_now(app.world_mut()).unwrap();
    let saved = saves(&mut app).slots().newest("b").unwrap().unwrap();
    assert_eq!(saved.info.files.keys().collect::<Vec<_>>(), ["world.json"]);
}

/// The level starts again while the last save is written: what was built in
/// it before is no part of it.
#[test]
fn a_world_that_is_opened_again_during_a_save_is_new() {
    for closes_only_one in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let mut app = big_game(folder.path());
        app.world_mut().resource_mut::<Scenes>().add("land");
        app.run_ticks(2);
        let eye = (VoxelViewer::default(), Transform::IDENTITY, Keep);
        app.world_mut().spawn(eye);
        app.run_ticks(2);
        let cell = IVec3::new(3, 4, 3);
        voxels(&mut app).set(cell, "stone").unwrap();
        saves(&mut app).start("a", "A");
        saves(&mut app).background = Some(true);
        saves(&mut app).save();
        app.run_ticks(1);
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        if closes_only_one {
            scenes.close("land");
            scenes.add("land");
        } else {
            scenes.open("land");
        }
        assert!(saves(&mut app).is_saving());
        while saves(&mut app).is_saving() {
            app.run_ticks(1);
        }
        assert_eq!(block_files(&mut app, "a").len(), 1);
        saves(&mut app).background = None;
        app.run_ticks(3);
        assert_eq!(voxels(&mut app).name(cell), "air");
        save_now(app.world_mut()).unwrap();
        assert!(block_files(&mut app, "a").is_empty());
    }
}

/// A level that rests has blocks too, whether it ran or not.
#[test]
fn blocks_of_a_level_that_rests_are_saved() {
    let folder = tempfile::tempdir().unwrap();
    let start = || {
        let mut app = big_game(folder.path());
        let deep = Level {
            rests: true,
            ..Level::new("deep")
        };
        let ground = VoxelWorld {
            blocks: "blocks.toml".into(),
            terrain: "flat".into(),
            distance: 2,
            bottom: -16,
            height: 32,
            ..VoxelWorld::default()
        };
        let scene = Scene::builder("deep")
            .node("deep", |n| {
                n.component("Transform", place(0.0)).with("Level", &deep)
            })
            .node("rock", |n| {
                n.parent("deep")
                    .component("Transform", place(0.0))
                    .with("VoxelWorld", &ground)
            })
            .build();
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.define("deep", scene);
        app
    };
    let visit = |app: &mut App| {
        let deep = node(app, "deep").unwrap();
        let eye = (VoxelViewer::default(), Transform::IDENTITY, ChildOf(deep));
        let eye = app.world_mut().spawn(eye).id();
        app.run_ticks(3);
        eye
    };
    let rock = |app: &mut App| node(app, "rock").unwrap();
    let cell = IVec3::new(3, 4, 3);
    let has_rock = |app: &App| {
        let saves = app.world().resource::<Saves>();
        let saved = saves.slots().newest("a").unwrap().unwrap();
        saved.info.files.contains_key("blocks/deep~rock/0.0.json")
    };

    let mut app = start();
    open_now(app.world_mut(), "deep").unwrap();
    let eye = visit(&mut app);
    let entity = rock(&mut app);
    let mut voxels = app.world_mut().get_mut::<Voxels>(entity).unwrap();
    voxels.set(cell, "stone").unwrap();
    app.world_mut().despawn(eye);
    app.run_ticks(3);
    assert!(app.world().get::<Resting>(entity).is_some());
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    assert!(has_rock(&app));
    drop(app);

    // Nobody goes there, but the game is saved.
    let mut app = start();
    load_now(app.world_mut(), "a").unwrap();
    app.run_ticks(3);
    save_now(app.world_mut()).unwrap();
    assert!(has_rock(&app));
    drop(app);

    let mut app = start();
    load_now(app.world_mut(), "a").unwrap();
    visit(&mut app);
    let entity = rock(&mut app);
    let voxels = app.world().get::<Voxels>(entity).unwrap();
    assert_eq!(voxels.name(cell), "stone");
}

/// Walks to and fro, at random but always the same.
#[derive(Component, Clone, Debug, Serialize, Deserialize)]
struct Cow {
    number: u32,
    random: u32,
}

fn walk(mut cows: Query<(&mut Cow, &mut Transform)>) {
    for (mut cow, mut at) in &mut cows {
        cow.random ^= cow.random << 13;
        cow.random ^= cow.random >> 17;
        cow.random ^= cow.random << 5;
        let way = std::f32::consts::TAU * (cow.random >> 8) as f32 / (1 << 24) as f32;
        at.translation += Vec3::new(way.cos(), 0.0, way.sin()) * 3.0;
    }
}

/// The numbers of all cows that are awake.
fn cows(app: &mut App) -> Vec<u32> {
    let world = app.world_mut();
    let mut all: Vec<u32> = world
        .query::<&Cow>()
        .iter(world)
        .map(|c| c.number)
        .collect();
    all.sort_unstable();
    all
}

fn pasture(folder: &Path) -> App {
    let mut app = big_game(folder);
    app.register_component::<Cow>().add_systems(FixedTick, walk);
    app
}

/// Thousands of cows over ground that comes and goes, with saves and new
/// starts in between: never one more, never one less.
#[test]
fn the_herd_stays_the_same() {
    const COWS: u32 = 3000;
    let folder = tempfile::tempdir().unwrap();
    let mut app = pasture(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    for number in 0..COWS {
        let at = Transform::from_xyz((number % 60) as f32 * 5.0, 1.0, (number / 60) as f32 * 5.0);
        let cow = Cow {
            number,
            random: number + 1,
        };
        let cow = app.world_mut().spawn((Persistent, cow, at)).id();
        if number % 10 == 0 {
            let bell = (Name::new("bell"), Transform::IDENTITY, ChildOf(cow));
            app.world_mut().spawn(bell);
        }
    }
    let spawn_eye = |app: &mut App| {
        let eye = (VoxelViewer::default(), Transform::IDENTITY);
        app.world_mut().spawn(eye).id()
    };
    let mut eye = spawn_eye(&mut app);
    saves(&mut app).start("a", "A");
    let mut most = 0;
    let mut woken = 0;
    for tick in 0..600 {
        let along = tick as f32 / 600.0 * std::f32::consts::TAU;
        let at = Vec3::new(
            150.0 - 150.0 * (2.0 * along).cos(),
            0.0,
            125.0 - 125.0 * along.cos(),
        );
        *app.world_mut().get_mut::<Transform>(eye).unwrap() = Transform::from_translation(at);
        app.run_ticks(1);
        let awake = cows(&mut app).len();
        most = most.max(awake);
        woken += usize::from(awake > 0);
        if tick % 97 == 50 {
            // While it is written, the world goes on.
            saves(&mut app).background = Some(true);
            saves(&mut app).save();
        }
        if tick % 150 == 149 {
            saves(&mut app).background = None;
            save_now(app.world_mut()).unwrap();
            app = pasture(folder.path());
            load_now(app.world_mut(), "a").unwrap();
            assert!(cows(&mut app).is_empty(), "all sleep at first");
            eye = spawn_eye(&mut app);
        }
    }
    assert!(
        woken > 500 && most > 200 && most < COWS as usize,
        "{woken} {most}"
    );
    // Far away from everything, all sleep; then the whole land is there.
    let far = Transform::from_xyz(90_000.0, 0.0, 0.0);
    *app.world_mut().get_mut::<Transform>(eye).unwrap() = far;
    app.run_ticks(2);
    assert!(cows(&mut app).is_empty());
    let world = app.world_mut();
    let mut land = world.query::<&mut VoxelWorld>().single_mut(world).unwrap();
    land.distance = 40;
    let middle = Transform::from_xyz(150.0, 0.0, 125.0);
    *app.world_mut().get_mut::<Transform>(eye).unwrap() = middle;
    app.world_mut().resource_mut::<Sleepers>().wake_at_once = 1000;
    app.run_ticks(8);
    assert_eq!(app.world().resource::<Sleepers>().count(), 0);
    let all: Vec<u32> = (0..COWS).collect();
    assert!(cows(&mut app) == all, "{} cows", cows(&mut app).len());
    let world = app.world_mut();
    let mut bells = world.query::<(&Name, &ChildOf)>();
    let bells = bells
        .iter(world)
        .filter(|(n, _)| n.as_str() == "bell")
        .count();
    assert_eq!(bells, COWS as usize / 10);
}

/// A ship is there with all its blocks, or asleep with all of them.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Captain(String);

fn sea(folder: &Path) -> App {
    let mut app = big_game(folder);
    app.register_component::<Captain>();
    app
}

fn launch(app: &mut App, captain: &str, x: f32) -> Entity {
    let ship = (
        VoxelWorld::grid("blocks.toml"),
        Transform::from_xyz(x, 9.0, 0.5),
        Captain(captain.into()),
        Persistent,
    );
    let ship = app.world_mut().spawn(ship).id();
    quasar_systems::voxel::load_now(app.world_mut());
    let mut blocks = app.world_mut().get_mut::<Voxels>(ship).unwrap();
    blocks
        .fill(IVec3::ZERO, IVec3::new(39, 2, 3), "stone")
        .unwrap();
    ship
}

/// The captains whose ships are awake, with the entity.
fn ships(app: &mut App) -> BTreeMap<String, Entity> {
    let world = app.world_mut();
    let mut all = world.query::<(Entity, &Captain)>();
    all.iter(world).map(|(e, c)| (c.0.clone(), e)).collect()
}

fn hull(app: &App, ship: Entity) -> &Voxels {
    app.world()
        .get::<Voxels>(ship)
        .expect("a ship has its blocks")
}

fn look_from(app: &mut App, x: f32) {
    let world = app.world_mut();
    let mut eyes = world.query_filtered::<&mut Transform, With<VoxelViewer>>();
    if let Ok(mut eye) = eyes.single_mut(world) {
        eye.translation.x = x;
    } else {
        world.spawn((VoxelViewer::default(), Transform::from_xyz(x, 0.0, 0.0)));
    }
    app.run_ticks(3);
}

fn block_files(app: &mut App, slot: &str) -> BTreeSet<String> {
    let saved = saves(app).slots().newest(slot).unwrap().unwrap();
    let files = saved.info.files.into_keys();
    files.filter(|f| f.starts_with("blocks/")).collect()
}

#[test]
fn ships_sleep_with_their_blocks() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = sea(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    look_from(&mut app, 0.0);
    let ann = launch(&mut app, "ann", 0.0);
    launch(&mut app, "bob", 1000.0);
    let id = *app.world().get::<GameUuid>(ann).unwrap();
    app.run_ticks(2);
    // Nobody is near Bob's.
    assert_eq!(ships(&mut app).into_keys().collect::<Vec<_>>(), ["ann"]);
    assert_eq!(app.world().resource::<Sleepers>().count(), 1);

    // From memory, before anything was saved.
    look_from(&mut app, 1000.0);
    let bob = ships(&mut app)["bob"];
    assert_eq!(hull(&app, bob).name(IVec3::new(39, 2, 3)), "stone");
    let mut blocks = app.world_mut().get_mut::<Voxels>(bob).unwrap();
    blocks.set(IVec3::new(39, 3, 3), "grass").unwrap();
    // All but its bow is out of sight.
    look_from(&mut app, 1000.0 + 39.0 + 50.0);
    assert_eq!(ships(&mut app).into_keys().collect::<Vec<_>>(), ["bob"]);
    look_from(&mut app, 0.0);
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    let first = block_files(&mut app, "a");
    // The ships reach over three columns of chunks, which share a file.
    assert_eq!(first.len(), 2, "{first:?}");

    // From the file of the last save.
    look_from(&mut app, 1000.0);
    let bob = ships(&mut app)["bob"];
    assert_eq!(hull(&app, bob).name(IVec3::new(39, 3, 3)), "grass");
    let mut blocks = app.world_mut().get_mut::<Voxels>(bob).unwrap();
    blocks.remove(IVec3::new(39, 3, 3));
    save_now(app.world_mut()).unwrap();
    assert_eq!(block_files(&mut app, "a"), first);

    // In the next run, wherever one looks.
    let mut app = sea(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    look_from(&mut app, 0.0);
    let ann = ships(&mut app)["ann"];
    assert_eq!(*app.world().get::<GameUuid>(ann).unwrap(), id);
    assert_eq!(hull(&app, ann).name(IVec3::new(39, 2, 3)), "stone");
    assert_eq!(
        app.world().get::<Transform>(ann).unwrap().translation.x,
        0.0
    );
    // Bob's stays where it is, in another slot too.
    saves(&mut app).go_on_in("b", "B");
    save_now(app.world_mut()).unwrap();
    assert_eq!(block_files(&mut app, "b"), first);
    // A ship that is gone leaves nothing behind.
    app.world_mut().despawn(ann);
    save_now(app.world_mut()).unwrap();
    assert_eq!(block_files(&mut app, "b").len(), 1);

    let mut app = sea(folder.path());
    load_now(app.world_mut(), "b").unwrap();
    look_from(&mut app, 0.0);
    assert!(ships(&mut app).is_empty());
    look_from(&mut app, 1000.0);
    let bob = ships(&mut app)["bob"];
    assert_eq!(hull(&app, bob).name(IVec3::new(39, 3, 3)), "air");
    assert_eq!(hull(&app, bob).name(IVec3::new(0, 0, 0)), "stone");
    assert!(app.world().resource::<Sleepers>().problems().is_empty());
}

/// A ship flies on over land that loads and unloads, with saves in the
/// background, new starts and other blocks all the time.
#[test]
fn a_ship_on_a_long_way() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = sea(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    look_from(&mut app, 0.0);
    launch(&mut app, "ann", 0.0);
    launch(&mut app, "bob", 300.0);
    saves(&mut app).start("a", "A");
    let mut marks: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    for round in 0..40 {
        let x = [0.0, 300.0, 640.0, 300.0][round % 4];
        look_from(&mut app, x);
        // Its file may still be read in the background.
        let there = [Some("ann"), Some("bob"), None, Some("bob")][round % 4];
        let slept = Instant::now();
        while there.is_some_and(|name| !ships(&mut app).contains_key(name)) {
            assert!(
                slept.elapsed() < Duration::from_secs(20),
                "{there:?} sleeps on"
            );
            std::thread::sleep(Duration::from_millis(2));
            app.run_ticks(1);
        }
        let awake = ships(&mut app);
        assert_eq!(
            awake.len(),
            usize::from(there.is_some()),
            "{awake:?} from {x}"
        );
        for (name, ship) in awake {
            let marks = marks.entry(name).or_default();
            let blocks = app.world_mut().get_mut::<Voxels>(ship);
            let mut blocks = blocks.expect("a ship has its blocks");
            for mark in &*marks {
                assert_eq!(blocks.name(IVec3::new(*mark, 5, 1)), "grass");
            }
            let cell = IVec3::new(round as i32, 5, 1);
            assert_eq!(blocks.name(cell), "air");
            blocks.set(cell, "grass").unwrap();
            marks.push(cell.x);
        }
        if round % 3 == 1 {
            saves(&mut app).background = Some(true);
            saves(&mut app).save();
        }
        if round % 7 == 6 {
            saves(&mut app).background = None;
            save_now(app.world_mut()).unwrap();
            app = sea(folder.path());
            load_now(app.world_mut(), "a").unwrap();
        }
    }
    assert_eq!(marks["ann"].len(), 10);
    assert_eq!(marks["bob"].len(), 20);
}

/// What can't be read is left out and told, and it is not lost.
#[test]
fn a_damaged_ship_sleeps_on() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = sea(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    look_from(&mut app, 0.0);
    launch(&mut app, "ann", 0.0);
    launch(&mut app, "bob", 50.0);
    let bob = ships(&mut app)["bob"];
    let mut blocks = app.world_mut().get_mut::<Voxels>(bob).unwrap();
    blocks.set(IVec3::new(0, 7, 0), "grass").unwrap();
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();

    // The next version of the game has no grass.
    let stone = "[[block]]\nname = \"stone\"\ncolor = \"#808080\"\n";
    let mut app = sea(folder.path());
    std::fs::write(folder.path().join("blocks.toml"), stone).unwrap();
    load_now(app.world_mut(), "a").unwrap();
    look_from(&mut app, 0.0);
    assert_eq!(ships(&mut app).into_keys().collect::<Vec<_>>(), ["ann"]);
    let sleepers = app.world().resource::<Sleepers>();
    assert_eq!((sleepers.count(), sleepers.problems().len()), (1, 1));
    assert!(sleepers.problems()[0].contains("grass"));
    save_now(app.world_mut()).unwrap();

    // The one after has it again.
    let mut app = sea(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    look_from(&mut app, 0.0);
    let bob = ships(&mut app)["bob"];
    assert_eq!(hull(&app, bob).name(IVec3::new(0, 7, 0)), "grass");
}

/// In a game without ground that loads, and as a part of something else.
#[test]
fn ships_of_a_small_game() {
    let folder = tempfile::tempdir().unwrap();
    let start = || {
        let mut app = sea(folder.path());
        let empty = Scene::builder("empty").build();
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.define("empty", empty);
        app
    };
    let mut app = start();
    open_now(app.world_mut(), "empty").unwrap();
    let ann = launch(&mut app, "ann", 5000.0);
    let turret = launch(&mut app, "turret", 0.0);
    let mut part = app.world_mut().entity_mut(turret);
    part.remove::<(Persistent, GameUuid)>().insert(ChildOf(ann));
    app.run_ticks(2);
    // It breaks in two, and both are kept.
    let bow: Vec<IVec3> = (0..12).map(|i| IVec3::new(39, i % 3, i / 3)).collect();
    let bow = quasar_systems::voxel::split_off(app.world_mut(), ann, &bow).unwrap();
    app.world_mut().flush();
    assert!(app.world().get::<Persistent>(bow).is_some());
    assert_eq!(ships(&mut app).len(), 2);
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    assert_eq!(block_files(&mut app, "a").len(), 3);

    let mut app = start();
    load_now(app.world_mut(), "a").unwrap();
    let (ann, turret) = (ships(&mut app)["ann"], ships(&mut app)["turret"]);
    // Before the first tick, so that no body falls through anything.
    assert_eq!(hull(&app, ann).name(IVec3::new(38, 0, 0)), "stone");
    assert_eq!(hull(&app, ann).name(IVec3::new(39, 0, 0)), "air");
    assert_eq!(hull(&app, turret).name(IVec3::new(39, 0, 0)), "stone");
    let world = app.world_mut();
    let mut all = world.query_filtered::<&Voxels, (Without<Captain>, With<Persistent>)>();
    let bow = all.single(world).unwrap();
    assert_eq!(bow.name(IVec3::new(39, 2, 3)), "stone");
}

/// A ship is no ground: beside it things sleep as they do without it.
#[test]
fn things_sleep_beside_a_ship() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = pasture(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    let world = app.world_mut();
    world.spawn((VoxelWorld::grid("blocks.toml"), Transform::IDENTITY));
    world.spawn((VoxelViewer::default(), Transform::IDENTITY));
    for (number, x) in [(0, 0.0), (1, 1000.0)] {
        let cow = Cow { number, random: 1 };
        world.spawn((Persistent, cow, Transform::from_xyz(x, 1.0, 0.0)));
    }
    app.run_ticks(3);
    assert_eq!(cows(&mut app), [0]);
}

/// The rider goes on alone and finds the horse again.
#[test]
fn links_outlast_sleep() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = big_game(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    let world = app.world_mut();
    let rider = (Persistent, VoxelViewer::default(), Transform::IDENTITY);
    let rider = world.spawn((rider, Name::new("rider"))).id();
    let machine = world
        .spawn((Persistent, KeepsAwake, Transform::IDENTITY))
        .id();
    world.flush();
    let id = *world.get::<GameUuid>(rider).unwrap();
    let horse = world
        .spawn((Persistent, Rider(id), Transform::IDENTITY))
        .id();
    world.flush();
    let horse_id = *world.get::<GameUuid>(horse).unwrap();
    app.run_ticks(2);
    let go = |app: &mut App, x: f32| {
        let world = app.world_mut();
        let mut eye = world.query_filtered::<&mut Transform, With<VoxelViewer>>();
        eye.single_mut(world).unwrap().translation.x = x;
        app.run_ticks(3);
    };
    go(&mut app, 1000.0);
    assert!(app.world().get_entity(machine).is_ok());
    let there = |app: &App| app.world().resource::<Uuids>().get(horse_id);
    assert_eq!(there(&app), None);
    assert!(app.world().resource::<Sleepers>().is_asleep(horse_id));
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    let mut app = big_game(folder.path());
    load_now(app.world_mut(), "a").unwrap();
    app.run_ticks(3);
    assert_eq!(there(&app), None);
    go(&mut app, 0.0);
    let horse = there(&app).expect("awake again");
    let rider = app.world().get::<Rider>(horse).unwrap().0;
    let rider = app.world().resource::<Uuids>().get(rider).unwrap();
    assert_eq!(app.world().get::<Name>(rider).unwrap().as_str(), "rider");
}

/// Without a block world, by distance.
#[test]
fn far_things_sleep_in_any_level() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(SavesPlugin::new(folder.path()));
    app.world_mut().resource_mut::<Sleepers>().beyond = Some(100.0);
    let level = app.world_mut().spawn(Level::new("sky & sea")).id();
    let eye = (VoxelViewer::default(), Transform::IDENTITY, ChildOf(level));
    let eye = app.world_mut().spawn(eye).id();
    for i in 0..50 {
        let at = Transform::from_xyz(i as f32 * 10.0, 0.0, 0.0);
        app.world_mut()
            .spawn((Persistent, Health(i), at, ChildOf(level)));
    }
    app.run_ticks(2);
    let awake = |app: &mut App| app.world_mut().query::<&Health>().iter(app.world()).count();
    let first = awake(&mut app);
    assert!((9..15).contains(&first), "{first}");
    assert_eq!(app.world().resource::<Sleepers>().count(), 50 - first);
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();
    app.world_mut()
        .get_mut::<Transform>(eye)
        .unwrap()
        .translation
        .x = 490.0;
    app.run_ticks(3);
    let world = app.world_mut();
    let mut there = world.query::<(&Health, &GlobalTransform, &InLevel)>();
    assert!(there.iter(world).all(|(h, at, l)| {
        h.0 > 35 && at.translation().x == h.0 as f32 * 10.0 && *l == InLevel::new(level)
    }));
    let last = awake(&mut app);
    assert!((9..15).contains(&last), "{last}");
}

/// In a window everything happens in the background, and the scenes are
/// ready when what is near the player is awake.
#[test]
fn loading_while_the_game_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = pasture(folder.path());
    open_now(app.world_mut(), "land").unwrap();
    app.world_mut()
        .spawn((Persistent, VoxelViewer::default(), Transform::IDENTITY));
    for number in 0..500 {
        let at = Transform::from_xyz((number % 20) as f32, 1.0, (number / 20) as f32);
        let cow = Cow { number, random: 1 };
        app.world_mut().spawn((Persistent, cow, at));
    }
    app.run_ticks(2);
    saves(&mut app).start("a", "A");
    save_now(app.world_mut()).unwrap();

    let mut app = pasture(folder.path());
    app.insert_resource(TimeSource::Real)
        .insert_resource(WindowState::default());
    app.frame(Duration::from_millis(16));
    saves(&mut app).load("a");
    let start = Instant::now();
    let mut ready = 0;
    let mut seen = app.world().resource::<Messages<SceneReady>>().get_cursor();
    while saves(&mut app).is_loading() {
        assert!(start.elapsed() < Duration::from_secs(60));
        app.frame(Duration::from_millis(50));
        let messages = app.world().resource::<Messages<SceneReady>>();
        ready += seen.read(messages).filter(|s| s.loaded).count();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(ready > 0);
    assert_eq!(cows(&mut app).len(), 500);
}
