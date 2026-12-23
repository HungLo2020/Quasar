//! The rules of behaviours: who acts when, and what they see.
use quasar_components::multiplayer::Replica;
use quasar_components::{
    BehaviourAppExt, Behaviours, ComponentsPlugin, Dice, Resting, Turn, Turns,
};
use quasar_components::{BehaviourSystems, Persistent};
use quasar_ecs::prelude::*;
use quasar_reflect::TypeRegistry;
use quasar_runtime::determinism::{Determinism, DeterminismExt, TickJournal};
use quasar_runtime::{App, FixedTick, ScheduleMode};
use serde::{Deserialize, Serialize};

/// What happened, in order.
#[derive(Resource, Default)]
struct Log(Vec<String>);

macro_rules! logs {
    ($($name:ident $act:ident),*) => {$(
        #[derive(Component, Clone, Default, Serialize, Deserialize)]
        struct $name;
        fn $act(In(me): In<Entity>, names: Query<&Name>, mut log: ResMut<Log>) {
            log.0.push(format!("{} {}", names.get(me).unwrap(), stringify!($act)));
        }
    )*};
}
logs!(Eat eat, Sing sing, Walk walk);

fn app() -> App {
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin).init_resource::<Log>();
    app
}

fn tick(app: &mut App) -> Vec<String> {
    app.run_ticks(1);
    std::mem::take(&mut app.world_mut().resource_mut::<Log>().0)
}

fn name(text: &str) -> Name {
    Name::new(text.to_owned())
}

#[test]
fn each_does_all_of_its_own_before_the_next_begins() {
    let mut app = app();
    app.add_behaviour::<Eat, _>(eat)
        .add_behaviour::<Walk, _>(walk)
        .add_behaviour_before::<Sing, Walk, _>(sing);
    let world = app.world_mut();
    world.spawn((name("cow"), Walk, Eat));
    let bird = world.spawn((name("bird"), Walk, Sing, Eat)).id();
    world.spawn((name("fox"), Walk));
    let all = [
        "cow eat",
        "cow walk",
        "bird eat",
        "bird sing",
        "bird walk",
        "fox walk",
    ];
    assert_eq!(tick(&mut app), all);
    let behaviours = app.world().resource::<Behaviours>();
    let of: Vec<_> = behaviours.of(app.world(), bird).collect();
    assert_eq!(of, ["Eat", "Sing", "Walk"]);
    let acted: Vec<_> = behaviours
        .iter()
        .map(|b| (b.name, b.last_tick.acted))
        .collect();
    assert_eq!(acted, [("Eat", 2), ("Sing", 1), ("Walk", 3)]);

    // Order from a file.
    let mut behaviours = app.world_mut().resource_mut::<Behaviours>();
    let error = behaviours.set_order(&["Wlak"]).unwrap_err();
    assert!(error.contains("Eat, Sing, Walk"), "{error}");
    behaviours.set_order(&["Walk", "Eat"]).unwrap();
    assert_eq!(tick(&mut app)[2..5], ["bird walk", "bird eat", "bird sing"]);

    // Leaving and coming back means the end of the line.
    app.world_mut().entity_mut(bird).despawn();
    app.world_mut().spawn((name("bird"), Sing));
    assert_eq!(
        tick(&mut app),
        ["cow walk", "cow eat", "fox walk", "bird sing"]
    );
}

/// Does something to itself or another, once.
#[derive(Component, Serialize, Deserialize)]
struct Do(String);

fn act(In(me): In<Entity>, all: Query<&Do>, named: Query<(Entity, &Name)>, mut to: Commands) {
    let find = |name: &str| named.iter().find(|(_, n)| n.as_str() == name).unwrap().0;
    let mut me = to.entity(me);
    match all.get(me.id()).unwrap().0.as_str() {
        "drop walk" => me.remove::<Walk>(),
        "take walk" => me.insert(Walk),
        "take eat" => me.insert(Eat),
        "sleep" => me.insert(Resting),
        "die" => {
            me.despawn();
            return;
        }
        "kill last" => {
            to.entity(find("last")).despawn();
            return;
        }
        "child" => {
            to.spawn((name("child"), Walk));
            return;
        }
        other => panic!("{other}"),
    }
    .remove::<Do>();
}

#[test]
fn changes_in_the_middle_of_a_turn() {
    let run = |what: &str| {
        let mut app = app();
        app.add_behaviour::<Eat, _>(eat)
            .add_behaviour::<Do, _>(act)
            .add_behaviour::<Walk, _>(walk);
        let has_walk = what != "take walk";
        let mut me = app.world_mut().spawn((name("me"), Do(what.into())));
        if has_walk {
            me.insert(Walk);
        }
        app.world_mut().spawn((name("last"), Walk));
        (tick(&mut app).join(","), tick(&mut app).join(","))
    };
    let both = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(run("drop walk"), both("last walk", "last walk"));
    let walks = "me walk,last walk";
    assert_eq!(run("take walk"), both(walks, walks));
    // Its place in the order has passed.
    assert_eq!(run("take eat"), both(walks, "me eat,me walk,last walk"));
    assert_eq!(run("sleep"), both("last walk", "last walk"));
    assert_eq!(run("die"), both("last walk", "last walk"));
    // One that is new waits for the next tick.
    let (first, second) = run("child");
    assert_eq!(first, walks);
    assert_eq!(second, "me walk,last walk,child walk");
}

#[test]
fn one_can_end_the_turn_of_a_later_one() {
    let mut app = app();
    app.add_behaviour::<Do, _>(act)
        .add_behaviour::<Walk, _>(walk);
    app.world_mut()
        .spawn((name("me"), Do("kill last".into()), Walk));
    app.world_mut().spawn((name("last"), Walk));
    assert_eq!(tick(&mut app), ["me walk"]);
}

#[test]
fn copies_and_sleepers_do_nothing() {
    let mut app = app();
    app.add_behaviour::<Walk, _>(walk);
    let world = app.world_mut();
    world.spawn((name("copy"), Walk, Replica));
    let sleeper = world.spawn((name("sleeper"), Walk, Resting)).id();
    world.spawn((name("me"), Walk));
    assert_eq!(tick(&mut app), ["me walk"]);
    // It has kept its place.
    app.world_mut().entity_mut(sleeper).remove::<Resting>();
    assert_eq!(tick(&mut app), ["sleeper walk", "me walk"]);
}

#[derive(Component, Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[require(Dice)]
struct Gambler {
    won: Vec<u64>,
}

fn gamble(
    In(me): In<Entity>,
    mut all: Query<(&mut Gambler, &mut Dice)>,
    world: Query<Entity, With<Gambler>>,
    mut to: Commands,
) {
    let (mut gambler, mut dice) = all.get_mut(me).unwrap();
    gambler.won.push(dice.below_u64(1000));
    // The table changes all the time.
    if dice.chance(0.1) && world.iter().len() < 60 {
        to.spawn((Gambler::default(), Persistent));
    }
    if dice.chance(0.05) {
        to.entity(me).despawn();
    }
}

fn casino(seed: u64) -> App {
    let mut app = app();
    app.add_behaviour::<Gambler, _>(gamble);
    app.world_mut().resource_mut::<Turns>().seed = Some(seed);
    for _ in 0..30 {
        app.world_mut().spawn((Gambler::default(), Persistent));
    }
    app
}

fn table(app: &mut App) -> Vec<(u64, Vec<u64>)> {
    let mut all: Vec<_> = app
        .world_mut()
        .query::<(&Turn, &Gambler)>()
        .iter(app.world())
        .map(|(turn, gambler)| (turn.0, gambler.won.clone()))
        .collect();
    all.sort();
    all
}

#[test]
fn chance_is_the_same_in_every_run() {
    let run = |seed| {
        let mut app = casino(seed);
        app.run_ticks(100);
        table(&mut app)
    };
    assert_eq!(run(1), run(1));
    assert_ne!(run(1), run(2));
    let turns = run(1);
    assert!(turns.windows(2).all(|two| two[0].1 != two[1].1));
}

#[test]
fn a_loaded_game_goes_on_as_if_nothing_had_happened() {
    let mut first = casino(7);
    first.run_ticks(40);
    let world = first.world_mut();
    let kept = world.query_filtered::<Entity, With<Persistent>>();
    let kept: Vec<Entity> = { kept }.iter(world).collect();
    let mut saved: Vec<_> = kept
        .iter()
        .map(|entity| quasar_reflect::reflect_entity(world, *entity))
        .collect();
    let turns = quasar_reflect::reflect_resource(first.world(), "Turns").expect("it is registered");
    first.run_ticks(60);

    let mut second = app();
    second.add_behaviour::<Gambler, _>(gamble);
    // The order in the file doesn't matter.
    saved.reverse();
    // The second time in the same game, where the first ones have played on.
    for _ in 0..2 {
        let world = second.world_mut();
        let old = world.query_filtered::<Entity, With<Gambler>>();
        let old: Vec<Entity> = { old }.iter(world).collect();
        for entity in old {
            world.despawn(entity);
        }
        for components in &saved {
            let entity = world.spawn(Persistent).id();
            for (name, value) in components {
                quasar_reflect::reflect_set(world, entity, name, value.clone()).unwrap();
            }
        }
        quasar_reflect::reflect_set_resource(world, "Turns", turns.clone()).unwrap();
        second.run_ticks(60);
        assert_eq!(table(&mut first), table(&mut second));
    }
}

#[test]
fn every_way_to_run_the_systems_gives_the_same_ticks() {
    let run = |mode| {
        let mut app = casino(3);
        app.add_plugins(Determinism { seed: 3 })
            .hash_component::<Turn>()
            .hash_component::<Dice>()
            // Others that could run at the same time.
            .add_systems(
                FixedTick,
                (|_: Query<&Gambler>| ()).before(BehaviourSystems),
            )
            .add_systems(FixedTick, |_: Query<&Dice>| ())
            .set_schedule_mode(FixedTick, mode);
        app.run_ticks(80);
        app.world().resource::<TickJournal>().clone()
    };
    let expected = run(ScheduleMode::Ordered);
    assert_eq!(expected.records().len(), 80);
    for mode in [ScheduleMode::Parallel, ScheduleMode::SingleThreaded] {
        assert_eq!(expected.first_divergence(&run(mode)), None);
    }
}

#[derive(Component, Default, Serialize, Deserialize)]
struct Watch(u32);

fn watch(In(me): In<Entity>, mut all: Query<&mut Watch>, new: Query<(), Changed<Name>>) {
    all.get_mut(me).unwrap().0 += u32::from(new.contains(me));
}

#[test]
fn changed_means_since_the_last_turns() {
    let mut app = app();
    app.add_behaviour::<Watch, _>(watch);
    let all: Vec<_> = (0..3)
        .map(|_| app.world_mut().spawn((name("x"), Watch(0))).id())
        .collect();
    let seen = |app: &App| {
        let of = |e: &Entity| app.world().get::<Watch>(*e).unwrap().0;
        all.iter().map(of).collect::<Vec<_>>()
    };
    app.run_ticks(3);
    assert_eq!(seen(&app), [1, 1, 1]);
    app.world_mut().get_mut::<Name>(all[2]).unwrap().set("y");
    app.run_ticks(3);
    assert_eq!(seen(&app), [1, 1, 2]);
}

#[test]
fn a_behaviour_comes_from_a_file_by_name() {
    let mut app = app();
    app.add_behaviour::<Eat, _>(eat);
    let me = app.world_mut().spawn(name("me")).id();
    let value = serde_json::json!(null);
    app.world_mut()
        .resource_scope(|world, types: Mut<TypeRegistry>| {
            let eat = types.prepare("Eat", value).unwrap();
            eat.insert(&mut world.entity_mut(me));
        });
    assert_eq!(tick(&mut app), ["me eat"]);
}

#[test]
fn in_an_ordered_schedule_the_turns_come_where_the_first_behaviour_was_added() {
    let mut app = App::new();
    app.set_schedule_mode(FixedTick, ScheduleMode::Ordered)
        .add_plugins(ComponentsPlugin)
        .init_resource::<Log>()
        .add_systems(FixedTick, |mut log: ResMut<Log>| log.0.push("dawn".into()))
        .add_behaviour::<Eat, _>(eat)
        .add_systems(FixedTick, |mut log: ResMut<Log>| log.0.push("dusk".into()))
        .add_behaviour::<Walk, _>(walk);
    app.world_mut().spawn((name("cow"), Walk, Eat));
    assert_eq!(tick(&mut app), ["dawn", "cow eat", "cow walk", "dusk"]);
}
