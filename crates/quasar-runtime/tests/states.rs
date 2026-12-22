use quasar_ecs::states::{Ask, StateKinds, ask};
use quasar_runtime::prelude::*;
use std::time::Duration;

#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Menu,
    Loading,
    Playing,
    Paused,
}

/// What happened, in order.
#[derive(Resource, Default)]
struct Log(Vec<String>);

fn log(what: &'static str) -> impl FnMut(ResMut<Log>) {
    move |mut log| log.0.push(what.into())
}

fn game() -> App {
    let mut app = App::new();
    app.init_resource::<Log>()
        .init_state(Screen::Menu)
        .pause_in(Screen::Paused)
        .add_systems(OnEnter(Screen::Menu), log("menu"))
        .add_systems(OnExit(Screen::Menu), log("menu over"))
        // Loading is over at once.
        .add_systems(
            OnEnter(Screen::Loading),
            |mut next: ResMut<NextState<Screen>>| next.set(Screen::Playing),
        )
        .add_systems(OnEnter(Screen::Playing), log("play"))
        .add_systems(OnExit(Screen::Playing), log("play over"))
        .add_systems(OnEnter(Screen::Paused), log("pause"))
        .add_systems(OnExit(Screen::Paused), log("pause over"))
        .add_systems(FixedTick, log("tick").run_if(in_state(Screen::Playing)))
        .add_systems(Frame, log("steer").run_if(on_top(Screen::Playing)));
    app
}

/// One frame with one tick, and what happened in it.
fn frame(app: &mut App) -> Vec<String> {
    app.frame(Duration::from_millis(50));
    std::mem::take(&mut app.world_mut().resource_mut::<Log>().0)
}

fn next(app: &mut App) -> Mut<'_, NextState<Screen>> {
    app.world_mut().resource_mut::<NextState<Screen>>()
}

#[test]
fn a_game_goes_from_its_menu_to_playing_to_paused_and_back() {
    let mut app = game();
    assert_eq!(frame(&mut app), ["menu"]);
    next(&mut app).set(Screen::Loading);
    assert_eq!(frame(&mut app), ["menu over", "play", "tick", "steer"]);

    next(&mut app).push(Screen::Paused);
    assert_eq!(frame(&mut app), ["pause"]);
    let before = app.world().resource::<Clock>().tick();
    assert!(frame(&mut app).is_empty(), "time stands still");
    assert_eq!(app.world().resource::<Clock>().tick(), before);

    next(&mut app).pop();
    // The clock starts anew, so a whole step has to pass.
    let mut seen = frame(&mut app);
    seen.extend(frame(&mut app));
    assert_eq!(seen[..2], ["pause over", "tick"]);

    next(&mut app).push(Screen::Paused);
    frame(&mut app);
    next(&mut app).set(Screen::Menu);
    assert_eq!(frame(&mut app), ["pause over", "play over", "menu"]);
    assert!(!app.world().resource::<Clock>().is_frozen());
}

#[test]
fn a_menu_does_not_stop_a_shared_game() {
    let mut app = game();
    app.set_role(Role::Client);
    next(&mut app).set(Screen::Playing);
    frame(&mut app);
    next(&mut app).push(Screen::Paused);
    // The world goes on, the player's hands are off it.
    assert_eq!(frame(&mut app), ["pause", "tick"]);
}

#[test]
fn a_clock_stopped_by_someone_else_stays_stopped() {
    let mut app = game();
    next(&mut app).set(Screen::Playing);
    frame(&mut app);
    app.world_mut().resource_mut::<Clock>().freeze();
    next(&mut app).push(Screen::Paused);
    frame(&mut app);
    next(&mut app).pop();
    frame(&mut app);
    assert!(app.world().resource::<Clock>().is_frozen());
}

#[test]
fn entities_go_when_their_state_ends() {
    let mut app = game();
    next(&mut app).set(Screen::Playing);
    frame(&mut app);
    let world = app.world_mut();
    let level = world.spawn(OnlyIn::state(Screen::Playing)).id();
    let child = world.spawn(ChildOf(level)).id();
    // As a scene file has it.
    let menu = world.spawn(OnlyIn("Paused".into())).id();
    let other = world.spawn(OnlyIn("Mood::Paused".into())).id();
    next(&mut app).push(Screen::Paused);
    frame(&mut app);
    next(&mut app).pop();
    frame(&mut app);
    let world = app.world();
    assert!(world.get_entity(menu).is_err());
    assert!(world.get_entity(level).is_ok());
    next(&mut app).restart(Screen::Playing);
    assert_eq!(frame(&mut app)[..2], ["play over", "play"]);
    let world = app.world();
    assert!(world.get_entity(level).is_err() && world.get_entity(child).is_err());
    assert!(world.get_entity(other).is_ok());
}

#[test]
fn going_to_the_state_it_is_in_changes_nothing() {
    let mut app = game();
    frame(&mut app);
    next(&mut app).set(Screen::Menu);
    next(&mut app).pop();
    next(&mut app).leave(Screen::Paused);
    assert!(frame(&mut app).is_empty());
    next(&mut app).set(Screen::Playing);
    next(&mut app).push(Screen::Paused);
    next(&mut app).leave(Screen::Playing);
    assert_eq!(*app.world().resource::<NextState<Screen>>(), {
        let mut asked = NextState::default();
        asked.set(Screen::Playing);
        asked.push(Screen::Paused);
        asked.leave(Screen::Playing);
        asked
    });
    frame(&mut app);
    // The lowest one can't be left, only replaced.
    let stack = app.world().resource::<State<Screen>>().stack();
    assert_eq!(stack, [Screen::Playing, Screen::Paused]);
}

#[test]
fn tools_see_and_change_states_by_name() {
    let mut app = game();
    frame(&mut app);
    let world = app.world_mut();
    let kinds = world.resource::<StateKinds>().clone();
    let kind = kinds.iter().next().unwrap();
    assert_eq!(kind.name, "Screen");
    assert_eq!(kind.all, ["Menu", "Loading", "Playing", "Paused"]);
    ask(world, "Playing", Ask::Set).unwrap();
    ask(world, "Screen::Paused", Ask::Push).unwrap();
    let e = ask(world, "Party", Ask::Set).unwrap_err();
    assert!(e.contains("Screen::Loading"), "{e}");
    frame(&mut app);
    assert_eq!(kind.now(app.world()), ["Playing", "Paused"]);
}

#[test]
fn what_starts_with_a_state_does_so_in_the_order_it_was_added() {
    let mut app = App::new();
    app.init_resource::<Log>().init_state(Screen::Menu);
    let names = ["a", "b", "c", "d", "e", "f"];
    for name in names {
        // They don't touch the same things, so nothing else orders them.
        app.add_systems(OnEnter(Screen::Menu), move |mut commands: Commands| {
            commands.queue(move |world: &mut World| {
                world.resource_mut::<Log>().0.push(name.into());
            });
        });
    }
    let mode = app.schedule_mode(OnEnter(Screen::Menu));
    assert_eq!(mode, Some(ScheduleMode::Ordered));
    assert_eq!(app.schedule_mode(FixedTick), Some(ScheduleMode::Parallel));
    assert_eq!(frame(&mut app), names);
}
