//! Plays the game from its menu to the way out.
use cellar_key::{Cat, CellarKey, KeyItem, Player, SLOT, Screen};
use quasar::components::Resting;
use quasar::ecs::query::Allow;
use quasar::ecs::system::RunSystemOnce;
use quasar::math::Vec3;
use quasar::prelude::*;
use std::path::PathBuf;

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("cellar-key-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

fn game(saves: &std::path::Path) -> App {
    let mut app = App::new();
    app.add_plugins(CellarKey {
        saves: saves.to_owned(),
    });
    app.init_resource::<VirtualInput>();
    step(&mut app, 2);
    app
}

fn step(app: &mut App, ticks: u32) {
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..ticks {
        VirtualInput::fill(app.world_mut());
        app.frame(tick);
    }
}

fn screen(app: &App) -> Screen {
    *app.world().resource::<State<Screen>>().get()
}

fn wait_for(app: &mut App, wanted: Screen) {
    for _ in 0..600 {
        if screen(app) == wanted {
            return;
        }
        step(app, 1);
    }
    panic!("still {:?}, not {wanted:?}", screen(app));
}

/// Clicks a button, which has to be there.
fn click(app: &mut App, action: &str) {
    let world = app.world_mut();
    let mut buttons = world.query::<(Entity, &UiButton)>();
    let found = buttons.iter(world).find(|(_, b)| b.action == action);
    let entity = found.unwrap_or_else(|| panic!("no button {action}")).0;
    world.write_message(UiAction {
        entity,
        action: action.into(),
        kind: quasar::components::ui::UiActionKind::Clicked,
    });
    step(app, 2);
}

fn tap(app: &mut App, key: &str) {
    let command = format!("tap {key}").parse().unwrap();
    app.world_mut()
        .resource_mut::<VirtualInput>()
        .apply(&command);
    step(app, 2);
}

/// Where the one with a `T` is.
fn find<T: Component>(app: &mut App) -> (String, Vec3) {
    let look = |all: Query<(&Transform, &InLevel), With<T>>, levels: Levels| {
        let (at, level) = all.single().unwrap();
        (levels.name(*level).to_owned(), at.translation)
    };
    app.world_mut().run_system_once(look).unwrap()
}

/// Walks to a place with the keys, as far as the game lets it.
fn walk(app: &mut App, x: f32, z: f32) {
    let key = |app: &mut App, key: &str, on: bool| {
        let verb = if on { "press" } else { "release" };
        let command = format!("{verb} {key}").parse().unwrap();
        app.world_mut()
            .resource_mut::<VirtualInput>()
            .apply(&command);
    };
    let start = (find::<Player>(app).0, screen(app));
    for _ in 0..400 {
        let (level, at) = find::<Player>(app);
        let (dx, dz) = (x - at.x, z - at.z);
        if (level, screen(app)) != start || dx.abs().max(dz.abs()) < 0.1 {
            break;
        }
        key(app, "KeyD", dx > 0.08);
        key(app, "KeyA", dx < -0.08);
        key(app, "KeyS", dz > 0.08);
        key(app, "KeyW", dz < -0.08);
        step(app, 1);
    }
    for k in ["KeyD", "KeyA", "KeyS", "KeyW"] {
        key(app, k, false);
    }
    step(app, 1);
}

fn count<T: Component>(app: &mut App) -> usize {
    let world = app.world_mut();
    let mut all = world.query_filtered::<(), (With<T>, Allow<Resting>)>();
    all.iter(world).count()
}

#[test]
fn from_the_menu_through_both_scenes_and_back() {
    let saves = folder("through");
    let mut app = game(&saves);
    assert_eq!(screen(&app), Screen::Menu);
    let before = (count::<Transform>(&mut app), count::<UiPlace>(&mut app));
    click(&mut app, "new");
    wait_for(&mut app, Screen::Playing);

    // Without a key the door stays shut.
    walk(&mut app, 0.0, 4.2);
    assert_eq!(screen(&app), Screen::Playing);
    // Down into the cellar, where the key is.
    walk(&mut app, -3.5, 0.0);
    walk(&mut app, -3.5, -4.0);
    assert_eq!(find::<Player>(&mut app).0, "cellar");
    walk(&mut app, 3.5, -1.0);
    walk(&mut app, 3.5, 1.5);
    assert_eq!(count::<KeyItem>(&mut app), 0);
    walk(&mut app, -3.5, 0.0);
    walk(&mut app, -3.5, -4.0);
    assert_eq!(find::<Player>(&mut app).0, "");

    // Out into the garden. The player goes along, the house doesn't.
    walk(&mut app, -3.5, 0.0);
    walk(&mut app, 0.0, 0.0);
    walk(&mut app, 0.0, 4.2);
    wait_for(&mut app, Screen::Playing);
    assert_eq!(count::<Cat>(&mut app), 0);
    let (level, at) = find::<Player>(&mut app);
    assert!(level.is_empty() && at.x < -5.0, "{at}");
    walk(&mut app, 8.2, 0.0);
    assert_eq!(screen(&app), Screen::Won);

    // Nothing is left behind.
    click(&mut app, "menu");
    step(&mut app, 3);
    assert_eq!(screen(&app), Screen::Menu);
    let after = (count::<Transform>(&mut app), count::<UiPlace>(&mut app));
    assert_eq!(after, before);
}

#[test]
fn the_cat_is_in_both_levels_while_the_player_is_in_one() {
    let mut app = game(&folder("cat"));
    click(&mut app, "new");
    wait_for(&mut app, Screen::Playing);
    let mut seen = Vec::new();
    for _ in 0..3000 {
        let (level, _) = find::<Cat>(&mut app);
        if seen.last() != Some(&level) {
            seen.push(level);
        }
        step(&mut app, 1);
    }
    assert!(seen.len() >= 4, "{seen:?}");
    assert_eq!(seen[..4], ["", "cellar", "", "cellar"]);
    assert_eq!(find::<Player>(&mut app).0, "");
}

#[test]
fn a_saved_game_goes_on_where_it_was() {
    let saves = folder("saved");
    let mut app = game(&saves);
    click(&mut app, "load");
    assert_eq!(screen(&app), Screen::Menu, "there is nothing to load");
    click(&mut app, "new");
    wait_for(&mut app, Screen::Playing);
    walk(&mut app, -3.5, 0.0);
    walk(&mut app, -3.5, -4.0);
    walk(&mut app, 3.5, -1.0);
    walk(&mut app, 3.5, 1.5);
    tap(&mut app, "Escape");
    assert_eq!(screen(&app), Screen::Paused);
    let there = (find::<Player>(&mut app), find::<Cat>(&mut app));
    step(&mut app, 60);
    assert_eq!(find::<Cat>(&mut app), there.1, "time stands still");
    click(&mut app, "save");
    step(&mut app, 2);
    assert!(app.world().resource::<Saves>().slot() == Some(SLOT));

    // Another day.
    let mut app = game(&saves);
    click(&mut app, "load");
    wait_for(&mut app, Screen::Playing);
    let (player, cat) = (find::<Player>(&mut app), find::<Cat>(&mut app));
    assert_eq!((&player.0, &cat.0), (&there.0.0, &there.1.0));
    assert!(player.1.distance(there.0.1) < 0.2 && cat.1.distance(there.1.1) < 0.2);
    assert_eq!(count::<KeyItem>(&mut app), 0, "it was taken");
    let world = app.world_mut();
    let keys = world.query::<&Player>().single(world).unwrap().keys;
    assert_eq!(keys, 1);

    // On to the garden, and saved in the middle of it.
    walk(&mut app, -3.5, 0.0);
    walk(&mut app, -3.5, -4.0);
    walk(&mut app, -3.5, 0.0);
    walk(&mut app, 0.0, 0.0);
    walk(&mut app, 0.0, 4.2);
    wait_for(&mut app, Screen::Playing);
    walk(&mut app, -1.0, 3.0);
    let there = find::<Player>(&mut app).1;
    assert!(there.x > -1.5 && there.z > 2.5, "{there}");
    tap(&mut app, "Escape");
    click(&mut app, "save");
    step(&mut app, 2);
    let mut app = game(&saves);
    click(&mut app, "load");
    wait_for(&mut app, Screen::Playing);
    let here = find::<Player>(&mut app).1;
    assert!(here.distance(there) < 0.2, "{here}, not {there}");
    std::fs::remove_dir_all(saves).unwrap();
}
