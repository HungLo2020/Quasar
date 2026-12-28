//! What the guard can do and knows. What they do when is in
//! `assets/figures/guard.tree.json`.
use crate::{Hero, aim, face};
use quasar::components::*;
use quasar::math::Vec3;
use quasar::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Looks after the places that their behaviour tree names.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Guard {
    /// Seconds since they were at each place.
    pub seen: BTreeMap<String, f32>,
    /// How long they stay down after someone ran into them, in seconds.
    pub down: f32,
}

pub struct GuardPlugin;

impl Plugin for GuardPlugin {
    fn build(&self, app: &mut App) {
        app.add_action::<GoTo, _, _>(go_to)
            .on_stop::<GoTo, _>(stop)
            .add_action::<Greet, _, _>(greet)
            .add_fact::<HeroDistance, _, _>(hero_distance)
            .add_fact::<Distance, _, _>(distance)
            .add_fact::<Unseen, _, _>(unseen);
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Guard>()
            .with_default::<Guard>();
    }
}

type Places<'w, 's> = Query<'w, 's, (&'static Name, &'static GlobalTransform)>;

fn find(places: &Places, name: &str) -> Option<Vec3> {
    let found = places.iter().find(|(n, _)| n.as_str() == name);
    found.map(|(_, at)| at.translation())
}

/// Walks to the entity called `place`, or as near as they get. The [`Agent`] finds
/// the way.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GoTo {
    place: String,
}

fn go_to(
    In(go): In<Act<GoTo>>,
    places: Places,
    mut guards: Query<(&mut Guard, &mut Agent, &AgentState)>,
) -> Outcome {
    let (Ok((mut guard, mut agent, state)), Some(goal)) =
        (guards.get_mut(go.me), find(&places, &go.place))
    else {
        return Outcome::Failed;
    };
    agent.go_to(goal);
    let ended = match state.status {
        AgentStatus::Arrived => true,
        AgentStatus::Unreachable => state.velocity == Vec3::ZERO,
        _ => false,
    };
    if !ended || state.goal != goal {
        return Outcome::Running;
    }
    guard.seen.insert(go.place.clone(), 0.0);
    Outcome::Done
}

fn stop(In(go): In<Act<GoTo>>, mut agents: Query<&mut Agent>) {
    if let Ok(mut agent) = agents.get_mut(go.me) {
        agent.stop();
    }
}

/// Waves to the hero, and looks at them for as long as it runs.
#[derive(Default, Serialize, Deserialize)]
struct Greet;

fn greet(
    In(greet): In<Act<Greet>>,
    heroes: Query<&Transform, (With<Hero>, Without<Guard>)>,
    mut guards: Query<(&mut Transform, &mut AnimationLayers), With<Guard>>,
) -> Outcome {
    let (Ok((mut at, mut layers)), Some(hero)) = (guards.get_mut(greet.me), heroes.iter().next())
    else {
        return Outcome::Failed;
    };
    if greet.step.is_new {
        layers.play_once("r_collar", "Wave");
    }
    let way = (hero.translation - at.translation).with_y(0.0);
    face(&mut at, way, greet.step.delta * 0.4);
    Outcome::Running
}

/// How far away the hero is, in meters.
#[derive(Default, Serialize, Deserialize)]
struct HeroDistance;

fn hero_distance(
    In(fact): In<Fact<HeroDistance>>,
    all: Query<&Transform>,
    heroes: Query<&Transform, With<Hero>>,
) -> f32 {
    let me = all.get(fact.me).map_or(Vec3::ZERO, |me| me.translation);
    let ways = heroes.iter().map(|hero| hero.translation.distance(me));
    ways.fold(f32::INFINITY, f32::min)
}

/// How far away the entity called `place` is, in meters.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Distance {
    place: String,
}

fn distance(In(fact): In<Fact<Distance>>, all: Query<&Transform>, places: Places) -> f32 {
    match (all.get(fact.me), find(&places, &fact.place)) {
        (Ok(me), Some(place)) => me.translation.distance(place),
        _ => f32::INFINITY,
    }
}

/// Seconds since the guard was at `place`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Unseen {
    place: String,
}

fn unseen(In(fact): In<Fact<Unseen>>, guards: Query<&Guard>) -> f32 {
    let seen = guards.get(fact.me).ok();
    let seen = seen.and_then(|guard| guard.seen.get(&fact.place));
    seen.copied().unwrap_or(f32::INFINITY)
}

/// `FixedTick`: the clips do the walking, as fast as the [`Agent`] wants to go.
pub(crate) fn walk(
    clock: Res<Clock>,
    mut guards: Query<(&mut Guard, &mut Transform, &mut Animator, &AgentState)>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    for (mut guard, mut at, mut animator, state) in &mut guards {
        for since in guard.seen.values_mut() {
            *since += seconds;
        }
        if state.velocity != Vec3::ZERO {
            face(&mut at, state.velocity, seconds * 0.5);
        }
        aim(&mut animator, Vec3::Z * state.velocity.length(), seconds);
    }
}
