//! Plays the game from its menu to the way out.
use cellar_key::{Cat, CellarKey, KeyItem, Player, SLOT, Screen};
use quasar::components::Resting;
use quasar::ecs::query::Allow;
use quasar::ecs::system::RunSystemOnce;
use quasar::math::Vec3;
use quasar::net::{AnyAddr, AnyTransport, LinkConditions, MemoryNetwork};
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

/// Two computers, and a line between them that is slow and loses one in
/// twenty.
struct Two {
    line: MemoryNetwork,
    host: App,
    guest: App,
}

impl Two {
    fn step(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.line.step();
            step(&mut self.host, 1);
            step(&mut self.guest, 1);
        }
    }

    fn both(&mut self) -> [&mut App; 2] {
        [&mut self.host, &mut self.guest]
    }

    fn wait_for(&mut self, wanted: Screen) {
        for _ in 0..900 {
            if self.both().iter().all(|a| screen(a) == wanted) {
                return;
            }
            self.step(1);
        }
        panic!("{:?} and {:?}", screen(&self.host), screen(&self.guest));
    }

    /// The guest walks to a place with their keys.
    fn walk(&mut self, x: f32, z: f32) {
        let start = (mine(&mut self.guest).0, screen(&self.guest));
        for _ in 0..500 {
            let (level, at, _) = mine(&mut self.guest);
            let (dx, dz) = (x - at.x, z - at.z);
            if (level, screen(&self.guest)) != start || dx.abs().max(dz.abs()) < 0.1 {
                break;
            }
            for (key, on) in [
                ("KeyD", dx > 0.08),
                ("KeyA", dx < -0.08),
                ("KeyS", dz > 0.08),
                ("KeyW", dz < -0.08),
            ] {
                press(&mut self.guest, key, on);
            }
            self.step(1);
        }
        for key in ["KeyD", "KeyA", "KeyS", "KeyW"] {
            press(&mut self.guest, key, false);
        }
        self.step(30);
    }
}

fn press(app: &mut App, key: &str, on: bool) {
    let verb = if on { "press" } else { "release" };
    let command = format!("{verb} {key}").parse().unwrap();
    let mut input = app.world_mut().resource_mut::<VirtualInput>();
    input.apply(&command);
}

/// The level, place and keys of the player who sits at this computer.
fn mine(app: &mut App) -> (String, Vec3, u32) {
    let look = |mine: Query<(&Transform, &InLevel, &Player), With<Mine>>, levels: Levels| {
        let (at, level, player) = mine.single().unwrap();
        (levels.name(*level).to_owned(), at.translation, player.keys)
    };
    app.world_mut().run_system_once(look).unwrap()
}

fn player(app: &mut App, number: u32) -> (String, Vec3) {
    let look = move |all: Query<(&Transform, &InLevel, &Owner)>, levels: Levels| {
        let found = all.iter().find(|(.., o)| o.0 == PlayerId(number));
        found.map(|(at, level, _)| (levels.name(*level).to_owned(), at.translation))
    };
    let found = app.world_mut().run_system_once(look).unwrap();
    found.unwrap_or_else(|| panic!("no player {number}"))
}

#[test]
fn a_friend_joins_and_finds_the_way_out() {
    let line = MemoryNetwork::new(
        LinkConditions {
            latency: 4,
            jitter: 2,
            loss: 0.05,
            duplicate: 0.0,
        },
        3,
    );
    let mut two = Two {
        host: game(&folder("host")),
        guest: game(&folder("guest")),
        line: line.clone(),
    };
    click(&mut two.host, "new");
    wait_for(&mut two.host, Screen::Playing);
    let mut multiplayer = two.host.world_mut().resource_mut::<Multiplayer>();
    multiplayer.host_on(AnyTransport::new(line.endpoint()));
    let mut multiplayer = two.guest.world_mut().resource_mut::<Multiplayer>();
    multiplayer.join_on(AnyTransport::new(line.endpoint()), AnyAddr::Number(0));
    let mut next = two.guest.world_mut().resource_mut::<NextState<Screen>>();
    next.set(Screen::Loading);
    two.wait_for(Screen::Playing);
    two.step(30);
    for app in two.both() {
        assert_eq!((count::<Player>(app), count::<Cat>(app)), (2, 1));
    }
    let cats = [find::<Cat>(&mut two.host), find::<Cat>(&mut two.guest)];
    assert!(cats[0].0 == cats[1].0 && cats[0].1.distance(cats[1].1) < 1.0);

    // The guest is in the cellar, the host is not.
    two.walk(-3.5, 1.0);
    two.walk(-3.5, -4.0);
    for app in two.both() {
        assert_eq!(player(app, 2).0, "cellar");
    }
    assert_eq!(mine(&mut two.host).0, "");
    two.walk(3.5, -1.0);
    two.walk(3.5, 1.5);
    for app in two.both() {
        assert_eq!(count::<KeyItem>(app), 0);
    }
    assert_eq!((mine(&mut two.guest).2, mine(&mut two.host).2), (1, 0));
    // The host looks at the menu; the game goes on.
    tap(&mut two.host, "Escape");
    two.walk(-3.5, 0.0);
    two.walk(-3.5, -4.0);
    assert_eq!(mine(&mut two.guest).0, "");
    tap(&mut two.host, "Escape");

    // Both go to the garden, and both have won.
    two.walk(-3.5, 1.0);
    two.walk(0.0, 1.0);
    two.walk(0.0, 4.2);
    two.wait_for(Screen::Playing);
    two.step(60);
    let there = [player(&mut two.host, 2).1, player(&mut two.guest, 2).1];
    assert!(
        there[0].x < -5.0 && there[0].distance(there[1]) < 0.1,
        "{there:?}"
    );
    two.walk(8.2, 0.0);
    two.wait_for(Screen::Won);

    // The host goes home, and the guest is back in the menu too.
    click(&mut two.host, "menu");
    two.wait_for(Screen::Menu);
    two.step(3);
    for app in two.both() {
        assert_eq!((count::<Player>(app), count::<Transform>(app)), (0, 0));
    }
}
