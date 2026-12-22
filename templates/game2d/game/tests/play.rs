//! Plays the game with its keys, without a window: `cargo test`.
use mygame::systems::collect::Score;
use mygame::{Coin, HelloGame, Player};
use quasar::ecs::system::RunSystemOnce;
use quasar::math::Vec3;
use quasar::prelude::*;

fn game() -> App {
    let mut app = App::new();
    app.add_plugins(HelloGame);
    app.init_resource::<VirtualInput>();
    quasar::systems::scenes::open_now(app.world_mut(), "main").unwrap();
    app
}

/// Goes on for a time, or until `done`. Tells whether it was.
fn play(app: &mut App, seconds: f32, done: impl Fn(&mut App) -> bool) -> bool {
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..(seconds / tick.as_secs_f32()) as u32 {
        VirtualInput::fill(app.world_mut());
        app.frame(tick);
        if done(app) {
            return true;
        }
    }
    false
}

/// `press KeyD`, `release KeyD`, `tap Space`.
fn input(app: &mut App, command: &str) {
    let command = command.parse().unwrap();
    app.world_mut()
        .resource_mut::<VirtualInput>()
        .apply(&command);
}

fn player(app: &mut App) -> Vec3 {
    let find = |all: Query<&Transform, With<Player>>| all.single().unwrap().translation;
    app.world_mut().run_system_once(find).unwrap()
}

fn coins(app: &mut App) -> usize {
    let world = app.world_mut();
    world.query::<&Coin>().iter(world).count()
}

#[test]
fn the_player_walks_jumps_and_collects() {
    let mut app = game();
    play(&mut app, 1.0, |_| false);
    let (start, all) = (player(&mut app), coins(&mut app));
    assert!(start.y > 1.0, "the ground holds the player: {start}");

    input(&mut app, "press KeyD");
    play(&mut app, 0.5, |_| false);
    input(&mut app, "release KeyD");
    assert!(player(&mut app).x > start.x + 2.0);

    input(&mut app, "tap Space");
    let up = |app: &mut App| player(app).y > start.y + 2.0;
    assert!(play(&mut app, 1.0, up));

    // The first coin is above the way; jump for it.
    input(&mut app, "press KeyD");
    let got = (0..12).any(|_| {
        input(&mut app, "tap Space");
        play(&mut app, 0.5, |app| coins(app) < all)
    });
    assert!(got, "at {}", player(&mut app));
    assert_eq!(app.world().resource::<Score>().0, 1);
}

#[test]
fn the_door_leads_to_the_cave() {
    let mut app = game();
    play(&mut app, 0.5, |_| false);
    let place = |mut all: Query<&mut Transform, With<Player>>| {
        all.single_mut().unwrap().translation = Vec3::new(43.0, 5.0, 0.0);
    };
    app.world_mut().run_system_once(place).unwrap();
    input(&mut app, "press KeyD");
    let cave = |app: &mut App| app.world().resource::<Scenes>().is_open("cave");
    assert!(play(&mut app, 5.0, cave));
}

/// Clicks the button that has this action.
fn click(app: &mut App, action: &str) {
    let entity = app.world_mut().spawn_empty().id();
    app.world_mut().write_message(UiAction {
        entity,
        action: action.into(),
        kind: UiActionKind::Clicked,
    });
}

#[test]
fn buttons_open_a_scene_and_end_the_game() {
    let mut app = game();
    click(&mut app, "open:cave");
    let cave = |app: &mut App| app.world().resource::<Scenes>().is_open("cave");
    assert!(play(&mut app, 5.0, cave));
    click(&mut app, "quit");
    play(&mut app, 0.1, |_| false);
    assert_eq!(app.world().resource::<AppExit>().code(), Some(0));
}
