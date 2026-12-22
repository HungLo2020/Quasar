//! Behaviours against one hand-written function that does all the same.
//!
//! ```text
//! cargo run --release -p quasar-components --example behaviour_benchmark [-- --check]
//! ```
//!
//! 5,000 creatures of four kinds do three to five of six small behaviours
//! each, every tick. The other side is one loop over the same components in
//! the same order, with everything written into it. Both must end with the
//! same places, health and dice. Prints JSON; with `--check`, exits non-zero
//! when they differ, or when a behaviour of one entity costs more than
//! 120 ns on top of what it does (median of 15 runs each, in alternating
//! order; about 40 ns on a quiet machine).

use quasar_components::{
    BehaviourAppExt, Behaviours, ComponentsPlugin, Dice, Transform, Turn, Turns,
};
use quasar_ecs::prelude::*;
use quasar_runtime::App;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const CREATURES: usize = 5_000;
const TICKS: u64 = 20;
const RUNS: usize = 15;
const MOST_NANOSECONDS: f64 = 120.0;

#[derive(Component, Clone, Default, Serialize, Deserialize)]
struct Health(f32);
#[derive(Component, Clone, Default, Serialize, Deserialize)]
struct Heading(f32);

/// Turns now and then.
#[derive(Component, Clone, Serialize, Deserialize)]
#[require(Dice, Heading)]
struct Wander;
fn wander(In(me): In<Entity>, mut all: Query<(&mut Heading, &mut Dice), With<Wander>>) {
    let (mut heading, mut dice) = all.get_mut(me).unwrap();
    turn(&mut heading, &mut dice);
}
fn turn(heading: &mut Heading, dice: &mut Dice) {
    if dice.below_u64(40) == 0 {
        heading.0 = dice.range_f32(0.0..std::f32::consts::TAU);
    }
}

/// Goes where it looks.
#[derive(Component, Clone, Serialize, Deserialize)]
#[require(Heading, Transform)]
struct Walk(f32);
fn walk(In(me): In<Entity>, mut all: Query<(&Walk, &Heading, &mut Transform)>) {
    let (walk, heading, mut place) = all.get_mut(me).unwrap();
    step(walk.0, heading, &mut place);
}
fn step(speed: f32, heading: &Heading, place: &mut Transform) {
    let (sin, cos) = heading.0.sin_cos();
    place.translation.x += sin * speed;
    place.translation.z -= cos * speed;
}

/// Goes up and down.
#[derive(Component, Clone, Serialize, Deserialize)]
#[require(Transform)]
struct Bob(f32);
fn bob(In(me): In<Entity>, mut all: Query<(&mut Bob, &mut Transform)>) {
    let (mut bob, mut place) = all.get_mut(me).unwrap();
    swing(&mut bob, &mut place);
}
fn swing(bob: &mut Bob, place: &mut Transform) {
    bob.0 += 0.1;
    place.translation.y = bob.0.sin();
}

/// Loses health.
#[derive(Component, Clone, Serialize, Deserialize)]
#[require(Health)]
struct Hunger(f32);
fn hunger(In(me): In<Entity>, mut all: Query<(&Hunger, &mut Health)>) {
    let (hunger, mut health) = all.get_mut(me).unwrap();
    health.0 -= hunger.0;
}

/// Gets it back.
#[derive(Component, Clone, Serialize, Deserialize)]
#[require(Dice, Health)]
struct Graze;
fn graze(In(me): In<Entity>, mut all: Query<(&mut Health, &mut Dice), With<Graze>>) {
    let (mut health, mut dice) = all.get_mut(me).unwrap();
    eat(&mut health, &mut dice);
}
fn eat(health: &mut Health, dice: &mut Dice) {
    if dice.below_u64(100) == 0 {
        health.0 += 5.0;
    }
}

/// Stays near the middle.
#[derive(Component, Clone, Serialize, Deserialize)]
#[require(Transform, Heading)]
struct Homesick;
fn homesick(In(me): In<Entity>, mut all: Query<(&Transform, &mut Heading), With<Homesick>>) {
    let (place, mut heading) = all.get_mut(me).unwrap();
    go_home(place, &mut heading);
}
fn go_home(place: &Transform, heading: &mut Heading) {
    if place.translation.length_squared() > 400.0 {
        heading.0 += 0.2;
    }
}

type Everything<'a> = (
    &'a Turn,
    (Has<Wander>, Option<&'a Walk>, Option<&'a mut Bob>),
    (Option<&'a Hunger>, Has<Graze>, Has<Homesick>),
    Option<&'a mut Health>,
    Option<&'a mut Heading>,
    Option<&'a mut Dice>,
    &'a mut Transform,
);

/// The same without behaviours.
fn by_hand(all: &mut QueryState<Everything<'static>>, order: &[Entity], world: &mut World) {
    let mut all = all.query_mut(world);
    for entity in order {
        let Ok((_, first, second, health, heading, dice, mut place)) = all.get_mut(*entity) else {
            continue;
        };
        let (wanders, walks, bobs) = first;
        let (hungers, grazes, is_homesick) = second;
        let (mut health, mut heading, mut dice) = (health, heading, dice);
        if wanders {
            turn(heading.as_mut().unwrap(), dice.as_mut().unwrap());
        }
        if is_homesick {
            go_home(&place, heading.as_mut().unwrap());
        }
        if let Some(walk) = walks {
            step(walk.0, heading.as_ref().unwrap(), &mut place);
        }
        if let Some(mut bob) = bobs {
            swing(&mut bob, &mut place);
        }
        if let Some(hunger) = hungers {
            health.as_mut().unwrap().0 -= hunger.0;
        }
        if grazes {
            eat(health.as_mut().unwrap(), dice.as_mut().unwrap());
        }
    }
}

fn herd() -> App {
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin::default())
        .add_behaviour::<Wander, _>(wander)
        .add_behaviour::<Homesick, _>(homesick)
        .add_behaviour::<Walk, _>(walk)
        .add_behaviour::<Bob, _>(bob)
        .add_behaviour::<Hunger, _>(hunger)
        .add_behaviour::<Graze, _>(graze);
    let world = app.world_mut();
    world.resource_mut::<Turns>().seed = Some(1);
    for i in 0..CREATURES {
        match i % 4 {
            0 => world.spawn((Wander, Walk(0.05), Hunger(0.01), Graze)),
            1 => world.spawn((Wander, Homesick, Walk(0.2), Bob(i as f32))),
            2 => world.spawn((Bob(i as f32), Hunger(0.02), Graze)),
            _ => world.spawn((Wander, Homesick, Walk(0.1), Hunger(0.01), Graze)),
        };
    }
    // Everyone gets a place and dice.
    app.run_ticks(1);
    app
}

fn state(app: &mut App) -> Vec<(u64, [u32; 5], [u64; 4])> {
    let mut all: Vec<_> = app
        .world_mut()
        .query::<(
            &Turn,
            &Transform,
            Option<&Health>,
            Option<&Heading>,
            Option<&Dice>,
        )>()
        .iter(app.world())
        .map(|(turn, place, health, heading, dice)| {
            let place = place.translation.to_array().map(f32::to_bits);
            let health = health.map_or(0, |h| h.0.to_bits());
            let heading = heading.map_or(0, |h| h.0.to_bits());
            let state = [place[0], place[1], place[2], health, heading];
            (turn.0, state, dice.map_or([0; 4], |d| d.state()))
        })
        .collect();
    all.sort_unstable();
    all
}

fn median(mut all: Vec<Duration>) -> Duration {
    all.sort_unstable();
    all[all.len() / 2]
}

fn main() {
    let check = std::env::args().any(|arg| arg == "--check");
    let (mut ours, mut plain) = (herd(), herd());
    let mut order: Vec<_> = plain
        .world_mut()
        .query::<(&Turn, Entity)>()
        .iter(plain.world())
        .map(|(turn, entity)| (turn.0, entity))
        .collect();
    order.sort_unstable();
    let order: Vec<_> = order.into_iter().map(|(_, entity)| entity).collect();
    let mut everything = plain.world_mut().query::<Everything>();
    let turns = quasar_components::behaviour::run_once;
    let (mut behaviours, mut by_hands) = (Vec::new(), Vec::new());
    for _ in 0..RUNS {
        let start = Instant::now();
        for _ in 0..TICKS {
            turns(ours.world_mut());
        }
        behaviours.push(start.elapsed());
        let start = Instant::now();
        for _ in 0..TICKS {
            by_hand(&mut everything, &order, plain.world_mut());
        }
        by_hands.push(start.elapsed());
    }
    let same = state(&mut ours) == state(&mut plain);
    let acted: u64 = ours
        .world()
        .resource::<Behaviours>()
        .iter()
        .map(|b| b.last_tick.acted)
        .sum();
    let per_tick = |time: Duration| time.as_secs_f64() * 1e6 / TICKS as f64;
    let (behaviours, by_hand) = (per_tick(median(behaviours)), per_tick(median(by_hands)));
    let extra = (behaviours - by_hand) * 1e3 / acted as f64;
    let ok = same && extra <= MOST_NANOSECONDS;
    println!(
        "{:#}",
        serde_json::json!({
            "creatures": CREATURES,
            "acted_per_tick": acted,
            "behaviours_us_per_tick": behaviours,
            "by_hand_us_per_tick": by_hand,
            "extra_ns_per_behaviour": extra,
            "most_ns_per_behaviour": MOST_NANOSECONDS,
            "same_result": same,
            "ok": ok,
        })
    );
    if check && !ok {
        std::process::exit(1);
    }
}
