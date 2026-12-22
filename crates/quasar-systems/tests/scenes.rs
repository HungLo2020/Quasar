//! Scenes that follow one another, and what stays.
use quasar_components::render::Camera;
use quasar_components::ui::{UiLabel, UiPanel};
use quasar_components::{
    AssetRoot, ComponentsPlugin, InLevel, Level, Preloads, Transform, propagate_transforms,
};
use quasar_ecs::entity::EntityHashSet;
use quasar_ecs::prelude::*;
use quasar_runtime::{App, FixedTick, TimeSource, WindowState};
use quasar_scene::Scene;
use quasar_scene::ecs::SceneId;
use quasar_systems::scenes::{
    Keep, LoadingState, OfScene, SceneAppExt, SceneFailed, SceneReady, Scenes, ScenesPlugin,
    open_now,
};
use serde_json::json;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn place(x: f32) -> serde_json::Value {
    json!({"translation": [x, 0.0, 0.0]})
}

fn level(name: &str, trees: usize) -> Scene {
    let mut scene = Scene::builder(name).node("start", |n| n.component("Transform", place(5.0)));
    for i in 0..trees {
        scene = scene.node(&format!("tree-{i}"), |n| {
            n.parent("start").component("Transform", place(i as f32))
        });
    }
    scene.build()
}

#[derive(Resource, Default)]
struct Log(Vec<String>);

/// An app with the scenes `one` and `two`.
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin::default(), ScenesPlugin::default()))
        .init_resource::<Log>()
        .add_systems(
            FixedTick,
            |mut ready: MessageReader<SceneReady>,
             mut failed: MessageReader<SceneFailed>,
             mut log: ResMut<Log>| {
                log.0
                    .extend(ready.read().map(|r| format!("{} is there", r.name)));
                log.0
                    .extend(failed.read().map(|f| format!("no {}", f.name)));
            },
        );
    let mut scenes = scenes(&mut app);
    scenes.define("one", level("one", 3));
    scenes.define("two", level("two", 1));
    app
}

fn scenes(app: &mut App) -> Mut<'_, Scenes> {
    app.world_mut().resource_mut::<Scenes>()
}

fn log(app: &mut App) -> Vec<String> {
    std::mem::take(&mut app.world_mut().resource_mut::<Log>().0)
}

/// The nodes that are there, with the scene they came with.
fn nodes(app: &mut App) -> Vec<String> {
    let world = app.world_mut();
    let mut all = world.query::<(&SceneId, Option<&OfScene>)>();
    let mut all: Vec<_> = all
        .iter(world)
        .map(|(id, of)| format!("{}:{}", of.map_or("", |o| &*o.0), id.0))
        .collect();
    all.sort();
    all
}

#[test]
fn a_scene_takes_the_place_of_another() {
    let mut app = app();
    let bullet = app.world_mut().spawn(Transform::IDENTITY).id();
    let hud = app.world_mut().spawn(UiPanel::default()).id();
    let words = (UiLabel::default(), ChildOf(hud));
    let words = app.world_mut().spawn(words).id();
    let rules = app.world_mut().spawn(Name::new("rules")).id();
    app.world_mut().spawn(Level::new("cellar"));
    scenes(&mut app).open("one");
    app.run_ticks(3);
    assert_eq!(log(&mut app), ["one is there"]);
    assert_eq!(
        nodes(&mut app),
        ["one:start", "one:tree-0", "one:tree-1", "one:tree-2"]
    );
    for gone in [bullet, hud, words] {
        assert!(app.world().get_entity(gone).is_err());
    }
    // What has no place is the game's own.
    assert!(app.world().get_entity(rules).is_ok());
    let levels = app.world_mut().query::<&Level>().iter(app.world()).count();
    assert_eq!(levels, 0);

    scenes(&mut app).open("two");
    app.run_ticks(3);
    assert_eq!(nodes(&mut app), ["two:start", "two:tree-0"]);
    assert_eq!(scenes(&mut app).names().collect::<Vec<_>>(), ["two"]);
    assert!(!scenes(&mut app).is_loading());
}

/// Back and forth many times, nothing piles up.
#[test]
fn nothing_is_left_behind() {
    let mut app = app();
    let count = |app: &mut App| {
        let all = app.world_mut().query::<Entity>();
        let mut all = all;
        all.iter(app.world()).collect::<EntityHashSet>().len()
    };
    let mut first = None;
    for _ in 0..5 {
        for scene in ["one", "two"] {
            scenes(&mut app).open(scene);
            app.run_ticks(3);
        }
        let now = count(&mut app);
        assert_eq!(*first.get_or_insert(now), now);
    }
}

#[test]
fn what_is_kept_stays_with_all_it_has() {
    let mut app = app();
    let world = app.world_mut();
    let one = open_now(world, "one").unwrap();
    let ship = one["tree-1"];
    let player = world.spawn((Transform::from_xyz(1.0, 2.0, 0.0), Keep, ChildOf(ship)));
    let player = player.id();
    let hat = world.spawn((Transform::IDENTITY, ChildOf(player))).id();
    propagate_transforms(world);
    scenes(&mut app).open("two");
    app.run_ticks(3);
    let world = app.world();
    assert!(world.get_entity(ship).is_err());
    assert!(world.get_entity(hat).is_ok());
    assert!(world.get::<ChildOf>(player).is_none());
    // 5 + 1 + 1: where it was when it sat in the ship.
    let at = world.get::<Transform>(player).unwrap().translation;
    assert_eq!(at.to_array(), [7.0, 2.0, 0.0]);

    // From another level it comes to the main one.
    let cellar = app.world_mut().spawn(Level::new("cellar")).id();
    app.world_mut().entity_mut(player).insert(ChildOf(cellar));
    assert_eq!(app.world().get(player), Some(&InLevel::new(cellar)));
    scenes(&mut app).open("one");
    app.run_ticks(3);
    assert_eq!(app.world().get(player), Some(&InLevel::MAIN));
}

/// The player is in the scene file of the first level, and only once.
#[test]
fn a_kept_node_is_not_made_twice() {
    let mut app = app();
    let home = Scene::builder("home")
        .node("player", |n| {
            n.component("Transform", place(0.0))
                .component("Keep", json!(null))
        })
        .node("hat", |n| {
            n.parent("player").component("Transform", place(0.0))
        })
        .node("bed", |n| n.component("Transform", place(0.0)))
        .build();
    scenes(&mut app).define("home", home);
    let first = open_now(app.world_mut(), "home").unwrap();
    app.world_mut().entity_mut(first["hat"]).despawn();
    scenes(&mut app).open("one");
    app.run_ticks(3);
    scenes(&mut app).open("home");
    app.run_ticks(3);
    assert_eq!(nodes(&mut app), ["home:bed", "home:player"]);
    assert!(app.world().get_entity(first["player"]).is_ok());
}

#[test]
fn scenes_beside_each_other() {
    let mut app = app();
    scenes(&mut app).open("one");
    scenes(&mut app)
        .add("two")
        .called("house")
        .at(Transform::from_xyz(100.0, 0.0, 0.0));
    scenes(&mut app).add("two").as_level(Level::new("cellar"));
    scenes(&mut app).add("two");
    app.run_ticks(5);
    assert_eq!(
        log(&mut app),
        ["one is there", "house is there", "two is there", "no two"]
    );
    let world = app.world_mut();
    let mut all = world.query::<(&SceneId, &OfScene, &InLevel, Entity)>();
    let start =
        |world: &World, all: &mut QueryState<(&SceneId, &OfScene, &InLevel, Entity)>, of| {
            all.iter(world)
                .find(|(id, scene, ..)| id.0 == "start" && &*scene.0 == of)
                .map(|(_, _, level, e)| (*level, e))
                .unwrap()
        };
    let (level, house) = start(world, &mut all, "house");
    assert_eq!(level, InLevel::MAIN);
    let at = world.get::<quasar_components::GlobalTransform>(house);
    assert_eq!(at.unwrap().translation().x, 105.0);
    assert_ne!(start(world, &mut all, "two").0, InLevel::MAIN);

    // Closing one leaves the others, and takes what is below it along.
    let rat = app.world_mut().spawn((Transform::IDENTITY, ChildOf(house)));
    let rat = rat.id();
    scenes(&mut app).close("house");
    app.run_ticks(2);
    assert!(app.world().get_entity(rat).is_err());
    let open: Vec<String> = scenes(&mut app).names().map(str::to_owned).collect();
    assert_eq!(open, ["one", "two"]);
    scenes(&mut app).close("two");
    app.run_ticks(2);
    let levels = app.world_mut().query::<&Level>().iter(app.world()).count();
    assert_eq!(levels, 0);
}

#[test]
fn closing_all_takes_what_was_spawned_since_too() {
    let mut app = app();
    open_now(app.world_mut(), "one").unwrap();
    let world = app.world_mut();
    let bullet = world.spawn(Transform::IDENTITY).id();
    let luggage = world.spawn((Transform::IDENTITY, Keep)).id();
    // On its way, so it is called off.
    scenes(&mut app).add("house");
    scenes(&mut app).close_all();
    app.run_ticks(2);
    assert_eq!(scenes(&mut app).names().count(), 0);
    assert!(!scenes(&mut app).is_loading());
    assert!(app.world().get_entity(bullet).is_err());
    assert!(app.world().get_entity(luggage).is_ok());
    let left = app
        .world_mut()
        .query::<&Transform>()
        .iter(app.world())
        .count();
    assert_eq!(left, 1);
}

#[test]
fn one_that_fails_changes_nothing() {
    let mut app = app();
    let wrong = Scene::builder("wrong").node("a", |n| n.component("Transform", json!("up")));
    scenes(&mut app).define("wrong", wrong.build());
    open_now(app.world_mut(), "one").unwrap();
    let before = nodes(&mut app);
    for scene in ["nowhere", "wrong"] {
        scenes(&mut app).open(scene);
        app.run_ticks(3);
        assert_eq!(nodes(&mut app), before);
    }
    assert!(
        open_now(app.world_mut(), "wrong")
            .unwrap_err()
            .contains("a: Transform")
    );
    assert_eq!(nodes(&mut app), before);
    assert_eq!(log(&mut app), ["one is there", "no nowhere", "no wrong"]);
}

#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Menu,
    Loading,
    Playing,
    Paused,
}

fn screen(app: &App) -> Screen {
    *app.world().resource::<State<Screen>>().get()
}

fn go(app: &mut App, to: Screen) {
    app.world_mut().resource_mut::<NextState<Screen>>().set(to);
}

/// Adds a menu, a loading screen and a display to an app.
fn with_states(app: &mut App) {
    for name in ["menu", "loading", "display", "pause"] {
        let scene = Scene::builder(name)
            .node(name, |n| n.component("Transform", place(0.0)))
            .node("words", |n| {
                n.parent(name).component("Transform", place(0.0))
            });
        scenes(app).define(name, scene.build());
    }
    app.init_state(Screen::Menu)
        .add_state_scene(Screen::Menu, "menu")
        .add_state_scene(Screen::Loading, "loading")
        .add_state_scene(Screen::Playing, "display")
        .add_state_scene(Screen::Paused, "pause")
        .add_plugins(LoadingState::new(
            Screen::Loading,
            Screen::Playing,
            Screen::Menu,
        ));
}

#[test]
fn menu_level_one_level_two_menu() {
    let mut app = app();
    with_states(&mut app);
    app.run_ticks(1);
    assert_eq!(nodes(&mut app), [":menu", ":words"]);

    scenes(&mut app).open("one");
    go(&mut app, Screen::Loading);
    app.run_ticks(5);
    assert_eq!(screen(&app), Screen::Playing);
    let one = [":display", ":words", "one:start"];
    assert_eq!(nodes(&mut app)[..3], one);

    // Through a door: the display stays, being the state's.
    scenes(&mut app).open("two");
    app.run_ticks(3);
    assert_eq!(
        nodes(&mut app),
        [":display", ":words", "two:start", "two:tree-0"]
    );
    app.world_mut()
        .resource_mut::<NextState<Screen>>()
        .push(Screen::Paused);
    app.run_ticks(1);
    assert_eq!(nodes(&mut app).len(), 6);

    // A level that isn't there leads back to the menu.
    scenes(&mut app).open("three");
    go(&mut app, Screen::Loading);
    app.run_ticks(5);
    assert_eq!(screen(&app), Screen::Menu);
    scenes(&mut app).close("two");
    app.run_ticks(2);
    assert_eq!(nodes(&mut app), [":menu", ":words"]);
}

/// Goes on frame by frame, as a window does.
fn in_a_window(app: &mut App) {
    app.insert_resource(TimeSource::Real)
        .insert_resource(WindowState::default());
}

/// The loading screen goes on while pictures and models are read.
#[test]
fn a_level_loads_in_the_background() {
    let folder = tempfile::tempdir().unwrap();
    for i in 0..6 {
        std::fs::write(folder.path().join(format!("{i}.slow")), "").unwrap();
    }
    let mut app = app();
    with_states(&mut app);
    in_a_window(&mut app);
    app.insert_resource(AssetRoot(folder.path().into()));
    let read = Arc::new(AtomicU32::new(0));
    let threads = Arc::new(Mutex::new(Vec::new()));
    let (count, on) = (read.clone(), threads.clone());
    app.world_mut()
        .resource_mut::<Preloads>()
        .add(&["slow"], move |file| {
            assert!(file.is_file());
            std::thread::sleep(Duration::from_millis(40));
            on.lock().unwrap().push(std::thread::current().id());
            count.fetch_add(1, Ordering::Relaxed);
        });
    let mut big = Scene::builder("big");
    for i in 0..6 {
        big = big.node(&format!("n{i}"), |n| {
            n.component("Sprite", json!({"image": format!("{i}.slow")}))
                .component("Transform", place(0.0))
        });
    }
    scenes(&mut app).define("big", big.build());
    app.frame(Duration::from_millis(16));
    scenes(&mut app).open("big");
    go(&mut app, Screen::Loading);

    let (mut longest, mut last, mut frames) = (Duration::ZERO, 0.0, 0);
    let start = Instant::now();
    while screen(&app) != Screen::Playing {
        assert!(start.elapsed() < Duration::from_secs(20), "it never came");
        let frame = Instant::now();
        app.frame(Duration::from_millis(16));
        longest = longest.max(frame.elapsed());
        let progress = scenes(&mut app).progress();
        assert!(progress >= last, "{progress} after {last}");
        last = progress;
        frames += 1;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(read.load(Ordering::Relaxed), 6);
    let main = std::thread::current().id();
    assert!(threads.lock().unwrap().iter().all(|t| *t != main));
    assert!(frames > 5, "{frames}");
    assert!(longest < start.elapsed() / 2, "a frame took {longest:?}");
}

/// Asking for another before the first is there: only the last one comes.
#[test]
fn the_last_one_asked_for_wins() {
    let mut app = app();
    in_a_window(&mut app);
    scenes(&mut app).background = Some(true);
    scenes(&mut app).open("one");
    app.frame(Duration::from_millis(16));
    scenes(&mut app).open("two");
    let start = Instant::now();
    while scenes(&mut app).is_loading() {
        assert!(start.elapsed() < Duration::from_secs(20));
        app.frame(Duration::from_millis(16));
    }
    assert_eq!(nodes(&mut app), ["two:start", "two:tree-0"]);
}

/// The game's own work holds a scene back.
#[test]
fn a_scene_waits_for_what_the_game_makes() {
    let mut app = app();
    app.add_systems(
        FixedTick,
        |mut scenes: ResMut<Scenes>, mut grown: Local<u32>| {
            if scenes.is_settling() {
                *grown += 1;
                scenes.wait_for("grass", *grown, 5);
            }
        },
    );
    scenes(&mut app).open("two");
    app.run_ticks(4);
    assert!(scenes(&mut app).is_settling());
    assert!(scenes(&mut app).progress() > 0.9);
    app.run_ticks(4);
    assert_eq!(log(&mut app), ["two is there"]);
}

/// Also when it appears in a frame that is too short for a tick.
#[test]
fn frames_without_a_tick_do_not_end_the_wait() {
    let mut app = app();
    app.add_systems(FixedTick, |mut scenes: ResMut<Scenes>| {
        if scenes.is_settling() {
            scenes.wait_for("grass", 0, 1);
        }
    });
    scenes(&mut app).open("two");
    for _ in 0..200 {
        app.frame(Duration::from_millis(1));
    }
    assert!(scenes(&mut app).is_settling());
    assert_eq!(log(&mut app), [""; 0]);
}

/// With a block world in it, a scene is ready when there is ground to stand
/// on.
#[test]
fn a_scene_waits_for_its_blocks() {
    use quasar_systems::voxel::{ChunkState, VoxelPlugin, Voxels};
    let folder = tempfile::tempdir().unwrap();
    let blocks = "[[block]]\nname = \"stone\"\ncolor = \"#808080\"\n";
    std::fs::write(folder.path().join("blocks.toml"), blocks).unwrap();
    let mut app = app();
    in_a_window(&mut app);
    app.insert_resource(AssetRoot(folder.path().into()))
        .add_plugins(VoxelPlugin);
    let world = json!({"blocks": "blocks.toml", "terrain": "hills", "distance": 6});
    let land = Scene::builder("land")
        .node("ground", |n| {
            n.component("Transform", place(0.0))
                .component("VoxelWorld", world)
        })
        .node("eye", |n| {
            n.component("Transform", place(500.0))
                .component("VoxelViewer", json!({}))
        });
    scenes(&mut app).define("land", land.build());
    scenes(&mut app).open("land");
    let start = Instant::now();
    while scenes(&mut app).is_loading() {
        assert!(start.elapsed() < Duration::from_secs(60));
        app.frame(Duration::from_millis(16));
    }
    let world = app.world_mut();
    let voxels = world.query::<&Voxels>().single(world).unwrap();
    for x in [-2, 0, 2] {
        let chunk = quasar_math::IVec3::new(500 / 16 + x, 0, x);
        assert_eq!(voxels.chunk_state(chunk), ChunkState::Loaded);
    }
}

#[test]
fn files_and_the_console() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("caves")).unwrap();
    for name in ["town", "caves/deep"] {
        let file = folder.path().join(format!("{name}.scene.json"));
        std::fs::write(file, level(name, 0).to_text()).unwrap();
    }
    let mut app = App::new();
    app.add_plugins((
        ComponentsPlugin::default(),
        ScenesPlugin::new(folder.path()),
    ));
    app.world_mut().spawn(Camera::default());
    let mut run = |line: &str| {
        let out = quasar_tools::console::execute(app.world_mut(), line).remove(0);
        app.run_ticks(3);
        out
    };
    run("scene open caves/deep").unwrap();
    run("scene add town").unwrap();
    assert_eq!(run("scene").unwrap(), "caves/deep, town");
    let wrong = run("scene open twon").unwrap_err();
    assert!(wrong.contains("there is caves/deep, town"), "{wrong}");
    run("scene close town").unwrap();
    assert_eq!(run("scene").unwrap(), "caves/deep");
}
